//! Canvas tools (spec 05 §8) and what they draw over the canvas. Pure.
//!
//! Move (§8.1), crop (§8.2), straighten (§8.3), the detection overlay (§7.9) and the keys of
//! spec 05 §7.5 that belong to the toolbar and the tools.

pub mod crop;
pub mod cursor;
pub mod move_tool;
pub mod straighten;

use super::input::{Key, Modifiers};
use super::toolbar::{ToolButton, ToolbarModel};
use super::{overlay, Color, Painter, Scale};
use crate::view::CanvasView;
use pettan_core::command::Tool;
use pettan_core::geom::{Point, RotRect, Size};
use pettan_core::model::Region;

/// `Shift` while dragging something to move it (spec 05 §8.1, §8.2): keeps only the part of the
/// displacement `d` (screen-aligned: window or canvas pixels) along the nearest of the
/// horizontal, vertical and 45-degree directions, with the boundaries at 22.5 degrees between
/// them. The object then moves on a straight line through where the drag started.
pub fn constrain_move(d: Point) -> Point {
    if d.x == 0.0 && d.y == 0.0 {
        return d;
    }
    // Octant of the drag direction; unnormalised unit steps keep the axes exact.
    let k = (d.y.atan2(d.x) / std::f64::consts::FRAC_PI_4).round() as i64;
    let (ux, uy) = match k.rem_euclid(8) {
        0 => (1.0, 0.0),
        1 => (1.0, 1.0),
        2 => (0.0, 1.0),
        3 => (-1.0, 1.0),
        4 => (-1.0, 0.0),
        5 => (-1.0, -1.0),
        6 => (0.0, -1.0),
        _ => (1.0, -1.0),
    };
    let t = (d.x * ux + d.y * uy) / (ux * ux + uy * uy);
    Point::new(t * ux, t * uy)
}

/// What the toolbar and the tools show in a frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolsModel {
    pub toolbar: ToolbarModel,
    /// The crop frame (canvas coordinates) while the crop tool is active on a document.
    pub crop: Option<CropModel>,
    /// The straighten line being drawn, in window pixels.
    pub line: Option<(Point, Point)>,
    /// Detected regions to outline (spec 05 §7.9).
    pub regions: Vec<Region>,
    /// Handles of the selected image layer for the move tool, in window pixels (spec 05 §8.1).
    pub move_handles: Option<[Point; 8]>,
    /// What the crop and straighten tools show around the canvas (spec 05 §6.3).
    pub outside: Option<OutsideModel>,
}

/// The area around the canvas while the crop or straighten tool is active (spec 05 §6.3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutsideModel {
    /// Corners of the original extent (spec 01 §5) in canvas coordinates, outlined faintly.
    pub extent: [Point; 4],
    /// Darken everything outside a canvas of this size (straighten tool; the crop tool
    /// darkens outside its own frame instead).
    pub shade_canvas: Option<Size>,
}

/// The faint outline of the original extent (spec 05 §6.3).
pub const EXTENT_COLOR: Color = Color {
    r: 255,
    g: 255,
    b: 255,
    a: 120,
};
const EXTENT_SHADOW: Color = Color {
    r: 0,
    g: 0,
    b: 0,
    a: 70,
};

/// The canvas `size` as corner points (top-left, top-right, bottom-right, bottom-left).
pub fn canvas_corners(size: Size) -> [Point; 4] {
    [
        Point::new(0.0, 0.0),
        Point::new(size.width, 0.0),
        Point::new(size.width, size.height),
        Point::new(0.0, size.height),
    ]
}

/// Darkens outside the canvas for the straighten tool (the crop tool shades its own frame).
fn paint_outside_shade(p: &mut dyn Painter, cv: &CanvasView, o: &OutsideModel) {
    if let Some(size) = o.shade_canvas {
        let corners = canvas_corners(size).map(|c| cv.to_screen(c));
        p.polygon(
            &crop::shade_outline(cv.viewport, &corners),
            Some(crop::SHADE),
            None,
        );
    }
}

fn paint_extent(p: &mut dyn Painter, cv: &CanvasView, o: &OutsideModel, scale: Scale) {
    let pts = o.extent.map(|c| cv.to_screen(c));
    let thin = scale.line(1.0);
    p.polygon(&pts, None, Some((EXTENT_SHADOW, thin * 3.0)));
    p.polygon(&pts, None, Some((EXTENT_COLOR, thin)));
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CropModel {
    pub rect: RotRect,
    /// Being turned: the guides become a 9 × 9 grid (spec 05 §8.2).
    pub rotating: bool,
}

/// Keys of spec 05 §7.5 handled by the toolbar and the tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolShortcut {
    /// The same as clicking the toolbar button.
    Button(ToolButton),
    /// `D`: `set_show_regions` without `on` (toggle).
    ToggleRegions,
    /// `Enter`: confirm inside a tool.
    Confirm,
    /// `Esc`: cancel inside a tool.
    Cancel,
}

pub fn tool_shortcut(key: Key, m: Modifiers) -> Option<ToolShortcut> {
    use ToolShortcut::*;
    let plain = !m.ctrl && !m.alt && !m.shift;
    let shift_only = m.shift && !m.ctrl && !m.alt;
    let ctrl_only = m.ctrl && !m.shift && !m.alt;
    Some(match key {
        Key::Char('H') if plain => Button(ToolButton::Tool(Tool::Hand)),
        Key::Char('V') if plain => Button(ToolButton::Tool(Tool::Move)),
        Key::Char('C') if plain => Button(ToolButton::Tool(Tool::Crop)),
        Key::Char('S') if plain => Button(ToolButton::Tool(Tool::Straighten)),
        Key::Char('R') if plain => Button(ToolButton::RotateRight),
        Key::Char('R') if shift_only => Button(ToolButton::RotateLeft),
        Key::Char('F') if plain => Button(ToolButton::FlipHorizontal),
        Key::Char('F') if shift_only => Button(ToolButton::FlipVertical),
        Key::Char('D') if plain => ToggleRegions,
        Key::Char('D') if ctrl_only => Button(ToolButton::AutoExtract),
        Key::Char('L') if ctrl_only => Button(ToolButton::AutoStraighten),
        Key::Enter if plain => Confirm,
        Key::Escape if plain => Cancel,
        _ => return None,
    })
}

/// Draws the shade outside the canvas, regions, the crop frame, the original extent and the
/// straighten line over the canvas viewport.
pub fn paint_overlays(p: &mut dyn Painter, cv: &CanvasView, m: &ToolsModel, scale: Scale) {
    if cv.viewport.is_empty() {
        return;
    }
    p.push_clip(cv.viewport);
    if let Some(o) = &m.outside {
        paint_outside_shade(p, cv, o);
    }
    overlay::paint_regions(p, cv, &m.regions, scale);
    if let Some(c) = &m.crop {
        crop::paint_crop(p, cv, &c.rect, c.rotating, scale);
    }
    if let Some(o) = &m.outside {
        paint_extent(p, cv, o, scale);
    }
    if let Some((a, b)) = m.line {
        straighten::paint_line(p, a, b, scale);
    }
    if let Some(h) = &m.move_handles {
        move_tool::paint(p, h, scale);
    }
    p.pop_clip();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_drags_keep_to_horizontal_vertical_or_diagonal_lines() {
        let c = |x, y| constrain_move(Point::new(x, y));
        // Mostly sideways: horizontal, the small vertical part dropped.
        assert_eq!(c(30.0, 4.0), Point::new(30.0, 0.0));
        assert_eq!(c(-30.0, 4.0), Point::new(-30.0, 0.0));
        assert_eq!(c(3.0, -40.0), Point::new(0.0, -40.0));
        assert_eq!(c(-3.0, 40.0), Point::new(0.0, 40.0));
        // Near 45 degrees: the diagonal, with the projected length.
        assert_eq!(c(30.0, 20.0), Point::new(25.0, 25.0));
        assert_eq!(c(-30.0, 20.0), Point::new(-25.0, 25.0));
        assert_eq!(c(20.0, -30.0), Point::new(25.0, -25.0));
        // The boundaries are at 22.5 degrees.
        let (s, co) = 22.4f64.to_radians().sin_cos();
        assert_eq!(c(100.0 * co, 100.0 * s).y, 0.0);
        let (s, co) = 22.6f64.to_radians().sin_cos();
        let p = c(100.0 * co, 100.0 * s);
        assert_eq!(p.x, p.y);
        assert_eq!(c(0.0, 0.0), Point::new(0.0, 0.0));
    }

    const NONE: Modifiers = Modifiers {
        ctrl: false,
        shift: false,
        alt: false,
    };
    const SHIFT: Modifiers = Modifiers { shift: true, ..NONE };
    const CTRL: Modifiers = Modifiers { ctrl: true, ..NONE };

    /// Records polygons only.
    #[derive(Default)]
    struct Polys(Vec<(Vec<Point>, Option<Color>, Option<Color>)>);

    impl Painter for Polys {
        fn fill_rect(&mut self, _: pettan_core::geom::Rect, _: Color) {}
        fn stroke_rect(&mut self, _: pettan_core::geom::Rect, _: Color, _: f64) {}
        fn fill_rounded_rect(&mut self, _: pettan_core::geom::Rect, _: f64, _: Color) {}
        fn line(&mut self, _: Point, _: Point, _: Color, _: f64) {}
        fn polygon(&mut self, pts: &[Point], fill: Option<Color>, stroke: Option<(Color, f64)>) {
            self.0.push((pts.to_vec(), fill, stroke.map(|s| s.0)));
        }
        fn text(&mut self, _: &str, _: pettan_core::geom::Rect, _: super::super::TextStyle, _: Color) {}
        fn measure_text(&mut self, _: &str, _: super::super::TextStyle) -> Size {
            Size::new(0.0, 0.0)
        }
        fn push_clip(&mut self, _: pettan_core::geom::Rect) {}
        fn pop_clip(&mut self) {}
        fn draw_canvas_bitmap(&mut self, _: pettan_core::geom::Rect, _: f64, _: bool) {}
        fn draw_canvas_underlay(&mut self, _: pettan_core::geom::Rect, _: bool) {}
    }

    #[test]
    fn straighten_shades_the_canvas_outside_and_outlines_the_extent() {
        use crate::view::ViewState;
        let vp = pettan_core::geom::Rect::new(0.0, 0.0, 400.0, 300.0);
        let v = ViewState {
            zoom: 1.0,
            center: Point::new(50.0, 25.0),
            fit: false,
        };
        let cv = CanvasView::new(vp, Size::new(100.0, 50.0), &v);
        let extent = canvas_corners(Size::new(300.0, 200.0)).map(|p| p - Point::new(100.0, 75.0));
        let m = ToolsModel {
            outside: Some(OutsideModel {
                extent,
                shade_canvas: Some(Size::new(100.0, 50.0)),
            }),
            ..ToolsModel::default()
        };
        let mut rec = Polys::default();
        paint_overlays(&mut rec, &cv, &m, Scale(1.0));
        // The shade: the viewport with the canvas (on screen) as a hole.
        let (pts, fill, _) = &rec.0[0];
        assert_eq!(*fill, Some(crop::SHADE));
        let hole = canvas_corners(Size::new(100.0, 50.0)).map(|c| cv.to_screen(c));
        assert!(hole.iter().all(|h| pts.contains(h)));
        // The extent outline, drawn last.
        let (pts, fill, stroke) = rec.0.last().unwrap();
        assert_eq!((*fill, *stroke), (None, Some(EXTENT_COLOR)));
        assert_eq!(pts[0], cv.to_screen(extent[0]));
        // The crop tool shades its own frame instead.
        let m = ToolsModel {
            outside: Some(OutsideModel {
                extent,
                shade_canvas: None,
            }),
            ..ToolsModel::default()
        };
        let mut rec = Polys::default();
        paint_overlays(&mut rec, &cv, &m, Scale(1.0));
        assert!(rec.0.iter().all(|(_, fill, _)| fill.is_none()));
    }

    #[test]
    fn keys_of_the_tools() {
        use ToolShortcut::*;
        let k = |c| Key::Char(c);
        assert_eq!(
            tool_shortcut(k('V'), NONE),
            Some(Button(ToolButton::Tool(Tool::Move)))
        );
        assert_eq!(
            tool_shortcut(k('C'), NONE),
            Some(Button(ToolButton::Tool(Tool::Crop)))
        );
        assert_eq!(
            tool_shortcut(k('S'), NONE),
            Some(Button(ToolButton::Tool(Tool::Straighten)))
        );
        // Ctrl+C / Ctrl+S / Ctrl+V are copy, export and paste (T5-1), not tools.
        assert_eq!(tool_shortcut(k('C'), CTRL), None);
        assert_eq!(tool_shortcut(k('S'), CTRL), None);
        assert_eq!(tool_shortcut(k('V'), CTRL), None);
        assert_eq!(tool_shortcut(k('R'), NONE), Some(Button(ToolButton::RotateRight)));
        assert_eq!(tool_shortcut(k('R'), SHIFT), Some(Button(ToolButton::RotateLeft)));
        assert_eq!(
            tool_shortcut(k('H'), NONE),
            Some(Button(ToolButton::Tool(Tool::Hand)))
        );
        assert_eq!(tool_shortcut(k('H'), SHIFT), None);
        assert_eq!(
            tool_shortcut(k('F'), NONE),
            Some(Button(ToolButton::FlipHorizontal))
        );
        assert_eq!(
            tool_shortcut(k('F'), SHIFT),
            Some(Button(ToolButton::FlipVertical))
        );
        assert_eq!(tool_shortcut(k('D'), NONE), Some(ToggleRegions));
        assert_eq!(tool_shortcut(k('D'), CTRL), Some(Button(ToolButton::AutoExtract)));
        assert_eq!(
            tool_shortcut(k('L'), CTRL),
            Some(Button(ToolButton::AutoStraighten))
        );
        assert_eq!(tool_shortcut(k('L'), NONE), None);
        assert_eq!(tool_shortcut(Key::Enter, NONE), Some(Confirm));
        assert_eq!(tool_shortcut(Key::Escape, NONE), Some(Cancel));
        assert_eq!(tool_shortcut(k('Z'), CTRL), None);
    }
}
