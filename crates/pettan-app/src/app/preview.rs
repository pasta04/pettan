//! The preview of a file that is still being opened (spec 05 §9.4).
//!
//! A preview is not a document: the session gets the document only when the full decode
//! ends. Until then the preview is shown in place of the canvas, under the loading tab.

use super::App;
use crate::jobs::{JobEvent, PreviewImage};
use crate::renderer::RenderedView;
use crate::view::{self, CanvasView, ViewState};
use pettan_core::command::Command;
use pettan_core::geom::{Rect, Size};
use pettan_core::model::DocId;
use pettan_core::{Error, Result};
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// `RenderedView::doc` of a preview: no document exists yet (document ids start at 1).
const NO_DOC: DocId = 0;

pub(super) struct ShownPreview {
    pub(super) job: u64,
    /// Size of the full image: the canvas the preview stands in for.
    canvas: Size,
    /// The pixels as a render result covering the whole canvas.
    view: Arc<RenderedView>,
    /// The active document when the preview arrived. A change of the active document (the
    /// user picks a tab, another open finishes, the tab is closed) ends the preview.
    active: Option<DocId>,
}

/// Commands that act on the active document when they name none. While a preview is
/// shown, the active document is hidden behind it, so these are refused from the GUI
/// (spec 05 §9.4).
pub(super) fn targets_active_document(cmd: &Command) -> bool {
    cmd.document_id().is_none()
        && !matches!(
            cmd,
            Command::OpenImage { .. }
                | Command::ListDocuments {}
                | Command::SwitchTab { .. }
                | Command::SetCompare { .. }
                | Command::SetTool { .. }
                | Command::SetShowRegions { .. }
                | Command::NewDocumentFromImage { .. }
        )
}

/// Commands that choose the tab to show. They end the preview even when the chosen
/// document is the one already active behind it.
pub(super) fn picks_tab(cmd: &Command) -> bool {
    matches!(cmd, Command::ActivateDocument { .. } | Command::SwitchTab { .. })
}

pub(super) fn busy_error() -> Error {
    Error::conflict("画像を読み込んでいます。表示が切り替わってから操作してください")
}

impl App {
    /// Something from the workers (`WM_APP_JOB_DONE`).
    pub fn job_event(&mut self, ev: JobEvent) {
        match ev {
            JobEvent::Preview { id, image } => self.preview_ready(id, image),
            JobEvent::Done(done) => self.finish(done),
            JobEvent::Image(done) => self.finish_image(done),
        }
    }

    /// A preview of the running `open_image` job `job` (spec 05 §9.4). Shown at once, in
    /// place of whatever the canvas showed; dropped if the job has already ended.
    pub fn preview_ready(&mut self, job: u64, image: PreviewImage) {
        let running = self
            .jobs
            .get(&job)
            .is_some_and(|j| j.opening.is_some() && !j.cancel.load(Ordering::Relaxed));
        if !running || !image.is_valid() {
            return;
        }
        let canvas = Size::new(image.full_width as f64, image.full_height as f64);
        let view = RenderedView {
            doc: NO_DOC,
            // A generation of its own, so the display never mistakes it for a render result.
            generation: self.render.next_generation(),
            revision: 0,
            region: Rect::new(0.0, 0.0, canvas.width, canvas.height),
            scale: image.width as f64 / canvas.width,
            width: image.width,
            height: image.height,
            pixels: image.pixels,
            final_stage: false,
            overview: false,
        };
        self.preview = Some(ShownPreview {
            job,
            canvas,
            view: Arc::new(view),
            active: self.session.active,
        });
        // The hidden document needs no rendering until it shows again.
        self.update_render();
        self.redraw = true;
    }

    /// The preview on screen, if any.
    pub(super) fn visible_preview(&self) -> Option<&ShownPreview> {
        let p = self.preview.as_ref()?;
        let job = self.jobs.get(&p.job)?;
        (!job.cancel.load(Ordering::Relaxed) && self.session.active == p.active).then_some(p)
    }

    /// Whether the canvas shows the preview of a file being opened.
    pub fn preview_shown(&self) -> bool {
        self.visible_preview().is_some()
    }

    /// Forgets a preview that is no longer shown, so it cannot come back.
    pub(super) fn prune_preview(&mut self) {
        if self.preview.is_some() && self.visible_preview().is_none() {
            self.preview = None;
        }
    }

    /// Called when job `job` has ended. If it was the opened file of the preview and its
    /// document is now active, the preview stays on screen as that document's first,
    /// coarse render result until the real one arrives (no flash of an empty canvas).
    pub(super) fn end_preview(&mut self, job: u64, opened: Option<DocId>) {
        let Some(p) = self.preview.take_if(|p| p.job == job) else {
            return;
        };
        let Some(id) = opened.filter(|&id| self.session.active == Some(id)) else {
            return;
        };
        let same_canvas = self
            .session
            .doc(id)
            .is_some_and(|d| d.state.frame.size == p.canvas);
        if !same_canvas {
            return;
        }
        let v = &p.view;
        let promoted = RenderedView {
            doc: id,
            generation: self.render.next_generation(),
            revision: 0,
            region: v.region,
            scale: v.scale,
            width: v.width,
            height: v.height,
            pixels: v.pixels.clone(),
            final_stage: false,
            overview: false,
        };
        self.render.show_placeholder(Arc::new(promoted));
    }

    /// The canvas mapping and pixels of the visible preview: fitted like a new tab.
    pub(super) fn preview_canvas(&self) -> Option<(CanvasView, &Arc<RenderedView>)> {
        let p = self.visible_preview()?;
        let margin = self.scale.px(view::FIT_MARGIN);
        let v = ViewState::fitted(p.canvas, self.viewport, margin);
        Some((CanvasView::new(self.canvas_rect, p.canvas, &v), &p.view))
    }

    /// Refuses GUI commands aimed at the document hidden behind the preview.
    pub(super) fn check_not_hidden(&self, cmd: &Command) -> Result<()> {
        if self.preview_shown() && targets_active_document(cmd) {
            return Err(busy_error());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
