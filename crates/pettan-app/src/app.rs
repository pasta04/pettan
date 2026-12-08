//! `App`: the session, the view state and the single entrance for commands (spec 05 §4, §5).
//!
//! OS-independent: jobs go to a [`JobRunner`] and the UI is told what to redraw through
//! flags, so the whole dispatch logic is unit-tested on Linux.

use crate::jobs::{JobDone, JobRunner, JobTask, PreviewTask};
use crate::renderer::{NoRenderer, RenderRunner};
use crate::ui::input::AfterExport;
use crate::ui::{Scale, Toast};
use crate::view::{self, AppView, ViewState};
use pettan_core::command::{Command, CommandOutput, ZoomMode};
use pettan_core::geom::{Rect, Size};
use pettan_core::history::Origin;
use pettan_core::model::{DocId, Frame};
use pettan_core::session::Session;
use pettan_core::{Error, ErrorCode, Result};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

mod actions;
mod input;
mod move_tool;
mod panel;
mod preview;
mod render;
mod tools;

pub use actions::{ClipboardData, QuitPlan};
pub use input::UiState;
pub use panel::PanelState;
use render::RenderState;

pub type Reply = Box<dyn FnOnce(Result<CommandOutput>) + Send>;

/// One operation from any entrance: GUI, pipe, command line or script (spec 05 §4).
pub struct Request {
    pub command: Command,
    pub origin: Origin,
    pub reply: Option<Reply>,
}

impl Request {
    pub fn new(command: Command, origin: Origin) -> Request {
        Request {
            command,
            origin,
            reply: None,
        }
    }

    pub fn with_reply(command: Command, origin: Origin, reply: Reply) -> Request {
        Request {
            command,
            origin,
            reply: Some(reply),
        }
    }
}

struct RunningJob {
    origin: Origin,
    reply: Option<Reply>,
    doc: Option<DocId>,
    cancel: Arc<AtomicBool>,
    /// File name, for the "loading" tab of `open_image` (spec 05 §4.1, §7.2).
    opening: Option<String>,
    detect: bool,
    /// What follows a successful `export` started from the GUI (spec 05 §7.6).
    after: AfterExport,
}

/// A running `open_image`, shown as a temporary tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingOpen {
    pub job: u64,
    pub name: String,
}

pub struct App {
    pub session: Session,
    pub view: AppView,
    runner: Box<dyn JobRunner>,
    jobs: BTreeMap<u64, RunningJob>,
    next_job: u64,
    /// Canvas viewport in physical pixels, and the DIP scale (for the fit margin).
    viewport: Size,
    /// The same viewport placed in the window (client pixels).
    canvas_rect: Rect,
    scale: Scale,
    frames: HashMap<DocId, Frame>,
    toast: Option<Toast>,
    toast_serial: u64,
    redraw: bool,
    renderer: Box<dyn RenderRunner>,
    render: RenderState,
    /// The preview of a file being opened (spec 05 §9.4).
    preview: Option<preview::ShownPreview>,
    /// Pointer, hover and drag state of the window (spec 05 §7).
    pub ui: UiState,
    /// Right panel: open sections, scroll, text editing, export settings (spec 05 §7.4).
    pub panel: PanelState,
    /// Clipboard copies and pastes running on the workers (spec 05 §7.6).
    image_tasks: BTreeMap<u64, actions::ImageTaskKind>,
    /// A finished copy waiting for the window to put it on the clipboard.
    clipboard_out: Option<(Arc<pettan_core::image::Image>, (f64, f64))>,
    /// An export chosen with "書き出す" before quitting succeeded: close the window.
    quit_requested: bool,
}

/// Errors from these entrances are shown on screen; MCP and control connections only get
/// the reply (spec 05 §4).
fn shows_errors(origin: Origin) -> bool {
    matches!(origin, Origin::Ui | Origin::Open | Origin::Script)
}

impl App {
    pub fn new(runner: Box<dyn JobRunner>) -> App {
        App {
            session: Session::new(),
            view: AppView::default(),
            runner,
            jobs: BTreeMap::new(),
            next_job: 1,
            viewport: Size::new(0.0, 0.0),
            canvas_rect: Rect::new(0.0, 0.0, 0.0, 0.0),
            scale: Scale(1.0),
            frames: HashMap::new(),
            toast: None,
            toast_serial: 0,
            redraw: false,
            renderer: Box::new(NoRenderer),
            render: RenderState::default(),
            preview: None,
            ui: UiState::default(),
            panel: PanelState::default(),
            image_tasks: BTreeMap::new(),
            clipboard_out: None,
            quit_requested: false,
        }
    }

    /// Where render requests go (the render thread in the app; spec 05 §6.1).
    pub fn set_renderer(&mut self, renderer: Box<dyn RenderRunner>) {
        self.renderer = renderer;
    }

    /// The single entrance (spec 05 §4).
    pub fn dispatch(&mut self, req: Request) {
        self.dispatch_then(req, AfterExport::Nothing);
    }

    /// [`App::dispatch`], remembering what to do once a job of the request succeeds.
    pub(crate) fn dispatch_then(&mut self, req: Request, after: AfterExport) {
        let Request {
            command,
            origin,
            reply,
        } = req;
        if origin == Origin::Ui {
            if let Err(e) = self.check_not_hidden(&command) {
                self.respond(origin, reply, Err(e));
                return;
            }
        }
        if command.is_view() {
            let r = self.apply_view(command);
            self.respond(origin, reply, r);
            self.after_change();
        } else if command.is_job() {
            let detect = matches!(command, Command::DetectRegions { .. });
            let opening = match &command {
                Command::OpenImage { path } => Some(file_name(path)),
                _ => None,
            };
            match self.session.start_job(command, origin) {
                Ok(job) => {
                    let id = self.next_job;
                    self.next_job += 1;
                    let cancel = Arc::new(AtomicBool::new(false));
                    // Queued first, so a free worker starts the quick reduced decode while
                    // another runs the full one (spec 05 §9.4).
                    if let (Some(path), Some(fit)) = (job.open_path(), self.preview_fit()) {
                        self.runner.submit_preview(PreviewTask {
                            id,
                            path: path.to_path_buf(),
                            fit,
                            cancel: Arc::clone(&cancel),
                        });
                    }
                    self.jobs.insert(
                        id,
                        RunningJob {
                            origin,
                            reply,
                            doc: job.document_id(),
                            cancel: Arc::clone(&cancel),
                            opening,
                            detect,
                            after,
                        },
                    );
                    self.runner.submit(JobTask { id, job, cancel });
                    self.redraw = true;
                }
                Err(e) => self.respond(origin, reply, Err(e)),
            }
        } else {
            let closing = match &command {
                Command::CloseDocument { document_id, .. } => self.session.resolve(*document_id).ok(),
                _ => None,
            };
            let picks_tab = preview::picks_tab(&command);
            let r = self.session.apply(command, origin);
            if r.is_ok() {
                if let Some(doc) = closing {
                    self.cancel_jobs_of(doc);
                }
                if picks_tab {
                    // Even the hidden active document: the user asked to see it.
                    self.preview = None;
                }
            }
            self.respond(origin, reply, r);
            self.after_change();
        }
    }

    /// A job finished on a worker (`WM_APP_JOB_DONE`).
    pub fn finish(&mut self, done: JobDone) {
        let Some(job) = self.jobs.remove(&done.id) else {
            return;
        };
        let r = if job.cancel.load(Ordering::Relaxed) {
            // The tab was closed or the loading tab cancelled: drop whatever was computed.
            Err(Error::cancelled())
        } else {
            done.result.and_then(|out| self.session.finish_job(out))
        };
        if job.detect && r.is_ok() {
            self.view.show_regions = true;
            let none = job
                .doc
                .and_then(|d| self.session.valid_detection(d))
                .is_some_and(<[_]>::is_empty);
            if none && job.origin == Origin::Ui {
                // Otherwise `D` would seem to do nothing (spec 05 §7.9).
                self.show_toast("原稿が見つかりませんでした(検出結果 0 件)".to_string(), false);
            }
        }
        // `finish_job` makes an opened document active.
        let opened = (job.opening.is_some() && r.is_ok())
            .then_some(self.session.active)
            .flatten();
        self.end_preview(done.id, opened);
        let ok = r.is_ok();
        self.respond(job.origin, job.reply, r);
        if ok {
            self.after_export(job.after, job.doc);
        }
        self.after_change();
    }

    /// Cancels a running `open_image` (closing its loading tab).
    pub fn cancel_open(&mut self, job: u64) {
        if let Some(j) = self.jobs.get(&job).filter(|j| j.opening.is_some()) {
            j.cancel.store(true, Ordering::Relaxed);
            // Its preview disappears with the loading tab; the document behind it returns.
            self.prune_preview();
            self.update_render();
            self.redraw = true;
        }
    }

    /// The box a preview should fill: the canvas viewport, once the window has one.
    fn preview_fit(&self) -> Option<(u32, u32)> {
        let (w, h) = (self.viewport.width.round(), self.viewport.height.round());
        (w >= 1.0 && h >= 1.0).then_some((w as u32, h as u32))
    }

    /// Whether a `detect_regions` of `doc` is running.
    fn detecting(&self, doc: DocId) -> bool {
        self.jobs
            .values()
            .any(|j| j.detect && j.doc == Some(doc) && !j.cancel.load(Ordering::Relaxed))
    }

    fn cancel_jobs_of(&mut self, doc: DocId) {
        for j in self.jobs.values().filter(|j| j.doc == Some(doc)) {
            j.cancel.store(true, Ordering::Relaxed);
        }
    }

    fn respond(&mut self, origin: Origin, reply: Option<Reply>, r: Result<CommandOutput>) {
        if let Err(e) = &r {
            if shows_errors(origin) && e.code != ErrorCode::Cancelled {
                self.show_toast(e.message.clone(), true);
            }
        }
        if let Some(reply) = reply {
            reply(r);
        }
    }

    pub fn show_toast(&mut self, message: String, error: bool) {
        self.toast = Some(Toast { message, error });
        self.toast_serial += 1;
        self.redraw = true;
    }

    /// Removes the toast if it is still the one numbered `serial` (timer expiry or click).
    pub fn dismiss_toast(&mut self, serial: u64) {
        if self.toast.is_some() && self.toast_serial == serial {
            self.toast = None;
            self.redraw = true;
        }
    }

    /// Number of the current toast; changes with each new toast.
    pub fn toast_serial(&self) -> u64 {
        self.toast_serial
    }

    pub fn has_toast(&self) -> bool {
        self.toast.is_some()
    }

    /// Common tail of every change (spec 05 §4 `after_change`).
    fn after_change(&mut self) {
        self.prune_preview();
        self.sync_views();
        self.update_render();
        // Control connections are notified by the UI thread after every message
        // (`ipc::publish_state`, spec 05 §4).
        self.redraw = true;
    }

    /// Creates, removes and refits per-document view states after the session changed.
    fn sync_views(&mut self) {
        let margin = self.scale.px(view::FIT_MARGIN);
        let open: Vec<(DocId, Frame)> = self.session.docs.iter().map(|d| (d.id, d.state.frame)).collect();
        self.view.views.retain(|id, _| open.iter().any(|(d, _)| d == id));
        self.frames.retain(|id, _| open.iter().any(|(d, _)| d == id));
        for (id, frame) in open {
            let canvas = frame.size;
            match self.view.views.get_mut(&id) {
                None => {
                    self.view
                        .views
                        .insert(id, ViewState::fitted(canvas, self.viewport, margin));
                }
                Some(v) => {
                    let changed = self.frames.get(&id) != Some(&frame);
                    if changed {
                        v.refit(canvas, self.viewport, margin, true);
                    }
                }
            }
            self.frames.insert(id, frame);
        }
    }

    /// The canvas viewport changed size (`WM_SIZE`) or DPI (`WM_DPICHANGED`), placed at the
    /// window's origin. The window uses [`App::set_client`].
    pub fn set_viewport(&mut self, viewport: Size, scale: Scale) {
        self.set_canvas_rect(Rect::new(0.0, 0.0, viewport.width, viewport.height), scale);
    }

    fn set_canvas_rect(&mut self, rect: Rect, scale: Scale) {
        let viewport = Size::new(rect.width, rect.height);
        if rect == self.canvas_rect && scale == self.scale {
            return;
        }
        self.canvas_rect = rect;
        self.viewport = viewport;
        self.scale = scale;
        let margin = scale.px(view::FIT_MARGIN);
        let keep = scale.px(view::KEEP_VISIBLE);
        for d in &self.session.docs {
            if let Some(v) = self.view.views.get_mut(&d.id) {
                v.refit(d.state.frame.size, viewport, margin, false);
                // A smaller window must not leave the image outside it either (spec 05 §5).
                view::clamp_center(v, viewport, d.state.frame.size, keep);
            }
        }
        self.update_render();
        self.redraw = true;
    }

    /// View commands change [`AppView`], not the session (spec 01 §9.5, 05 §5).
    fn apply_view(&mut self, cmd: Command) -> Result<CommandOutput> {
        cmd.validate()?;
        let json = match cmd {
            Command::SetZoom { mode, value } => {
                let (id, canvas) = self.active_canvas()?;
                let margin = self.scale.px(view::FIT_MARGIN);
                let viewport = self.viewport;
                let v = self.view.views.get_mut(&id).expect("synced with the session");
                match (mode, value) {
                    (Some(ZoomMode::Fit), _) => *v = ViewState::fitted(canvas, viewport, margin),
                    (Some(ZoomMode::Actual), _) => set_zoom(v, 1.0),
                    (Some(ZoomMode::In), _) => set_zoom(v, view::step_zoom(v.zoom, 1)),
                    (Some(ZoomMode::Out), _) => set_zoom(v, view::step_zoom(v.zoom, -1)),
                    (None, Some(z)) => {
                        if !(z.is_finite() && z > 0.0) {
                            return Err(Error::invalid(format!(
                                "value には正の倍率を指定してください(1 = 100%): {z}"
                            )));
                        }
                        set_zoom(v, z.clamp(view::MIN_ZOOM, view::MAX_ZOOM));
                    }
                    (None, None) => unreachable!("rejected by validate"),
                }
                view::clamp_center(v, viewport, canvas, self.scale.px(view::KEEP_VISIBLE));
                json!({ "zoom": v.zoom })
            }
            Command::NudgeZoom { steps } => {
                let (id, canvas) = self.active_canvas()?;
                let v = self.view.views.get_mut(&id).expect("synced with the session");
                set_zoom(v, view::step_zoom(v.zoom, steps));
                view::clamp_center(v, self.viewport, canvas, self.scale.px(view::KEEP_VISIBLE));
                json!({ "zoom": v.zoom })
            }
            Command::SetCompare { on } => {
                self.view.compare = on;
                json!({})
            }
            Command::SetTool { tool } => {
                if self.view.tool != tool {
                    self.tool_changed();
                }
                self.view.tool = tool;
                json!({})
            }
            Command::SetShowRegions { on } => {
                self.view.show_regions = on.unwrap_or(!self.view.show_regions);
                json!({ "on": self.view.show_regions })
            }
            other => return Err(Error::internal(format!("表示コマンドではありません: {other:?}"))),
        };
        Ok(CommandOutput::json(json))
    }

    fn active_canvas(&self) -> Result<(DocId, Size)> {
        let id = self.session.resolve(None)?;
        let doc = self.session.doc(id).expect("resolved");
        Ok((id, doc.state.frame.size))
    }

    /// Session jobs and clipboard tasks on the workers.
    pub fn jobs_running(&self) -> usize {
        self.jobs.len() + self.image_tasks.len()
    }

    /// `open_image` jobs still decoding, oldest first. Cancelled ones are left out: their
    /// loading tab disappears at once, even though the worker finishes later.
    pub fn pending_opens(&self) -> Vec<PendingOpen> {
        self.jobs
            .iter()
            .filter(|(_, j)| !j.cancel.load(Ordering::Relaxed))
            .filter_map(|(&job, j)| j.opening.clone().map(|name| PendingOpen { job, name }))
            .collect()
    }

    /// Whether the window needs repainting; clears the flag.
    pub fn take_redraw(&mut self) -> bool {
        std::mem::take(&mut self.redraw)
    }
}

fn set_zoom(v: &mut ViewState, zoom: f64) {
    v.zoom = zoom;
    v.fit = false;
}

fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

#[cfg(test)]
mod tests;
