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
/// How much of the canvas stays inside the viewport on each axis after a zoom or pan, in
/// DIPs (spec 05 §5). Less when the canvas itself is smaller on screen.
pub const KEEP_VISIBLE: f64 = 64.0;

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
            // Looking around must not move layers by accident (spec 05 §5, §8.4).
            tool: Tool::Hand,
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

    pub fn viewport_size(&self) -> Size {
        Size::new(self.viewport.width, self.viewport.height)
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

/// The range of `center` on one axis that keeps at least `min(keep, extent on screen,
/// viewport)` pixels of the canvas inside the viewport (spec 05 §5).
fn center_range(canvas: f64, viewport: f64, zoom: f64, keep: f64) -> (f64, f64) {
    let shown = (canvas * zoom).min(keep).min(viewport).max(0.0);
    // The canvas spans [vc − c·z, vc + (W − c)·z] on screen, vc = viewport / 2. Its far
    // edge must be at least `shown` past the viewport's near edge, and the other way round.
    let slack = (viewport / 2.0 - shown) / zoom;
    (-slack, canvas + slack)
}

/// Keeps part of the canvas on screen: moves `center` the least needed so that at least
/// `keep` window pixels ([`KEEP_VISIBLE`] DIPs) of the canvas stay inside the viewport on
/// each axis, or the canvas's whole extent when that is smaller (spec 05 §5). Applied after
/// every zoom and pan, so the image cannot be lost off-screen.
pub fn clamp_center(v: &mut ViewState, viewport: Size, canvas: Size, keep: f64) {
    if v.zoom.is_nan() || v.zoom <= 0.0 || viewport.width <= 0.0 || viewport.height <= 0.0 {
        return;
    }
    // `f64::clamp` panics on an inverted range, which rounding could produce.
    let clamp = |c: f64, (lo, hi): (f64, f64)| if lo > hi { (lo + hi) / 2.0 } else { c.clamp(lo, hi) };
    v.center = Point::new(
        clamp(
            v.center.x,
            center_range(canvas.width, viewport.width, v.zoom, keep),
        ),
        clamp(
            v.center.y,
            center_range(canvas.height, viewport.height, v.zoom, keep),
        ),
    );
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

    /// Visible extent of the canvas inside the viewport on each axis, in window pixels.
    fn shown(vp: Rect, canvas: Size, v: &ViewState) -> (f64, f64) {
        let r = CanvasView::new(vp, canvas, v).canvas_on_screen();
        let w = r.right().min(vp.right()) - r.x.max(vp.x);
        let h = r.bottom().min(vp.bottom()) - r.y.max(vp.y);
        (w, h)
    }

    fn size(r: Rect) -> Size {
        Size::new(r.width, r.height)
    }

    #[test]
    fn clamp_keeps_64_pixels_of_a_large_canvas_on_screen() {
        let vp = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let canvas = Size::new(4000.0, 3000.0);
        let mut v = ViewState {
            zoom: 1.0,
            center: Point::new(-5000.0, 9000.0),
            fit: false,
        };
        clamp_center(&mut v, size(vp), canvas, 64.0);
        // Moved the least: the right edge 64 px right of the viewport's left edge, the top
        // edge 64 px above its bottom.
        assert_eq!(v.center, Point::new(-436.0, 3336.0));
        assert_eq!(shown(vp, canvas, &v), (64.0, 64.0));
        // Inside the range nothing moves.
        let mut u = ViewState {
            center: Point::new(100.0, 2900.0),
            ..v
        };
        clamp_center(&mut u, size(vp), canvas, 64.0);
        assert_eq!(u.center, Point::new(100.0, 2900.0));
        // The distance follows the DPI (128 px at 200%).
        clamp_center(&mut v, size(vp), canvas, 128.0);
        assert_eq!(v.center, Point::new(-372.0, 3272.0));
    }

    #[test]
    fn clamp_keeps_a_small_canvas_whole() {
        let vp = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let canvas = Size::new(40.0, 20.0);
        let mut v = ViewState {
            zoom: 1.0,
            center: Point::new(900.0, -900.0),
            fit: false,
        };
        clamp_center(&mut v, size(vp), canvas, 64.0);
        assert_eq!(shown(vp, canvas, &v), (40.0, 20.0));
        // Pushed against the left and bottom edges of the viewport, not further.
        let r = CanvasView::new(vp, canvas, &v).canvas_on_screen();
        assert_eq!((r.x, r.bottom()), (0.0, 800.0));
        // A viewport narrower than the distance: the canvas still covers all of it.
        let mut v = ViewState {
            zoom: 2.0,
            center: Point::new(-100.0, 100.0),
            fit: false,
        };
        clamp_center(&mut v, Size::new(30.0, 30.0), Size::new(1000.0, 1000.0), 64.0);
        assert_eq!(v.center, Point::new(7.5, 100.0));
    }

    #[test]
    fn wheel_zoom_outside_the_canvas_cannot_lose_it() {
        // Zooming in with the cursor in an empty corner used to push the image away.
        let vp = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let canvas = Size::new(2000.0, 1000.0);
        let mut v = ViewState::fitted(canvas, size(vp), 16.0);
        let corner = Point::new(995.0, 795.0);
        for _ in 0..30 {
            let z = step_zoom(v.zoom, 1);
            zoom_at(&mut v, vp, canvas, z, corner);
            clamp_center(&mut v, size(vp), canvas, 64.0);
            let (w, h) = shown(vp, canvas, &v);
            assert!(w >= 63.0 && h >= 63.0, "zoom {}: {w} × {h}", v.zoom);
        }
        // Panning far away stops with the image still in view.
        pan(&mut v, -1e6, -1e6);
        clamp_center(&mut v, size(vp), canvas, 64.0);
        let (w, h) = shown(vp, canvas, &v);
        assert!(w >= 63.0 && h >= 63.0, "{w} × {h}");
    }

    #[test]
    fn zoom_inside_the_canvas_stays_anchored() {
        let vp = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let canvas = Size::new(4000.0, 3000.0);
        let mut v = ViewState::fitted(canvas, size(vp), 16.0);
        let anchor = Point::new(400.0, 300.0);
        let before = CanvasView::new(vp, canvas, &v).to_canvas(anchor);
        zoom_at(&mut v, vp, canvas, 4.0, anchor);
        let unclamped = v.center;
        clamp_center(&mut v, size(vp), canvas, 64.0);
        assert_eq!(v.center, unclamped);
        let after = CanvasView::new(vp, canvas, &v).to_canvas(anchor);
        assert!(before.dist(after) <= 0.25);
        // The fitted view is always within range.
        let mut f = ViewState::fitted(canvas, size(vp), 16.0);
        let c = f.center;
        clamp_center(&mut f, size(vp), canvas, 64.0);
        assert_eq!(f.center, c);
    }
}
