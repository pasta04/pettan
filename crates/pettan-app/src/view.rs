//! View state that is not part of the session and not undoable (spec 05 §5). Pure.

use pettan_core::command::Tool;
use pettan_core::geom::{Point, Size};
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
}
