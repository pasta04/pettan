//! Straighten tool: a line drawn on the canvas → rotation angle (spec 05 §8.3). Pure.

use crate::ui::{text_style, theme, Color, Painter, Scale, TextAlign};
use pettan_core::geom::{Point, Rect};

/// Shorter lines do nothing (spec 05 §8.3: 10 px on screen; DIPs like every UI size, §7).
pub const MIN_LINE: f64 = 10.0;
pub const LINE_COLOR: Color = theme::ACCENT;
const LINE_SHADOW: Color = Color {
    r: 0,
    g: 0,
    b: 0,
    a: 160,
};

/// Angle of the line from `a` to `b` in degrees, clockwise from the x axis (spec 01 §2.1).
pub fn line_angle(a: Point, b: Point) -> f64 {
    (b.y - a.y).atan2(b.x - a.x).to_degrees()
}

/// Deviation from the nearest horizontal or vertical: `δ = a − 90·round(a / 90)`, in
/// `[-45, 45]` (spec 05 §8.3).
pub fn deviation(angle: f64) -> f64 {
    angle - 90.0 * (angle / 90.0).round()
}

/// The `rotate` angle for a line drawn from `a` to `b` (window pixels): `−δ`, or `None`
/// when the line is shorter than `min_len` pixels or already level.
pub fn rotation_for_line(a: Point, b: Point, min_len: f64) -> Option<f64> {
    if a.dist(b) < min_len {
        return None;
    }
    let d = deviation(line_angle(a, b));
    (d != 0.0).then_some(-d)
}

/// The label shown while drawing: the deviation that will be corrected.
pub fn angle_label(a: Point, b: Point) -> String {
    let d = (deviation(line_angle(a, b)) * 100.0).round() / 100.0;
    let d = if d == 0.0 { 0.0 } else { d };
    format!("{d:.2}°")
}

/// Draws the line being drawn and its angle next to the end point.
pub fn paint_line(p: &mut dyn Painter, a: Point, b: Point, scale: Scale) {
    let w = scale.line(2.0);
    p.line(a, b, LINE_SHADOW, w + 2.0);
    p.line(a, b, LINE_COLOR, w);
    let style = text_style(scale, theme::FONT_SIZE, TextAlign::Center);
    let label = angle_label(a, b);
    let size = p.measure_text(&label, style);
    let pad = scale.px(6.0);
    let off = scale.px(12.0);
    let r = Rect::new(
        (b.x + off).round(),
        (b.y + off).round(),
        size.width.ceil() + 2.0 * pad,
        scale.px(22.0),
    );
    p.fill_rounded_rect(r, scale.px(4.0), theme::TOAST_BACKGROUND);
    p.text(&label, r, style, theme::TEXT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn angles_are_clockwise_from_x() {
        let o = Point::new(0.0, 0.0);
        assert_eq!(line_angle(o, Point::new(1.0, 0.0)), 0.0);
        assert!((line_angle(o, Point::new(1.0, 1.0)) - 45.0).abs() < 1e-12);
        assert!((line_angle(o, Point::new(0.0, -1.0)) + 90.0).abs() < 1e-12);
        assert!((line_angle(o, Point::new(-1.0, 0.0)) - 180.0).abs() < 1e-12);
    }

    #[test]
    fn deviation_is_from_the_nearest_axis() {
        assert!((deviation(3.0) - 3.0).abs() < 1e-12);
        assert!((deviation(-2.5) + 2.5).abs() < 1e-12);
        assert!((deviation(88.0) + 2.0).abs() < 1e-12);
        assert!((deviation(179.0) + 1.0).abs() < 1e-12);
        assert!((deviation(-93.0) + 3.0).abs() < 1e-12);
        for a in [-180.0, -135.0, -45.0, 0.0, 44.9, 45.0, 135.0, 180.0] {
            let d = deviation(a);
            assert!((-45.0..=45.0).contains(&d), "{a} → {d}");
        }
    }

    #[test]
    fn line_to_rotation() {
        // A line sloping down to the right by 2° (clockwise) is corrected by −2°.
        let a = Point::new(100.0, 100.0);
        let t = 2f64.to_radians();
        let b = Point::new(100.0 + 300.0 * t.cos(), 100.0 + 300.0 * t.sin());
        assert!((rotation_for_line(a, b, MIN_LINE).unwrap() + 2.0).abs() < 1e-9);
        // Drawn backwards, the same line gives the same correction.
        assert!((rotation_for_line(b, a, MIN_LINE).unwrap() + 2.0).abs() < 1e-9);
        // A nearly vertical line at 93° deviates by 3° and is turned back by −3°.
        let t = 93f64.to_radians();
        let c = Point::new(100.0 + 200.0 * t.cos(), 100.0 + 200.0 * t.sin());
        assert!((rotation_for_line(a, c, MIN_LINE).unwrap() + 3.0).abs() < 1e-9);
        // Too short, or already level.
        assert_eq!(rotation_for_line(a, Point::new(109.0, 100.0), MIN_LINE), None);
        assert_eq!(rotation_for_line(a, Point::new(200.0, 100.0), MIN_LINE), None);
        assert_eq!(angle_label(a, b), "2.00°");
        assert_eq!(angle_label(a, Point::new(200.0, 100.0)), "0.00°");
    }
}
