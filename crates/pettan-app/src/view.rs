//! View state that is not part of the session and not undoable (spec 05 §5). Pure.

use pettan_core::command::Tool;
use pettan_core::geom::{Point, Rect, Size};
use pettan_core::model::DocId;
use std::collections::HashMap;

pub const MIN_ZOOM: f64 = 0.01;
pub const MAX_ZOOM: f64 = 32.0;
pub const ZOOM_STEP: f64 = 1.25;
/// Margin around the canvas in "fit" mode, in DIPs.
pub const FIT_MARGIN: f64 = 16.0;

/// Per document.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewState {
    /// Physical screen pixels per canvas pixel.
    pub zoom: f64,
    /// Canvas point shown at the centre of the viewport.
    pub center: Point,
    /// While true, the zoom follows the window size.
    pub fit: bool,
}

impl ViewState {
    /// A new tab: fit to the viewport.
    pub fn fitted(canvas: Size, viewport: Size, margin: f64) -> ViewState {
        ViewState {
            zoom: fit_zoom(canvas, viewport, margin),
            center: Point::new(canvas.width / 2.0, canvas.height / 2.0),
            fit: true,
        }
    }

    /// Follows a change of the viewport or the canvas (frame changes, spec 05 §5).
    pub fn refit(&mut self, canvas: Size, viewport: Size, margin: f64, frame_changed: bool) {
        if self.fit {
            *self = ViewState::fitted(canvas, viewport, margin);
        } else if frame_changed {
            self.center = Point::new(canvas.width / 2.0, canvas.height / 2.0);
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppView {
    pub tool: Tool,
    /// While true, render with `adjustments = false`.
    pub compare: bool,
    pub show_regions: bool,
    pub views: HashMap<DocId, ViewState>,
}

impl Default for AppView {
    fn default() -> Self {
        AppView {
            tool: Tool::Move,
            compare: false,
            show_regions: false,
            views: HashMap::new(),
        }
    }
}

/// Largest zoom at which the canvas fits the viewport with `margin` pixels around it,
/// but never above 100% (spec 05 §5).
pub fn fit_zoom(canvas: Size, viewport: Size, margin: f64) -> f64 {
    if canvas.width <= 0.0 || canvas.height <= 0.0 {
        return 1.0;
    }
    let w = (viewport.width - 2.0 * margin).max(1.0);
    let h = (viewport.height - 2.0 * margin).max(1.0);
    (w / canvas.width).min(h / canvas.height).clamp(MIN_ZOOM, 1.0)
}

/// `steps` zoom steps of ×1.25 (negative: ÷1.25). A step that would cross 100% stops at
/// 100% (spec 05 §5).
pub fn step_zoom(mut zoom: f64, steps: i32) -> f64 {
    for _ in 0..steps.unsigned_abs() {
        let next = if steps > 0 {
            zoom * ZOOM_STEP
        } else {
            zoom / ZOOM_STEP
        };
        zoom = if (zoom < 1.0 && next > 1.0) || (zoom > 1.0 && next < 1.0) {
            1.0
        } else {
            next
        };
        zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    }
    zoom
}

/// The mapping between canvas pixels and window pixels for one document (spec 05 §6.2).
///
/// The canvas origin is snapped to whole window pixels so that edges stay crisp and the
/// mapping used for drawing, hit-testing and the status bar is the same.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanvasView {
    /// The canvas part of the window, in window pixels.
    pub viewport: Rect,
    pub canvas: Size,
    pub zoom: f64,
    pub center: Point,
}

impl CanvasView {
    pub fn new(viewport: Rect, canvas: Size, v: &ViewState) -> CanvasView {
        CanvasView {
            viewport,
            canvas,
            zoom: v.zoom,
            center: v.center,
        }
    }

    /// Window position of canvas point (0, 0).
    pub fn origin(&self) -> Point {
        let c = self.viewport.center();
        Point::new(
            (c.x - self.center.x * self.zoom).round(),
            (c.y - self.center.y * self.zoom).round(),
        )
    }

    pub fn to_screen(&self, p: Point) -> Point {
        let o = self.origin();
        Point::new(o.x + p.x * self.zoom, o.y + p.y * self.zoom)
    }

    pub fn to_canvas(&self, s: Point) -> Point {
        let o = self.origin();
        Point::new((s.x - o.x) / self.zoom, (s.y - o.y) / self.zoom)
    }

    /// A canvas-space rectangle in window pixels.
    pub fn rect_to_screen(&self, r: Rect) -> Rect {
        let a = self.to_screen(Point::new(r.x, r.y));
        Rect::new(a.x, a.y, r.width * self.zoom, r.height * self.zoom)
    }

    /// The whole canvas in window pixels (may extend past the viewport).
    pub fn canvas_on_screen(&self) -> Rect {
        self.rect_to_screen(Rect::new(0.0, 0.0, self.canvas.width, self.canvas.height))
    }

    /// The visible part of the canvas in canvas pixels, widened to whole pixels; `None` when
    /// the canvas is scrolled out of view (`ViewRender::region`, spec 05 §6.1).
    pub fn visible_region(&self) -> Option<Rect> {
        let a = self.to_canvas(Point::new(self.viewport.x, self.viewport.y));
        let b = self.to_canvas(Point::new(self.viewport.right(), self.viewport.bottom()));
        let x0 = a.x.floor().max(0.0);
        let y0 = a.y.floor().max(0.0);
        let x1 = b.x.ceil().min(self.canvas.width);
        let y1 = b.y.ceil().min(self.canvas.height);
        (x1 > x0 && y1 > y0 && !self.viewport.is_empty()).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
    }

    /// The canvas pixel under window point `s`, if it is on the canvas.
    pub fn pixel_at(&self, s: Point) -> Option<(i64, i64)> {
        if !self.viewport.contains(s) {
            return None;
        }
        let c = self.to_canvas(s);
        let inside = c.x >= 0.0 && c.y >= 0.0 && c.x < self.canvas.width && c.y < self.canvas.height;
        inside.then(|| (c.x.floor() as i64, c.y.floor() as i64))
    }
}

/// Changes the zoom of `v` to `zoom` keeping the canvas point under window point `anchor`
/// in place (wheel zoom, spec 05 §7.5).
pub fn zoom_at(v: &mut ViewState, viewport: Rect, canvas: Size, zoom: f64, anchor: Point) {
    let before = CanvasView::new(viewport, canvas, v).to_canvas(anchor);
    let c = viewport.center();
    v.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    v.center = Point::new(
        before.x - (anchor.x - c.x) / v.zoom,
        before.y - (anchor.y - c.y) / v.zoom,
    );
    v.fit = false;
}

/// Moves the view so that the canvas follows a drag of `dx`, `dy` window pixels.
pub fn pan(v: &mut ViewState, dx: f64, dy: f64) {
    v.center = Point::new(v.center.x - dx / v.zoom, v.center.y - dy / v.zoom);
    v.fit = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_never_exceeds_100_percent() {
        let vp = Size::new(1000.0, 800.0);
        assert_eq!(fit_zoom(Size::new(100.0, 100.0), vp, 16.0), 1.0);
        let z = fit_zoom(Size::new(4000.0, 2000.0), vp, 16.0);
        assert!((z - 968.0 / 4000.0).abs() < 1e-12);
        let z = fit_zoom(Size::new(1000.0, 7000.0), vp, 16.0);
        assert!((z - 768.0 / 7000.0).abs() < 1e-12);
        assert_eq!(fit_zoom(Size::new(1e9, 1e9), vp, 16.0), MIN_ZOOM);
    }

    #[test]
    fn steps_stop_at_100_percent() {
        assert!((step_zoom(1.0, 1) - 1.25).abs() < 1e-12);
        assert!((step_zoom(1.0, -1) - 0.8).abs() < 1e-12);
        assert_eq!(step_zoom(0.9, 1), 1.0);
        assert_eq!(step_zoom(1.1, -1), 1.0);
        assert!((step_zoom(0.9, 2) - 1.25).abs() < 1e-12);
        assert_eq!(step_zoom(30.0, 5), MAX_ZOOM);
        assert_eq!(step_zoom(0.011, -3), MIN_ZOOM);
        assert_eq!(step_zoom(0.5, 0), 0.5);
    }

    #[test]
    fn refit_follows_or_recentres() {
        let vp = Size::new(500.0, 500.0);
        let mut v = ViewState::fitted(Size::new(1000.0, 1000.0), vp, 0.0);
        assert_eq!(v.zoom, 0.5);
        v.refit(Size::new(2000.0, 1000.0), vp, 0.0, true);
        assert_eq!(v.zoom, 0.25);
        assert_eq!(v.center, Point::new(1000.0, 500.0));
        v.fit = false;
        v.zoom = 3.0;
        v.center = Point::new(1.0, 1.0);
        v.refit(Size::new(300.0, 100.0), vp, 0.0, false);
        assert_eq!((v.zoom, v.center), (3.0, Point::new(1.0, 1.0)));
        v.refit(Size::new(300.0, 100.0), vp, 0.0, true);
        assert_eq!((v.zoom, v.center), (3.0, Point::new(150.0, 50.0)));
    }

    #[test]
    fn canvas_mapping_round_trips() {
        let vp = Rect::new(44.0, 34.0, 1000.0, 800.0);
        let v = ViewState {
            zoom: 0.5,
            center: Point::new(1000.0, 800.0),
            fit: false,
        };
        let cv = CanvasView::new(vp, Size::new(2000.0, 1600.0), &v);
        assert_eq!(cv.origin(), Point::new(44.0, 34.0));
        assert_eq!(cv.canvas_on_screen(), vp);
        assert_eq!(
            cv.to_canvas(cv.to_screen(Point::new(123.0, 456.0))),
            Point::new(123.0, 456.0)
        );
        assert_eq!(cv.visible_region(), Some(Rect::new(0.0, 0.0, 2000.0, 1600.0)));
        assert_eq!(cv.pixel_at(Point::new(44.0, 34.0)), Some((0, 0)));
        assert_eq!(cv.pixel_at(Point::new(45.9, 35.9)), Some((3, 3)));
        assert_eq!(cv.pixel_at(Point::new(43.0, 34.0)), None);
    }

    #[test]
    fn visible_region_is_clipped_and_whole() {
        let vp = Rect::new(0.0, 0.0, 100.0, 100.0);
        let v = ViewState {
            zoom: 4.0,
            center: Point::new(10.3, 10.3),
            fit: false,
        };
        let cv = CanvasView::new(vp, Size::new(1000.0, 1000.0), &v);
        let r = cv.visible_region().unwrap();
        assert_eq!((r.x, r.y), (0.0, 0.0));
        assert!(r.right() >= 22.8 && r.right() <= 24.0, "{r:?}");
        // Scrolled away entirely.
        let v = ViewState {
            zoom: 1.0,
            center: Point::new(-500.0, 50.0),
            fit: false,
        };
        assert_eq!(
            CanvasView::new(vp, Size::new(100.0, 100.0), &v).visible_region(),
            None
        );
    }

    #[test]
    fn zoom_keeps_the_anchor_and_pan_follows_the_drag() {
        let vp = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let canvas = Size::new(4000.0, 3000.0);
        let mut v = ViewState::fitted(canvas, Size::new(1000.0, 800.0), 16.0);
        let anchor = Point::new(300.0, 200.0);
        let before = CanvasView::new(vp, canvas, &v).to_canvas(anchor);
        zoom_at(&mut v, vp, canvas, 2.0, anchor);
        assert!(!v.fit);
        let after = CanvasView::new(vp, canvas, &v).to_canvas(anchor);
        // Within the half-pixel snapping of the origin.
        assert!((before.x - after.x).abs() <= 0.5 / 2.0 + 1e-9);
        assert!((before.y - after.y).abs() <= 0.5 / 2.0 + 1e-9);
        let c = v.center;
        pan(&mut v, 20.0, -10.0);
        assert_eq!(v.center, Point::new(c.x - 10.0, c.y + 5.0));
    }
}
