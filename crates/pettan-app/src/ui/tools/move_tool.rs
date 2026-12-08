//! Move tool geometry (spec 05 §8.1): the outline and 8 handles of the selected image
//! layer, what a press hits, and the layer transform a drag produces. Pure: the drag math
//! works in base space (spec 01 §2.2), where layer transforms are defined.

use crate::ui::{theme, Painter, Scale};
use pettan_core::geom::{normalize_angle, Affine, Point, Rect};
use pettan_core::model::{Frame, LayerTransform};

/// Layer pixel position of handle `i`: even = corners clockwise from the top left, odd =
/// edge midpoints between them.
pub fn handle_local(i: usize, w: f64, h: f64) -> Point {
    match i % 8 {
        0 => Point::new(0.0, 0.0),
        1 => Point::new(w / 2.0, 0.0),
        2 => Point::new(w, 0.0),
        3 => Point::new(w, h / 2.0),
        4 => Point::new(w, h),
        5 => Point::new(w / 2.0, h),
        6 => Point::new(0.0, h),
        _ => Point::new(0.0, h / 2.0),
    }
}

/// The selected image layer as the move tool sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerBox {
    pub width: f64,
    pub height: f64,
    pub transform: LayerTransform,
}

impl LayerBox {
    pub fn to_base(&self) -> Affine {
        self.transform.layer_to_base(self.width, self.height)
    }

    /// Handle positions in canvas pixels.
    pub fn handles_canvas(&self, frame: &Frame) -> [Point; 8] {
        let m = self.to_base().then(&frame.base_to_canvas());
        std::array::from_fn(|i| m.apply(handle_local(i, self.width, self.height)))
    }
}

/// What a press on the canvas grabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveHit {
    Handle(usize),
    Inside,
    Outside,
}

fn inside_convex(poly: &[Point; 4], p: Point) -> bool {
    let mut sign = 0.0;
    for i in 0..4 {
        let a = poly[i];
        let b = poly[(i + 1) % 4];
        let cross = (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
        if cross.abs() < 1e-12 {
            continue;
        }
        if sign == 0.0 {
            sign = cross.signum();
        } else if cross.signum() != sign {
            return false;
        }
    }
    true
}

/// Hit-tests window point `p` against handles given in window pixels.
pub fn hit(handles: &[Point; 8], p: Point, scale: Scale) -> MoveHit {
    let reach = (scale.px(theme::HANDLE_SIZE) / 2.0 + scale.px(theme::HANDLE_SLOP)).max(1.0);
    let near = (0..8)
        .filter(|&i| (handles[i].x - p.x).abs() <= reach && (handles[i].y - p.y).abs() <= reach)
        .min_by(|&a, &b| handles[a].dist(p).total_cmp(&handles[b].dist(p)));
    if let Some(i) = near {
        return MoveHit::Handle(i);
    }
    let corners = [handles[0], handles[2], handles[4], handles[6]];
    if inside_convex(&corners, p) {
        MoveHit::Inside
    } else {
        MoveHit::Outside
    }
}

/// The transform after dragging the layer by `d` (base space).
pub fn moved(t0: &LayerTransform, d: Point) -> LayerTransform {
    LayerTransform {
        tx: t0.tx + d.x,
        ty: t0.ty + d.y,
        ..*t0
    }
}

/// The transform after dragging handle `i` to base point `q`. Corners scale both axes,
/// keeping the aspect ratio unless `free` (Shift); edge handles scale one axis. The
/// opposite handle stays in place.
pub fn scaled(b: &LayerBox, i: usize, q: Point, free: bool) -> LayerTransform {
    let t0 = b.transform;
    let (w, h) = (b.width, b.height);
    let opp = (i + 4) % 8;
    let lo = handle_local(opp, w, h);
    let li = handle_local(i, w, h);
    let anchor = b.to_base().apply(lo);
    let unrot = Affine::rotate(-t0.rotation);
    let v = unrot.apply_vec(q - anchor);
    let u0 = Point::new(t0.scale_x * (li.x - lo.x), t0.scale_y * (li.y - lo.y));
    // Never shrink through zero: that would mirror the layer.
    let ratio = |a: f64, b: f64| if b.abs() < 1e-12 { 1.0 } else { (a / b).max(1e-6) };
    let (kx, ky) = if i % 2 == 1 {
        if u0.x.abs() > u0.y.abs() {
            (ratio(v.x, u0.x), 1.0)
        } else {
            (1.0, ratio(v.y, u0.y))
        }
    } else if free {
        (ratio(v.x, u0.x), ratio(v.y, u0.y))
    } else {
        let len2 = u0.x * u0.x + u0.y * u0.y;
        let k = if len2 > 0.0 {
            ((v.x * u0.x + v.y * u0.y) / len2).max(1e-6)
        } else {
            1.0
        };
        (k, k)
    };
    let mut t = LayerTransform {
        scale_x: t0.scale_x * kx,
        scale_y: t0.scale_y * ky,
        ..t0
    }
    .clamped();
    // Put the centre where the opposite handle stays fixed.
    let to_center = Point::new(w / 2.0 - lo.x, h / 2.0 - lo.y);
    let c = anchor
        + Affine::rotate(t.rotation).apply_vec(Point::new(t.scale_x * to_center.x, t.scale_y * to_center.y));
    t.tx = c.x - w / 2.0;
    t.ty = c.y - h / 2.0;
    t
}

/// The transform after dragging from base point `q0` to `q` outside the outline: a turn
/// about the layer centre, in steps of 15 degrees with `snap` (Shift).
pub fn rotated(b: &LayerBox, q0: Point, q: Point, snap: bool) -> LayerTransform {
    let t0 = b.transform;
    let c = Point::new(b.width / 2.0 + t0.tx, b.height / 2.0 + t0.ty);
    let a0 = (q0.y - c.y).atan2(q0.x - c.x).to_degrees();
    let a1 = (q.y - c.y).atan2(q.x - c.x).to_degrees();
    let mut r = normalize_angle(t0.rotation + a1 - a0);
    if snap {
        r = normalize_angle((r / theme::ROTATE_SNAP_DEG).round() * theme::ROTATE_SNAP_DEG);
    }
    LayerTransform { rotation: r, ..t0 }
}

/// Draws the outline and the handles (window pixels).
pub fn paint(p: &mut dyn Painter, handles: &[Point; 8], scale: Scale) {
    let corners = [handles[0], handles[2], handles[4], handles[6]];
    p.polygon(&corners, None, Some((theme::OUTLINE, scale.line(1.0))));
    let s = scale.px(theme::HANDLE_SIZE);
    for h in handles {
        let r = Rect::new((h.x - s / 2.0).round(), (h.y - s / 2.0).round(), s, s);
        p.fill_rect(r, theme::HANDLE_FILL);
        p.stroke_rect(r, theme::OUTLINE, scale.line(1.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn layer() -> LayerBox {
        LayerBox {
            width: 100.0,
            height: 50.0,
            transform: LayerTransform {
                tx: 10.0,
                ty: 20.0,
                ..LayerTransform::default()
            },
        }
    }

    #[test]
    fn handles_follow_frame_and_transform() {
        let f = Frame::initial(200.0, 100.0);
        let h = layer().handles_canvas(&f);
        assert_eq!(h[0], Point::new(10.0, 20.0));
        assert_eq!(h[4], Point::new(110.0, 70.0));
        assert_eq!(h[3], Point::new(110.0, 45.0));
        // A mirrored frame mirrors the outline on the canvas.
        let f = Frame {
            flip_h: true,
            ..Frame::initial(200.0, 100.0)
        };
        let h = layer().handles_canvas(&f);
        assert_eq!(h[0], Point::new(190.0, 20.0));
    }

    #[test]
    fn hit_handles_inside_outside() {
        let f = Frame::initial(200.0, 100.0);
        let h = layer().handles_canvas(&f);
        let s = Scale(1.0);
        assert_eq!(hit(&h, Point::new(12.0, 22.0), s), MoveHit::Handle(0));
        assert_eq!(hit(&h, Point::new(60.0, 21.0), s), MoveHit::Handle(1));
        assert_eq!(hit(&h, Point::new(60.0, 40.0), s), MoveHit::Inside);
        assert_eq!(hit(&h, Point::new(150.0, 40.0), s), MoveHit::Outside);
    }

    #[test]
    fn corner_drag_keeps_aspect_and_the_opposite_corner() {
        let b = layer();
        // Drag the bottom-right corner from (110, 70) to (210, 120): twice the size.
        let t = scaled(&b, 4, Point::new(210.0, 120.0), false);
        assert!(close(t.scale_x, 2.0) && close(t.scale_y, 2.0));
        let nb = LayerBox { transform: t, ..b };
        let tl = nb.to_base().apply(Point::new(0.0, 0.0));
        assert!(close(tl.x, 10.0) && close(tl.y, 20.0), "{tl:?}");
        // Off the diagonal: still uniform without Shift, free with it.
        let t = scaled(&b, 4, Point::new(210.0, 70.0), false);
        assert!(close(t.scale_x, t.scale_y));
        let t = scaled(&b, 4, Point::new(210.0, 70.0), true);
        assert!(close(t.scale_x, 2.0) && close(t.scale_y, 1.0));
        // Crossing the anchor does not mirror.
        let t = scaled(&b, 4, Point::new(-500.0, -500.0), true);
        assert!(t.scale_x > 0.0 && t.scale_y > 0.0);
    }

    #[test]
    fn edge_drag_scales_one_axis() {
        let b = layer();
        // Right edge midpoint (110, 45) → (160, 0): only x changes, left edge stays.
        let t = scaled(&b, 3, Point::new(160.0, 0.0), false);
        assert!(close(t.scale_x, 1.5) && close(t.scale_y, 1.0));
        let nb = LayerBox { transform: t, ..b };
        assert!(close(nb.to_base().apply(Point::new(0.0, 25.0)).x, 10.0));
    }

    #[test]
    fn rotation_and_snap() {
        let b = layer();
        // Centre (60, 45). From the right of it to below it: a quarter turn clockwise.
        let t = rotated(&b, Point::new(160.0, 45.0), Point::new(60.0, 145.0), false);
        assert!(close(t.rotation, 90.0));
        let t = rotated(&b, Point::new(160.0, 45.0), Point::new(160.0, 57.0), true);
        assert!(close(t.rotation, 0.0) || close(t.rotation, 15.0));
        let t = rotated(&b, Point::new(160.0, 45.0), Point::new(160.0, 75.0), true);
        assert!(close(t.rotation, 15.0));
        assert_eq!(t.tx, 10.0);
        assert_eq!(moved(&b.transform, Point::new(1.0, -2.0)).ty, 18.0);
    }
}
