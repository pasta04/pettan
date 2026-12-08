//! Status bar (spec 05 §7.7). Pure.

use super::{text_style, theme, FrameModel, Painter, Scale, TextAlign};
use pettan_core::geom::Rect;

pub const BUSY_TEXT: &str = "処理中…";
/// Reserves room for the coordinates so the items after them do not jump around.
const COORDS_SAMPLE: &str = "x: 00000  y: 00000";

/// Zoom as a percentage: whole numbers from 10%, one decimal below.
pub fn zoom_text(zoom: f64) -> String {
    let pct = zoom * 100.0;
    if pct >= 9.95 {
        format!("{}%", pct.round())
    } else {
        format!("{:.1}%", pct)
    }
}

/// Degrees with two decimals, without a "-0.00".
pub fn angle_text(angle: f64) -> String {
    let a = (angle * 100.0).round() / 100.0;
    let a = if a == 0.0 { 0.0 } else { a };
    format!("角度 {a:.2}°")
}

/// One item of the status bar.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusItem {
    pub text: String,
    /// Width is at least that of this text.
    pub min_text: Option<&'static str>,
}

impl StatusItem {
    fn new(text: String) -> StatusItem {
        StatusItem { text, min_text: None }
    }
}

/// Left and right (right-aligned) items, in order (spec 05 §7.7).
pub fn status_items(model: &FrameModel) -> (Vec<StatusItem>, Vec<StatusItem>) {
    let mut left = Vec::new();
    let mut right = Vec::new();
    if let Some(i) = &model.image {
        left.push(StatusItem::new(format!("{} × {} px", i.width, i.height)));
        left.push(StatusItem::new(format!("{} dpi", i.dpi.round())));
        left.push(StatusItem::new(zoom_text(i.zoom)));
        // With the crop tool, the selection replaces the coordinates (spec 05 §7.7).
        let coords = match &model.tools.crop {
            Some(c) => super::tools::crop::status_text(&c.rect),
            None => i
                .cursor
                .map(|(x, y)| format!("x: {x}  y: {y}"))
                .unwrap_or_default(),
        };
        left.push(StatusItem {
            text: coords,
            min_text: Some(COORDS_SAMPLE),
        });
        left.push(StatusItem::new(angle_text(i.angle)));
        if let Some(n) = i.detections {
            right.push(StatusItem::new(format!("検出 {n} 件")));
        }
    }
    if model.busy {
        right.push(StatusItem::new(BUSY_TEXT.to_string()));
    }
    (left, right)
}

/// Draws the items in `inner` with separator lines between them.
pub fn paint_status(p: &mut dyn Painter, inner: Rect, model: &FrameModel, scale: Scale) {
    use theme::*;
    let (left, right) = status_items(model);
    let style = text_style(scale, FONT_SIZE, TextAlign::Leading);
    let gap = scale.px(STATUS_PADDING);
    let bw = scale.line(BORDER_WIDTH);
    let sep_inset = scale.px(5.0);
    let width_of = |p: &mut dyn Painter, it: &StatusItem| {
        let w = p.measure_text(&it.text, style).width;
        let min = it.min_text.map_or(0.0, |s| p.measure_text(s, style).width);
        w.max(min).ceil()
    };
    let sep = |p: &mut dyn Painter, x: f64| {
        let r = Rect::new(
            x,
            inner.y + sep_inset,
            bw,
            (inner.height - 2.0 * sep_inset).max(0.0),
        );
        p.fill_rect(r, BORDER);
    };

    let mut x = inner.x;
    for (i, it) in left.iter().enumerate() {
        if i > 0 {
            sep(p, x);
            x += bw + gap;
        }
        let w = width_of(p, it);
        let r = Rect::new(x, inner.y, w.min((inner.right() - x).max(0.0)), inner.height);
        p.text(&it.text, r, style, TEXT_WEAK);
        x += w + gap;
    }
    let mut x = inner.right();
    for (i, it) in right.iter().rev().enumerate() {
        if i > 0 {
            x -= gap;
            sep(p, x);
            x -= bw + gap;
        }
        let w = width_of(p, it);
        x -= w;
        let color = if it.text == BUSY_TEXT { TEXT } else { TEXT_WEAK };
        p.text(&it.text, Rect::new(x, inner.y, w, inner.height), style, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::ImageInfo;

    #[test]
    fn formats() {
        assert_eq!(zoom_text(0.25), "25%");
        assert_eq!(zoom_text(4.0), "400%");
        assert_eq!(zoom_text(0.0999), "10%");
        assert_eq!(zoom_text(0.05), "5.0%");
        assert_eq!(zoom_text(1.0 / 1.25), "80%");
        assert_eq!(angle_text(-1.3), "角度 -1.30°");
        assert_eq!(angle_text(-0.001), "角度 0.00°");
    }

    #[test]
    fn items_follow_the_spec_order() {
        let mut m = FrameModel {
            image: Some(ImageInfo {
                width: 4960,
                height: 7016,
                dpi: 600.0,
                zoom: 0.25,
                angle: -1.3,
                cursor: Some((1234, 567)),
                detections: Some(3),
            }),
            busy: true,
            ..FrameModel::default()
        };
        let (l, r) = status_items(&m);
        let l: Vec<&str> = l.iter().map(|i| i.text.as_str()).collect();
        let r: Vec<&str> = r.iter().map(|i| i.text.as_str()).collect();
        assert_eq!(
            l,
            [
                "4960 × 7016 px",
                "600 dpi",
                "25%",
                "x: 1234  y: 567",
                "角度 -1.30°"
            ]
        );
        assert_eq!(r, ["検出 3 件", BUSY_TEXT]);

        m.image.as_mut().unwrap().cursor = None;
        m.image.as_mut().unwrap().detections = None;
        m.busy = false;
        let (l, r) = status_items(&m);
        assert_eq!(l[3].text, "");
        assert!(r.is_empty());
        assert!(status_items(&FrameModel::default()).0.is_empty());

        m.tools.crop = Some(crate::ui::tools::CropModel {
            rect: pettan_core::geom::RotRect {
                cx: 0.0,
                cy: 0.0,
                width: 300.0,
                height: 200.0,
                angle: 1.5,
            },
            rotating: false,
        });
        assert_eq!(status_items(&m).0[3].text, "300 × 200、1.50°");
    }
}
