//! The canvas: checkerboard, the underlay and the latest render result (spec 05 §6.2). Pure.

use super::{theme, Color, Painter, Scale};
use crate::view::CanvasView;
use pettan_core::geom::{Point, Rect};

/// What the canvas area shows for the active document.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanvasModel {
    pub view: CanvasView,
    /// Where the latest render result goes, in window pixels: the canvas area it covers
    /// under the current view. `None` until a result for this document arrives.
    pub bitmap: Option<Rect>,
    /// Where the underlay (a render of the whole canvas) goes, in window pixels. It shows only
    /// where `bitmap` does not reach, so the background never shows inside the canvas.
    pub underlay: Option<Rect>,
    /// The area around the canvas is shown too (crop and straighten tools, spec 05 §6.3):
    /// the checkerboard fills the whole viewport and the bitmap is not clipped to the canvas.
    pub outside: bool,
}

impl CanvasModel {
    /// Nearest-neighbour from 400% so pixels look square (spec 05 §6.2).
    pub fn nearest(&self) -> bool {
        self.view.zoom >= theme::NEAREST_ZOOM
    }
}

/// The light squares of a checkerboard of `cell`-pixel squares anchored at `(ox, oy)`,
/// limited to `area` (the dark colour is filled underneath).
pub fn checker_cells(area: Rect, ox: f64, oy: f64, cell: f64) -> Vec<Rect> {
    let mut out = Vec::new();
    if area.is_empty() || cell <= 0.0 {
        return out;
    }
    let i0 = ((area.x - ox) / cell).floor() as i64;
    let j0 = ((area.y - oy) / cell).floor() as i64;
    let i1 = ((area.right() - ox) / cell).ceil() as i64;
    let j1 = ((area.bottom() - oy) / cell).ceil() as i64;
    for j in j0..j1 {
        for i in i0..i1 {
            if (i + j).rem_euclid(2) == 0 {
                continue;
            }
            let r = Rect::new(ox + i as f64 * cell, oy + j as f64 * cell, cell, cell);
            if let Some(r) = r.intersect(&area) {
                out.push(r);
            }
        }
    }
    out
}

/// [`Painter::fill_checker`] one square at a time.
pub fn fill_checker_squares<P: Painter + ?Sized>(
    p: &mut P,
    area: Rect,
    origin: Point,
    cell: f64,
    dark: Color,
    light: Color,
) {
    p.fill_rect(area, dark);
    for r in checker_cells(area, origin.x, origin.y, cell) {
        p.fill_rect(r, light);
    }
}

/// One tile of the checkerboard, `2 * cell` pixels square, as premultiplied BGRA rows (the
/// colours are opaque): dark top-left and bottom-right squares, like [`checker_cells`] at
/// its origin. Repeated from the origin, it draws the same squares.
pub fn checker_tile(cell: u32, dark: Color, light: Color) -> Vec<u8> {
    let side = 2 * cell as usize;
    let mut out = Vec::with_capacity(side * side * 4);
    for y in 0..side {
        for x in 0..side {
            let c = if (x / cell as usize + y / cell as usize).is_multiple_of(2) {
                dark
            } else {
                light
            };
            out.extend_from_slice(&[c.b, c.g, c.r, c.a]);
        }
    }
    out
}

/// `a` without `b`, as up to 4 rectangles: the bands above and below `b`, then the parts left
/// and right of it.
pub fn rect_minus(a: Rect, b: Rect) -> Vec<Rect> {
    let Some(i) = a.intersect(&b) else {
        return vec![a];
    };
    let parts = [
        Rect::new(a.x, a.y, a.width, i.y - a.y),
        Rect::new(a.x, i.bottom(), a.width, a.bottom() - i.bottom()),
        Rect::new(a.x, i.y, i.x - a.x, i.height),
        Rect::new(i.right(), i.y, a.right() - i.right(), i.height),
    ];
    parts
        .into_iter()
        .filter(|r| r.width > 0.0 && r.height > 0.0)
        .collect()
}

/// Draws the canvas of the active document inside its viewport.
pub fn paint_canvas(p: &mut dyn Painter, m: &CanvasModel, scale: Scale) {
    let vp = m.view.viewport;
    let area = if m.outside {
        Some(vp).filter(|r| !r.is_empty())
    } else {
        m.view.canvas_on_screen().intersect(&vp)
    };
    let Some(area) = area else {
        return;
    };
    p.push_clip(vp);
    p.fill_checker(
        area,
        m.view.origin(),
        scale.px(theme::CHECKER_CELL).max(1.0),
        theme::CHECKER_DARK,
        theme::CHECKER_LIGHT,
    );
    if let Some(under) = m.underlay {
        // Only around the latest result: where it reaches, its transparent pixels must show
        // the checkerboard, not the underlay. The underlay covers the canvas only.
        if let Some(canvas) = m.view.canvas_on_screen().intersect(&area) {
            let pieces = match m.bitmap {
                Some(b) => rect_minus(canvas, b),
                None => vec![canvas],
            };
            for r in pieces {
                p.push_clip(r);
                p.draw_canvas_underlay(under, m.nearest());
                p.pop_clip();
            }
        }
    }
    if let Some(dest) = m.bitmap {
        // Outside the crop and straighten tools only the canvas is shown, even while the
        // last result still covers more (just after leaving those tools).
        if !m.outside {
            p.push_clip(area);
        }
        p.draw_canvas_bitmap(dest, 1.0, m.nearest());
        if !m.outside {
            p.pop_clip();
        }
    }
    p.pop_clip();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_minus_leaves_the_frame_around_the_hole() {
        let a = Rect::new(0.0, 0.0, 100.0, 80.0);
        assert_eq!(rect_minus(a, Rect::new(200.0, 0.0, 10.0, 10.0)), vec![a]);
        assert!(rect_minus(a, Rect::new(-1.0, -1.0, 102.0, 82.0)).is_empty());
        assert_eq!(
            rect_minus(a, Rect::new(20.0, 10.0, 50.0, 40.0)),
            vec![
                Rect::new(0.0, 0.0, 100.0, 10.0),
                Rect::new(0.0, 50.0, 100.0, 30.0),
                Rect::new(0.0, 10.0, 20.0, 40.0),
                Rect::new(70.0, 10.0, 30.0, 40.0),
            ]
        );
        // Sticking out on the left: no left part.
        assert_eq!(
            rect_minus(a, Rect::new(-10.0, 0.0, 50.0, 80.0)),
            vec![Rect::new(40.0, 0.0, 60.0, 80.0)]
        );
    }

    #[test]
    fn the_tile_repeats_the_squares() {
        let (dark, light) = (Color::hex(0x101010), Color::hex(0xf0f0f0));
        let cell = 3u32;
        let tile = checker_tile(cell, dark, light);
        let side = 2 * cell as usize;
        assert_eq!(tile.len(), side * side * 4);
        // Every pixel of a 4 × 4-tile area, anchored at the origin, has the colour the
        // squares of `checker_cells` give it.
        let area = Rect::new(0.0, 0.0, 4.0 * side as f64, 4.0 * side as f64);
        let lights = checker_cells(area, 0.0, 0.0, cell as f64);
        for y in 0..4 * side {
            for x in 0..4 * side {
                let at = Point::new(x as f64 + 0.5, y as f64 + 0.5);
                let is_light = lights.iter().any(|r| r.contains(at));
                let i = ((y % side) * side + x % side) * 4;
                let want = if is_light { light } else { dark };
                assert_eq!(&tile[i..i + 4], &[want.b, want.g, want.r, want.a], "({x}, {y})");
            }
        }
    }

    #[test]
    fn checkerboard_alternates_and_is_clipped() {
        let cells = checker_cells(Rect::new(0.0, 0.0, 16.0, 16.0), 0.0, 0.0, 8.0);
        assert_eq!(
            cells,
            vec![Rect::new(8.0, 0.0, 8.0, 8.0), Rect::new(0.0, 8.0, 8.0, 8.0)]
        );
        // Anchored off the area: partial cells are clipped.
        let cells = checker_cells(Rect::new(0.0, 0.0, 10.0, 4.0), -4.0, 0.0, 8.0);
        assert_eq!(cells, vec![Rect::new(4.0, 0.0, 6.0, 4.0)]);
        assert!(checker_cells(Rect::new(0.0, 0.0, 0.0, 4.0), 0.0, 0.0, 8.0).is_empty());
    }
}
