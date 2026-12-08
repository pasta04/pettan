//! The canvas: checkerboard and the latest render result (spec 05 §6.2). Pure.

use super::{theme, Painter, Scale};
use crate::view::CanvasView;
use pettan_core::geom::Rect;

/// What the canvas area shows for the active document.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanvasModel {
    pub view: CanvasView,
    /// Where the latest render result goes, in window pixels: the canvas area it covers
    /// under the current view. `None` until a result for this document arrives.
    pub bitmap: Option<Rect>,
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
    p.fill_rect(area, theme::CHECKER_DARK);
    let o = m.view.origin();
    for r in checker_cells(area, o.x, o.y, scale.px(theme::CHECKER_CELL).max(1.0)) {
        p.fill_rect(r, theme::CHECKER_LIGHT);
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
