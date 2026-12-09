//! Render requests, render results and what the frame shows (spec 05 §6, §7).

use super::App;
use crate::renderer::{overview_scale, RenderResult, RenderedView, ViewRender};
use crate::ui::{CanvasModel, FrameModel, ImageInfo, Layout, Scale, TabItem, TabKey};
use crate::view::CanvasView;
use pettan_core::command::Tool;
use pettan_core::geom::{Point, Rect, Size};
use pettan_core::model::{DocId, DocState, Frame, LayerKind};
use std::sync::Arc;

/// Everything a render depends on; a new request is sent only when this changes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct RenderKey {
    doc: DocId,
    revision: u64,
    region: Rect,
    scale: f64,
    adjustments: bool,
}

/// A render of the whole canvas, drawn where the latest result does not reach (spec 05 §6.2):
/// right after zooming out or panning, the canvas shows these pixels instead of the background.
#[derive(Debug, Clone)]
struct Underlay {
    view: Arc<RenderedView>,
    /// The frame it was rendered for: canvas coordinates mean the same only within one frame.
    frame: Frame,
    revision: u64,
    adjustments: bool,
}

#[derive(Debug, Default)]
pub(super) struct RenderState {
    generation: u64,
    key: Option<RenderKey>,
    /// The latest request has been answered by its final stage (or failed).
    settled: bool,
    /// The latest accepted result: what the canvas shows.
    shown: Option<Arc<RenderedView>>,
    underlay: Option<Underlay>,
    /// The user is panning or zooming with the mouse (coarse stage at `scale / 4`).
    pub(super) interactive: bool,
}

impl RenderState {
    /// A new generation: results of earlier requests are dropped from now on.
    pub(super) fn next_generation(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    /// Shows `view` until the next render result arrives (the preview of a file just
    /// opened, spec 05 §9.4).
    pub(super) fn show_placeholder(&mut self, view: Arc<RenderedView>) {
        self.shown = Some(view);
    }
}

/// The canvas-space box of everything that can show pixels: the canvas and every visible
/// image layer (spec 05 §6.3).
fn content_bounds(state: &DocState) -> Rect {
    let size = state.frame.size;
    let to_canvas = state.frame.base_to_canvas();
    let mut pts = vec![Point::new(0.0, 0.0), Point::new(size.width, size.height)];
    for l in state.layers.iter().filter(|l| l.visible) {
        if let LayerKind::Image {
            pixels, transform, ..
        } = &l.kind
        {
            let (w, h) = (pixels.width as f64, pixels.height as f64);
            let m = transform.layer_to_base(w, h).then(&to_canvas);
            for c in [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)] {
                pts.push(m.apply(Point::new(c.0, c.1)));
            }
        }
    }
    Rect::bounding(&pts)
}

/// The render region while the area around the canvas is shown (spec 05 §6.3): the
/// viewport in canvas pixels, limited to [`content_bounds`] (nothing else has pixels; the
/// checkerboard shows there) and widened to whole pixels. `None` when nothing is in view.
fn outside_region(cv: &CanvasView, content: Rect) -> Option<Rect> {
    if cv.viewport.is_empty() {
        return None;
    }
    let a = cv.to_canvas(Point::new(cv.viewport.x, cv.viewport.y));
    let b = cv.to_canvas(Point::new(cv.viewport.right(), cv.viewport.bottom()));
    let x0 = a.x.max(content.x).floor();
    let y0 = a.y.max(content.y).floor();
    let x1 = b.x.min(content.right()).ceil();
    let y1 = b.y.min(content.bottom()).ceil();
    (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
}

/// `region` (canvas pixels) includes the whole `size` canvas.
fn covers_canvas(region: Rect, size: Size) -> bool {
    region.x <= 0.0 && region.y <= 0.0 && region.right() >= size.width && region.bottom() >= size.height
}

impl App {
    /// The crop and straighten tools show what lies around the canvas: pixels outside it
    /// and the original extent (spec 05 §6.3, §8.2, §8.3).
    pub(super) fn shows_outside(&self) -> bool {
        matches!(self.view.tool, Tool::Crop | Tool::Straighten)
    }

    /// The window's client area changed size or DPI: lays out the window and places the
    /// canvas viewport (spec 05 §6.2 `WM_SIZE`).
    pub fn set_client(&mut self, client: Size, scale: Scale) {
        let layout = Layout::compute(client, scale);
        self.ui.layout = Some(layout);
        self.set_canvas_rect(layout.canvas, scale);
        self.redraw = true;
    }

    /// The layout of the window as last set (a zero-sized one before the first `WM_SIZE`).
    pub fn layout(&self) -> Layout {
        self.ui
            .layout
            .unwrap_or_else(|| Layout::compute(Size::new(0.0, 0.0), self.scale))
    }

    /// The view mapping of the active document. `None` while the preview of a file being
    /// opened covers it (spec 05 §9.4).
    pub fn canvas_view(&self) -> Option<(DocId, CanvasView)> {
        if self.preview_shown() {
            return None;
        }
        let id = self.session.active?;
        let doc = self.session.doc(id)?;
        let v = self.view.views.get(&id)?;
        Some((id, CanvasView::new(self.canvas_rect, doc.state.frame.size, v)))
    }

    /// Sends a render request when what the canvas should show has changed (spec 05 §6.1).
    pub(super) fn update_render(&mut self) {
        let Some((id, cv)) = self.canvas_view() else {
            self.render.key = None;
            self.render.shown = None;
            self.render.settled = true;
            return;
        };
        let doc = self.session.doc(id).expect("active document exists");
        let region = if self.shows_outside() {
            outside_region(&cv, content_bounds(&doc.state))
        } else {
            cv.visible_region()
        };
        let Some(region) = region else {
            // Scrolled out of view: nothing to render, and nothing to wait for.
            self.render.key = None;
            self.render.settled = true;
            return;
        };
        let key = RenderKey {
            doc: id,
            revision: doc.revision,
            region,
            scale: cv.zoom.min(1.0),
            adjustments: !self.view.compare,
        };
        if self.render.key == Some(key) {
            return;
        }
        // An overview of the whole canvas, unless the underlay is up to date or this request
        // covers the whole canvas anyway (then its final stage becomes the underlay).
        let size = doc.state.frame.size;
        let fresh = self.render.underlay.as_ref().is_some_and(|u| {
            u.view.doc == id && u.revision == key.revision && u.adjustments == key.adjustments
        });
        let overview =
            (!fresh && !covers_canvas(region, size)).then(|| overview_scale(size.width, size.height));
        self.render.key = Some(key);
        self.render.generation += 1;
        self.render.settled = false;
        self.renderer.request(ViewRender {
            doc: id,
            generation: self.render.generation,
            revision: doc.revision,
            state: doc.state.clone(),
            region,
            scale: key.scale,
            adjustments: key.adjustments,
            interactive: self.render.interactive,
            overview,
        });
    }

    /// A result from the render thread (`WM_APP_RENDER_DONE`). Results of older requests are
    /// dropped (spec 05 §6.1).
    pub fn render_done(&mut self, result: RenderResult) {
        // An overview stays useful while its document revision is current, even when newer
        // requests have been sent since (panning does not change it).
        if let RenderResult::Image(v) = &result {
            if v.overview {
                self.keep_underlay(v);
                return;
            }
        }
        if result.generation() != self.render.generation || self.render.key.is_none() {
            return;
        }
        match result {
            RenderResult::Image(v) => {
                if v.final_stage {
                    self.render.settled = true;
                    let size = self.session.doc(v.doc).map(|d| d.state.frame.size);
                    if size.is_some_and(|s| covers_canvas(v.region, s)) {
                        self.keep_underlay(&v);
                    }
                }
                self.render.shown = Some(v);
            }
            RenderResult::Failed { error, .. } => {
                self.render.settled = true;
                self.show_toast(format!("表示用の描画に失敗しました: {}", error.message), true);
            }
        }
        self.redraw = true;
    }

    /// Keeps `v`, a render of the whole canvas, as the underlay if it shows the document as
    /// it is now.
    fn keep_underlay(&mut self, v: &Arc<RenderedView>) {
        let Some(key) = self
            .render
            .key
            .filter(|k| k.doc == v.doc && k.revision == v.revision)
        else {
            return;
        };
        let Some(doc) = self.session.doc(v.doc) else {
            return;
        };
        self.render.underlay = Some(Underlay {
            view: Arc::clone(v),
            frame: doc.state.frame,
            revision: v.revision,
            adjustments: key.adjustments,
        });
        self.redraw = true;
    }

    /// The underlay of the active document, while its canvas is the one it was rendered for
    /// (spec 05 §6.2). It may show an older revision for a moment (an adjustment being
    /// dragged), which is still closer than the background.
    pub fn underlay_image(&self) -> Option<&Arc<RenderedView>> {
        if self.preview_shown() {
            return None;
        }
        let id = self.session.active?;
        let frame = self.session.doc(id)?.state.frame;
        let u = self.render.underlay.as_ref()?;
        (u.view.doc == id && u.frame == frame).then_some(&u.view)
    }

    /// No render request is waiting for its final result (`--ui-snapshot`, spec 05 §12).
    pub fn render_settled(&self) -> bool {
        self.render.settled || self.render.key.is_none()
    }

    /// The canvas shows a render result of the active document (or there is none to show).
    pub fn canvas_shown(&self) -> bool {
        match self.session.active {
            None => true,
            Some(id) => self.render.key.is_none() || self.render.shown.as_ref().is_some_and(|v| v.doc == id),
        }
    }

    /// A file is being opened and nothing of it is on the canvas yet (spec 05 §2 step 7: the
    /// hardware device waits, so its driver does not compete with the decode at startup).
    pub fn waiting_for_first_image(&self) -> bool {
        !self.pending_opens().is_empty() && !self.canvas_has_image()
    }

    /// The canvas shows image content: the preview of a file being opened or a render result
    /// of the active document (`first_image_ms`, spec 05 §12).
    pub fn canvas_has_image(&self) -> bool {
        self.shown_image().is_some()
    }

    /// The canvas shows the final stage of the latest render request of the active document
    /// (or its failure), or there is nothing to render (`full_image_ms`, spec 05 §12).
    pub fn canvas_final(&self) -> bool {
        !self.preview_shown() && self.render_settled()
    }

    /// The pixels the canvas shows, for uploading to the GPU.
    pub fn shown_image(&self) -> Option<&Arc<RenderedView>> {
        if let Some((_, v)) = self.preview_canvas() {
            return Some(v);
        }
        let id = self.session.active?;
        self.render.shown.as_ref().filter(|v| v.doc == id)
    }

    /// The tabs in order: documents, then files still loading (spec 05 §7.2).
    /// While a preview is shown, its loading tab is the active one (spec 05 §9.4).
    pub fn tab_items(&self) -> Vec<TabItem> {
        let preview = self.visible_preview().map(|p| p.job);
        let mut tabs: Vec<TabItem> = self
            .session
            .docs
            .iter()
            .map(|d| TabItem {
                key: TabKey::Doc(d.id),
                title: d.title.clone(),
                dirty: d.dirty(),
                active: preview.is_none() && self.session.active == Some(d.id),
            })
            .collect();
        tabs.extend(self.pending_opens().into_iter().map(|p| TabItem {
            key: TabKey::Loading(p.job),
            title: p.name,
            dirty: false,
            active: preview == Some(p.job),
        }));
        tabs
    }

    /// What the frame shows.
    pub fn frame_model(&self) -> FrameModel {
        let view = self.canvas_view();
        let image = view.as_ref().and_then(|(id, cv)| {
            let d = self.session.doc(*id)?;
            Some(ImageInfo {
                width: d.state.canvas_width(),
                height: d.state.canvas_height(),
                dpi: d.meta.dpi.0,
                zoom: cv.zoom,
                angle: d.state.frame.fine_angle(), // spec 05 §7.7, 01 §5
                cursor: self.ui.cursor.and_then(|p| cv.pixel_at(p)),
                detections: self.session.valid_detection(*id).map(<[_]>::len),
            })
        });
        let canvas = match self.preview_canvas() {
            Some((cv, v)) => Some(CanvasModel {
                view: cv,
                bitmap: Some(cv.rect_to_screen(v.region)),
                underlay: None,
                outside: false,
            }),
            None => view.map(|(_, cv)| CanvasModel {
                view: cv,
                bitmap: self.shown_image().map(|v| cv.rect_to_screen(v.region)),
                underlay: self.underlay_image().map(|v| cv.rect_to_screen(v.region)),
                outside: self.shows_outside(),
            }),
        };
        let tabs = self.tab_items();
        let active = tabs.iter().find(|t| t.active).map(|t| t.key);
        FrameModel {
            image,
            busy: self.jobs_running() > 0,
            toast: self.toast.clone(),
            canvas,
            reveal_active_tab: active.is_some() && active != self.ui.revealed,
            tabs,
            tab_scroll: self.ui.tab_scroll,
            hover: self.ui.hover,
            panel: self.panel_model(),
            tools: self.tools_model(),
        }
    }
}
