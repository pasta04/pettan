//! Crop tool geometry and drawing (spec 05 §8.2). Pure: everything works on canvas
//! coordinates (`pettan_core::geom`), so it is unit-tested on Linux (spec 05 §1.1).
//!
//! The frame is a [`RotRect`]. Its local axes are `u` (along `width`, i.e. `(cos a, sin a)`)
//! and `v` (along `height`, `(-sin a, cos a)`), with the origin at the centre.

use crate::ui::{Color, Painter, Scale};
use crate::view::CanvasView;
use pettan_core::geom::{normalize_angle, sin_cos_deg, Point, Rect, RotRect, Size};

/// Side of a handle square, in DIPs.
pub const HANDLE_SIZE: f64 = 8.0;
/// Distance from a handle (or an edge) within which the pointer grabs it, in DIPs.
pub const HANDLE_GRAB: f64 = 8.0;
/// Smallest frame side while dragging, in canvas pixels (a crop is at least 1 × 1, spec 01 §5).
pub const MIN_SIDE: f64 = 1.0;
/// Outside the frame: 50% black (spec 05 §8.2).
pub const SHADE: Color = Color {
    r: 0,
    g: 0,
    b: 0,
    a: 128,
};
pub const FRAME_COLOR: Color = Color::hex(0xffffff);
pub const FRAME_SHADOW: Color = Color {
    r: 0,
    g: 0,
    b: 0,
    a: 160,
};
pub const GUIDE_COLOR: Color = Color {
    r: 255,
    g: 255,
    b: 255,
    a: 110,
};

/// A handle on a corner (`sx`, `sy` both ±1) or an edge (one of them 0). The signs say
/// which side of the centre it is on, along `u` and `v`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Handle {
    pub sx: i8,
    pub sy: i8,
}

impl Handle {
    pub fn is_corner(self) -> bool {
        self.sx != 0 && self.sy != 0
    }
}

/// Corners first, so they win over the edges that meet there.
pub const HANDLES: [Handle; 8] = [
    Handle { sx: -1, sy: -1 },
    Handle { sx: 1, sy: -1 },
    Handle { sx: 1, sy: 1 },
    Handle { sx: -1, sy: 1 },
    Handle { sx: 0, sy: -1 },
    Handle { sx: 1, sy: 0 },
    Handle { sx: 0, sy: 1 },
    Handle { sx: -1, sy: 0 },
];

/// What a press at a canvas point grabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CropHit {
    Handle(Handle),
    Inside,
    Outside,
}

/// The frame shown when the tool is chosen: the whole canvas (spec 05 §8.2).
pub fn initial_frame(canvas: Size) -> RotRect {
    RotRect::from_rect(&Rect::new(0.0, 0.0, canvas.width, canvas.height))
}

pub fn is_initial(r: &RotRect, canvas: Size) -> bool {
    let i = initial_frame(canvas);
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    close(r.cx, i.cx)
        && close(r.cy, i.cy)
        && close(r.width, i.width)
        && close(r.height, i.height)
        && close(normalize_angle(r.angle), 0.0)
}

/// `p` in the frame's local coordinates `(u, v)`.
pub fn to_local(r: &RotRect, p: Point) -> (f64, f64) {
    let (s, c) = sin_cos_deg(r.angle);
    let d = p - r.center();
    (c * d.x + s * d.y, -s * d.x + c * d.y)
}

pub fn from_local(r: &RotRect, u: f64, v: f64) -> Point {
    let (s, c) = sin_cos_deg(r.angle);
    Point::new(r.cx + c * u - s * v, r.cy + s * u + c * v)
}

pub fn handle_point(r: &RotRect, h: Handle) -> Point {
    from_local(r, h.sx as f64 * r.width / 2.0, h.sy as f64 * r.height / 2.0)
}

/// Hit-tests a canvas point against the frame. `tol` is the grab distance in canvas pixels
/// (the screen distance divided by the zoom). An edge is grabbed anywhere along its length.
pub fn hit_test(r: &RotRect, p: Point, tol: f64) -> CropHit {
    let (u, v) = to_local(r, p);
    let (hw, hh) = (r.width / 2.0, r.height / 2.0);
    for h in HANDLES {
        let hit = if h.is_corner() {
            p.dist(handle_point(r, h)) <= tol
        } else if h.sy != 0 {
            (v - h.sy as f64 * hh).abs() <= tol && u.abs() <= hw
        } else {
            (u - h.sx as f64 * hw).abs() <= tol && v.abs() <= hh
        };
        if hit {
            return CropHit::Handle(h);
        }
    }
    if u.abs() <= hw && v.abs() <= hh {
        CropHit::Inside
    } else {
        CropHit::Outside
    }
}

/// Drags handle `h` of `start` to canvas point `p` (spec 05 §8.2). The opposite edge or
/// corner stays put; with `from_center` the centre stays put instead. With `keep_aspect`
/// the ratio of `start` is kept. Sides never get below [`MIN_SIDE`]: dragging past the
/// opposite side stops there instead of flipping the frame.
pub fn resize(start: &RotRect, h: Handle, p: Point, keep_aspect: bool, from_center: bool) -> RotRect {
    let (u, v) = to_local(start, p);
    let span = |s: i8, q: f64, half: f64| -> (f64, f64) {
        match s {
            0 => (-half, half),
            _ if from_center => {
                let n = (s as f64 * q).max(MIN_SIDE / 2.0);
                (-n, n)
            }
            1 => (-half, q.max(-half + MIN_SIDE)),
            _ => (q.min(half - MIN_SIDE), half),
        }
    };
    let mut x = span(h.sx, u, start.width / 2.0);
    let mut y = span(h.sy, v, start.height / 2.0);
    if keep_aspect && start.width > 0.0 && start.height > 0.0 {
        let aspect = start.width / start.height;
        let (mut w, mut ht) = (x.1 - x.0, y.1 - y.0);
        if h.is_corner() {
            if w / aspect >= ht {
                ht = w / aspect;
            } else {
                w = ht * aspect;
            }
        } else if h.sx != 0 {
            ht = w / aspect;
        } else {
            w = ht * aspect;
        }
        let k = (MIN_SIDE / w).max(MIN_SIDE / ht).max(1.0);
        let place = |s: i8, (lo, hi): (f64, f64), size: f64| -> (f64, f64) {
            match s {
                _ if from_center || s == 0 => {
                    let c = (lo + hi) / 2.0;
                    (c - size / 2.0, c + size / 2.0)
                }
                1 => (lo, lo + size),
                _ => (hi - size, hi),
            }
        };
        x = place(h.sx, x, w * k);
        y = place(h.sy, y, ht * k);
    }
    let c = from_local(start, (x.0 + x.1) / 2.0, (y.0 + y.1) / 2.0);
    RotRect {
        cx: c.x,
        cy: c.y,
        width: x.1 - x.0,
        height: y.1 - y.0,
        angle: start.angle,
    }
}

/// Dragging inside the frame moves it.
pub fn move_by(start: &RotRect, from: Point, to: Point) -> RotRect {
    RotRect {
        cx: start.cx + to.x - from.x,
        cy: start.cy + to.y - from.y,
        ..*start
    }
}

/// Dragging outside the frame turns it around its centre by the angle the pointer swept.
/// With `snap`, the resulting angle is a whole degree (spec 05 §8.2 `Shift`).
pub fn rotate_by(start: &RotRect, from: Point, to: Point, snap: bool) -> RotRect {
    let c = start.center();
    let a0 = (from.y - c.y).atan2(from.x - c.x);
    let a1 = (to.y - c.y).atan2(to.x - c.x);
    let mut angle = start.angle + (a1 - a0).to_degrees();
    if snap {
        angle = angle.round();
    }
    RotRect {
        angle: normalize_angle(angle),
        ..*start
    }
}

/// A new axis-aligned frame spanned by a drag from `a` to `b` (spec 05 §8.2: dragging
/// outside the initial frame). `None` while it is thinner than [`MIN_SIDE`].
pub fn new_frame(a: Point, b: Point) -> Option<RotRect> {
    let r = Rect::bounding(&[a, b]);
    (r.width >= MIN_SIDE && r.height >= MIN_SIDE).then(|| RotRect::from_rect(&r))
}

/// The size `crop` will give the canvas (spec 01 §5: `round(width) × round(height)`).
pub fn crop_size(r: &RotRect) -> (u32, u32) {
    let side = |x: f64| x.round().max(1.0) as u32;
    (side(r.width), side(r.height))
}

/// The status bar text while the crop tool is active (spec 05 §7.7: width × height, angle).
pub fn status_text(r: &RotRect) -> String {
    let (w, h) = crop_size(r);
    let a = (normalize_angle(r.angle) * 100.0).round() / 100.0;
    let a = if a == 0.0 { 0.0 } else { a };
    format!("{w} × {h}、{a:.2}°")
}

/// The window outside a polygon, as one figure: around `outer` clockwise, over to the
/// polygon and around it the other way. Filled, it leaves the polygon as a hole without
/// seams between pieces.
pub fn shade_outline(outer: Rect, inner: &[Point; 4]) -> Vec<Point> {
    let o = [
        Point::new(outer.x, outer.y),
        Point::new(outer.right(), outer.y),
        Point::new(outer.right(), outer.bottom()),
        Point::new(outer.x, outer.bottom()),
    ];
    // The polygon's winding is the opposite of the outer one when the area signs differ.
    let area = |p: &[Point]| {
        let n = p.len();
        (0..n)
            .map(|i| p[i].x * p[(i + 1) % n].y - p[(i + 1) % n].x * p[i].y)
            .sum::<f64>()
    };
    let mut inner: Vec<Point> = inner.to_vec();
    if area(&inner).signum() == area(&o).signum() {
        inner.reverse();
    }
    let mut pts = o.to_vec();
    pts.push(o[0]);
    pts.extend(inner.iter().copied());
    pts.push(inner[0]);
    pts
}

/// Points `t` of the way along the segment `a`–`b`.
fn lerp(a: Point, b: Point, t: f64) -> Point {
    a + (b - a) * t
}

/// Draws the frame of the crop tool over the canvas: shade outside, frame, guides (thirds,
/// or a 9 × 9 grid while rotating) and the 8 handles (spec 05 §8.2).
pub fn paint_crop(p: &mut dyn Painter, cv: &CanvasView, r: &RotRect, rotating: bool, scale: Scale) {
    let corners = r.corners().map(|c| cv.to_screen(c));
    p.polygon(&shade_outline(cv.viewport, &corners), Some(SHADE), None);

    let thin = scale.line(1.0);
    let n = if rotating { 9 } else { 3 };
    for i in 1..n {
        let t = i as f64 / n as f64;
        // corners: top-left, top-right, bottom-right, bottom-left.
        p.line(
            lerp(corners[0], corners[1], t),
            lerp(corners[3], corners[2], t),
            GUIDE_COLOR,
            thin,
        );
        p.line(
            lerp(corners[0], corners[3], t),
            lerp(corners[1], corners[2], t),
            GUIDE_COLOR,
            thin,
        );
    }
    p.polygon(&corners, None, Some((FRAME_SHADOW, thin * 3.0)));
    p.polygon(&corners, None, Some((FRAME_COLOR, thin)));

    let size = scale.px(HANDLE_SIZE);
    for h in HANDLES {
        let c = cv.to_screen(handle_point(r, h));
        let sq = Rect::new((c.x - size / 2.0).round(), (c.y - size / 2.0).round(), size, size);
        p.fill_rect(sq, FRAME_COLOR);
        p.stroke_rect(sq, FRAME_SHADOW, thin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rr(cx: f64, cy: f64, w: f64, h: f64, a: f64) -> RotRect {
        RotRect {
            cx,
            cy,
            width: w,
            height: h,
            angle: a,
        }
    }

    fn close(a: &RotRect, b: &RotRect) -> bool {
        let e = 1e-9;
        (a.cx - b.cx).abs() < e
            && (a.cy - b.cy).abs() < e
            && (a.width - b.width).abs() < e
            && (a.height - b.height).abs() < e
            && (a.angle - b.angle).abs() < e
    }

    #[test]
    fn local_coordinates_round_trip() {
        let r = rr(50.0, 40.0, 100.0, 60.0, 30.0);
        let p = Point::new(71.0, 12.0);
        let (u, v) = to_local(&r, p);
        let q = from_local(&r, u, v);
        assert!(p.dist(q) < 1e-9);
        // The top-right corner is at (+w/2, -h/2).
        let tr = handle_point(&r, Handle { sx: 1, sy: -1 });
        assert!(tr.dist(r.corners()[1]) < 1e-9);
    }

    #[test]
    fn hit_testing_prefers_corners_then_edges_then_inside() {
        let r = rr(50.0, 50.0, 100.0, 100.0, 0.0);
        let tol = 4.0;
        assert_eq!(
            hit_test(&r, Point::new(1.0, 2.0), tol),
            CropHit::Handle(Handle { sx: -1, sy: -1 })
        );
        assert_eq!(
            hit_test(&r, Point::new(103.0, 102.0), tol),
            CropHit::Handle(Handle { sx: 1, sy: 1 })
        );
        // Anywhere along an edge, inside or just outside it.
        assert_eq!(
            hit_test(&r, Point::new(30.0, -3.0), tol),
            CropHit::Handle(Handle { sx: 0, sy: -1 })
        );
        assert_eq!(
            hit_test(&r, Point::new(97.0, 70.0), tol),
            CropHit::Handle(Handle { sx: 1, sy: 0 })
        );
        assert_eq!(hit_test(&r, Point::new(50.0, 50.0), tol), CropHit::Inside);
        assert_eq!(hit_test(&r, Point::new(150.0, 50.0), tol), CropHit::Outside);
        // Off the end of an edge is not the edge.
        assert_eq!(hit_test(&r, Point::new(-10.0, -3.0), tol), CropHit::Outside);
    }

    #[test]
    fn hit_testing_follows_the_rotation() {
        let r = rr(0.0, 0.0, 100.0, 20.0, 90.0);
        // Turned a quarter: the right edge (+u) now points down.
        assert_eq!(
            hit_test(&r, Point::new(0.0, 50.0), 2.0),
            CropHit::Handle(Handle { sx: 1, sy: 0 })
        );
        assert_eq!(hit_test(&r, Point::new(40.0, 0.0), 2.0), CropHit::Outside);
        assert_eq!(hit_test(&r, Point::new(0.0, 40.0), 2.0), CropHit::Inside);
    }

    #[test]
    fn corner_drag_keeps_the_opposite_corner() {
        let r = rr(50.0, 50.0, 100.0, 100.0, 0.0);
        let out = resize(&r, Handle { sx: 1, sy: 1 }, Point::new(80.0, 60.0), false, false);
        assert!(close(&out, &rr(40.0, 30.0, 80.0, 60.0, 0.0)), "{out:?}");
        // Rotated: the fixed corner stays where it was on the canvas.
        let r = rr(50.0, 50.0, 100.0, 60.0, 30.0);
        let fixed = handle_point(&r, Handle { sx: -1, sy: -1 });
        let target = from_local(&r, 20.0, 10.0);
        let out = resize(&r, Handle { sx: 1, sy: 1 }, target, false, false);
        assert!(handle_point(&out, Handle { sx: -1, sy: -1 }).dist(fixed) < 1e-9);
        assert!(handle_point(&out, Handle { sx: 1, sy: 1 }).dist(target) < 1e-9);
        assert!((out.width - 70.0).abs() < 1e-9 && (out.height - 40.0).abs() < 1e-9);
        assert_eq!(out.angle, 30.0);
    }

    #[test]
    fn edge_drag_changes_one_side() {
        let r = rr(50.0, 50.0, 100.0, 100.0, 0.0);
        let out = resize(
            &r,
            Handle { sx: -1, sy: 0 },
            Point::new(30.0, 999.0),
            false,
            false,
        );
        assert!(close(&out, &rr(65.0, 50.0, 70.0, 100.0, 0.0)), "{out:?}");
        // Past the opposite edge it stops at the minimum instead of flipping.
        let out = resize(
            &r,
            Handle { sx: 0, sy: -1 },
            Point::new(50.0, 500.0),
            false,
            false,
        );
        assert!((out.height - MIN_SIDE).abs() < 1e-9);
        assert!((out.cy - (100.0 - MIN_SIDE / 2.0)).abs() < 1e-9);
    }

    #[test]
    fn shift_keeps_the_aspect_and_alt_keeps_the_centre() {
        let r = rr(100.0, 50.0, 200.0, 100.0, 0.0);
        // Corner: the larger change wins.
        let out = resize(&r, Handle { sx: 1, sy: 1 }, Point::new(300.0, 60.0), true, false);
        assert!(close(&out, &rr(150.0, 75.0, 300.0, 150.0, 0.0)), "{out:?}");
        // Edge: the other side follows around the same centre line.
        let out = resize(&r, Handle { sx: 0, sy: 1 }, Point::new(0.0, 200.0), true, false);
        assert!(close(&out, &rr(100.0, 100.0, 400.0, 200.0, 0.0)), "{out:?}");
        // Centre fixed: both sides move.
        let out = resize(&r, Handle { sx: 1, sy: 0 }, Point::new(250.0, 0.0), false, true);
        assert!(close(&out, &rr(100.0, 50.0, 300.0, 100.0, 0.0)), "{out:?}");
        let out = resize(&r, Handle { sx: -1, sy: -1 }, Point::new(50.0, 25.0), true, true);
        assert!(close(&out, &rr(100.0, 50.0, 100.0, 50.0, 0.0)), "{out:?}");
    }

    #[test]
    fn move_rotate_and_new_frame() {
        let r = rr(50.0, 50.0, 100.0, 60.0, 10.0);
        let m = move_by(&r, Point::new(0.0, 0.0), Point::new(5.0, -3.0));
        assert!(close(&m, &rr(55.0, 47.0, 100.0, 60.0, 10.0)));
        // A quarter turn of the pointer around the centre adds 90°.
        let t = rotate_by(&r, Point::new(150.0, 50.0), Point::new(50.0, 150.0), false);
        assert!((t.angle - 100.0).abs() < 1e-9 && t.center() == r.center());
        let t = rotate_by(&r, Point::new(150.0, 50.0), Point::new(150.0, 52.0), true);
        assert_eq!(t.angle, 11.0);
        let t = rotate_by(
            &rr(0.0, 0.0, 1.0, 1.0, 170.0),
            Point::new(1.0, 0.0),
            Point::new(0.0, 1.0),
            false,
        );
        assert!((t.angle - -100.0).abs() < 1e-9, "normalised: {}", t.angle);
        let n = new_frame(Point::new(30.0, 40.0), Point::new(10.0, 100.0)).unwrap();
        assert!(close(&n, &rr(20.0, 70.0, 20.0, 60.0, 0.0)));
        assert_eq!(new_frame(Point::new(1.0, 1.0), Point::new(1.5, 9.0)), None);
    }

    #[test]
    fn initial_frame_size_and_status() {
        let canvas = Size::new(640.0, 480.0);
        let i = initial_frame(canvas);
        assert!(is_initial(&i, canvas));
        assert!(!is_initial(&RotRect { angle: 1.0, ..i }, canvas));
        assert_eq!(crop_size(&rr(0.0, 0.0, 99.5, 0.2, 0.0)), (100, 1));
        assert_eq!(
            status_text(&rr(0.0, 0.0, 1200.4, 800.0, -1.304)),
            "1200 × 800、-1.30°"
        );
        assert_eq!(status_text(&rr(0.0, 0.0, 10.0, 10.0, -0.001)), "10 × 10、0.00°");
    }

    #[test]
    fn shade_leaves_a_hole_wound_the_other_way() {
        let outer = Rect::new(0.0, 0.0, 100.0, 100.0);
        let inner = [
            Point::new(10.0, 10.0),
            Point::new(90.0, 10.0),
            Point::new(90.0, 90.0),
            Point::new(10.0, 90.0),
        ];
        let pts = shade_outline(outer, &inner);
        assert_eq!(pts.len(), 10);
        assert_eq!(pts[4], pts[0]);
        assert_eq!(pts[5], pts[9]);
        // The hole runs counter to the outer square (screen clockwise = positive area).
        let hole = &pts[5..9];
        let area: f64 = (0..4)
            .map(|i| hole[i].x * hole[(i + 1) % 4].y - hole[(i + 1) % 4].x * hole[i].y)
            .sum();
        assert!(area < 0.0);
    }
}
