//! Detected regions drawn over the canvas (spec 05 §7.9), with the look of the preview
//! overlay (spec 02 §9.2): `#ff3060` lines 3 px wide with a 1 px white rim, and the region
//! number at the centre in white on a `#ff3060` patch. Pure.

use super::{text_style, Color, Painter, Scale, TextAlign};
use crate::view::CanvasView;
use pettan_core::geom::{Point, Rect};
use pettan_core::model::Region;

pub const REGION_COLOR: Color = Color::hex(0xff3060);
/// The rim of the lines and the label text are pure white, as in the preview.
const WHITE: Color = Color::hex(0xffffff);
/// Size of the region numbers, in DIPs.
const LABEL_SIZE: f64 = 16.0;

/// The region whose frame contains canvas point `p` (the smallest one when frames
/// overlap), for double-click extraction (spec 05 §7.9).
pub fn region_at(regions: &[Region], p: Point) -> Option<u32> {
    regions
        .iter()
        .filter(|r| r.rect.contains(p, 0.0))
        .min_by(|a, b| {
            let area = |r: &Region| r.rect.width * r.rect.height;
            area(a).total_cmp(&area(b))
        })
        .map(|r| r.index)
}

pub fn paint_regions(p: &mut dyn Painter, cv: &CanvasView, regions: &[Region], scale: Scale) {
    let line = scale.line(3.0);
    let rim = line + 2.0 * scale.line(1.0);
    for reg in regions {
        let pts = reg.rect.corners().map(|c| cv.to_screen(c));
        p.polygon(&pts, None, Some((WHITE, rim)));
        p.polygon(&pts, None, Some((REGION_COLOR, line)));
    }
    let style = text_style(scale, LABEL_SIZE, TextAlign::Center);
    let pad = scale.px(5.0);
    for reg in regions {
        let label = reg.index.to_string();
        let size = p.measure_text(&label, style);
        let c = cv.to_screen(reg.rect.center());
        let w = size.width.ceil() + 2.0 * pad;
        let h = size.height.ceil() + pad;
        let r = Rect::new((c.x - w / 2.0).round(), (c.y - h / 2.0).round(), w, h);
        p.fill_rect(r, REGION_COLOR);
        p.text(&label, r, style, WHITE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pettan_core::geom::RotRect;

    fn region(index: u32, cx: f64, cy: f64, w: f64, h: f64) -> Region {
        Region {
            index,
            rect: RotRect {
                cx,
                cy,
                width: w,
                height: h,
                angle: 0.0,
            },
            confidence: 1.0,
        }
    }

    #[test]
    fn finds_the_smallest_region_under_the_point() {
        let regions = [
            region(1, 50.0, 50.0, 100.0, 100.0),
            region(2, 40.0, 40.0, 20.0, 20.0),
            region(3, 300.0, 50.0, 50.0, 50.0),
        ];
        assert_eq!(region_at(&regions, Point::new(80.0, 80.0)), Some(1));
        assert_eq!(region_at(&regions, Point::new(41.0, 39.0)), Some(2));
        assert_eq!(region_at(&regions, Point::new(310.0, 60.0)), Some(3));
        assert_eq!(region_at(&regions, Point::new(200.0, 50.0)), None);
    }
}
