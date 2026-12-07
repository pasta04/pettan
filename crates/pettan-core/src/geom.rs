//! Geometry: points, rectangles, rotated rectangles and affine maps (spec 01 §2).
//!
//! Coordinates: origin top-left, x right, y down, unit pixel. Angles are degrees and
//! positive means clockwise on screen, so `R(a)` maps (1, 0) to (cos a, sin a).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Point { x, y }
    }
    pub fn dist(self, o: Point) -> f64 {
        (self.x - o.x).hypot(self.y - o.y)
    }
}

impl std::ops::Add for Point {
    type Output = Point;
    fn add(self, o: Point) -> Point {
        Point::new(self.x + o.x, self.y + o.y)
    }
}

impl std::ops::Sub for Point {
    type Output = Point;
    fn sub(self, o: Point) -> Point {
        Point::new(self.x - o.x, self.y - o.y)
    }
}

impl std::ops::Mul<f64> for Point {
    type Output = Point;
    fn mul(self, k: f64) -> Point {
        Point::new(self.x * k, self.y * k)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

impl Size {
    pub const fn new(width: f64, height: f64) -> Self {
        Size { width, height }
    }
}

/// Axis-aligned rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Rect { x, y, width, height }
    }
    pub fn right(&self) -> f64 {
        self.x + self.width
    }
    pub fn bottom(&self) -> f64 {
        self.y + self.height
    }
    pub fn center(&self) -> Point {
        Point::new(self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
    pub fn is_empty(&self) -> bool {
        !(self.width > 0.0 && self.height > 0.0)
    }
    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x < self.right() && p.y >= self.y && p.y < self.bottom()
    }
    /// Intersection; `None` when the rectangles do not overlap.
    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.right().min(o.right());
        let y1 = self.bottom().min(o.bottom());
        (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
    }
    /// Smallest rectangle containing all points.
    pub fn bounding(points: &[Point]) -> Rect {
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for p in points {
            x0 = x0.min(p.x);
            y0 = y0.min(p.y);
            x1 = x1.max(p.x);
            y1 = y1.max(p.y);
        }
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }
}

/// Rectangle of size `width × height` centred on `(cx, cy)`, rotated clockwise by `angle` degrees.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RotRect {
    pub cx: f64,
    pub cy: f64,
    pub width: f64,
    pub height: f64,
    pub angle: f64,
}

impl RotRect {
    pub fn from_rect(r: &Rect) -> Self {
        let c = r.center();
        RotRect {
            cx: c.x,
            cy: c.y,
            width: r.width,
            height: r.height,
            angle: 0.0,
        }
    }

    pub fn center(&self) -> Point {
        Point::new(self.cx, self.cy)
    }

    /// Brings `angle` into (-45, 45] by quarter turns, swapping width and height as needed.
    pub fn normalized(&self) -> RotRect {
        let mut r = *self;
        let mut a = normalize_angle(r.angle);
        while a > 45.0 {
            a -= 90.0;
            std::mem::swap(&mut r.width, &mut r.height);
        }
        while a <= -45.0 {
            a += 90.0;
            std::mem::swap(&mut r.width, &mut r.height);
        }
        r.angle = a;
        r
    }

    /// Corners in order top-left, top-right, bottom-right, bottom-left (before rotation).
    pub fn corners(&self) -> [Point; 4] {
        let (s, c) = sin_cos_deg(self.angle);
        let hw = self.width / 2.0;
        let hh = self.height / 2.0;
        [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)]
            .map(|(x, y)| Point::new(self.cx + c * x - s * y, self.cy + s * x + c * y))
    }

    /// Whether `p` lies inside (inclusive of the boundary within `eps`).
    pub fn contains(&self, p: Point, eps: f64) -> bool {
        let (s, c) = sin_cos_deg(self.angle);
        let d = p - self.center();
        let u = c * d.x + s * d.y;
        let v = -s * d.x + c * d.y;
        u.abs() <= self.width / 2.0 + eps && v.abs() <= self.height / 2.0 + eps
    }
}

/// Normalises an angle to (-180, 180].
pub fn normalize_angle(a: f64) -> f64 {
    let mut r = a.rem_euclid(360.0);
    if r > 180.0 {
        r -= 360.0;
    }
    r
}

/// `(sin a, cos a)` for an angle in degrees, exact (0, ±1) at multiples of 90° (spec 01 §5).
pub fn sin_cos_deg(a: f64) -> (f64, f64) {
    let r = a.rem_euclid(360.0);
    let k = (r / 90.0).round();
    if (r - 90.0 * k).abs() < 1e-9 {
        match (k as i64).rem_euclid(4) {
            0 => (0.0, 1.0),
            1 => (1.0, 0.0),
            2 => (0.0, -1.0),
            _ => (-1.0, 0.0),
        }
    } else {
        a.to_radians().sin_cos()
    }
}

/// Affine map `x' = xx·x + xy·y + tx`, `y' = yx·x + yy·y + ty`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine {
    pub xx: f64,
    pub xy: f64,
    pub yx: f64,
    pub yy: f64,
    pub tx: f64,
    pub ty: f64,
}

impl Affine {
    pub const IDENTITY: Affine = Affine {
        xx: 1.0,
        xy: 0.0,
        yx: 0.0,
        yy: 1.0,
        tx: 0.0,
        ty: 0.0,
    };

    pub fn translate(dx: f64, dy: f64) -> Affine {
        Affine {
            tx: dx,
            ty: dy,
            ..Self::IDENTITY
        }
    }
    pub fn scale(sx: f64, sy: f64) -> Affine {
        Affine {
            xx: sx,
            yy: sy,
            ..Self::IDENTITY
        }
    }
    /// Clockwise rotation by `a` degrees about the origin.
    pub fn rotate(a: f64) -> Affine {
        let (s, c) = sin_cos_deg(a);
        Affine {
            xx: c,
            xy: -s,
            yx: s,
            yy: c,
            tx: 0.0,
            ty: 0.0,
        }
    }

    /// `self` followed by `next` (i.e. `next ∘ self`).
    pub fn then(&self, next: &Affine) -> Affine {
        Affine {
            xx: next.xx * self.xx + next.xy * self.yx,
            xy: next.xx * self.xy + next.xy * self.yy,
            yx: next.yx * self.xx + next.yy * self.yx,
            yy: next.yx * self.xy + next.yy * self.yy,
            tx: next.xx * self.tx + next.xy * self.ty + next.tx,
            ty: next.yx * self.tx + next.yy * self.ty + next.ty,
        }
    }

    pub fn apply(&self, p: Point) -> Point {
        Point::new(
            self.xx * p.x + self.xy * p.y + self.tx,
            self.yx * p.x + self.yy * p.y + self.ty,
        )
    }

    /// Applies only the linear part (for direction vectors).
    pub fn apply_vec(&self, p: Point) -> Point {
        Point::new(self.xx * p.x + self.xy * p.y, self.yx * p.x + self.yy * p.y)
    }

    pub fn det(&self) -> f64 {
        self.xx * self.yy - self.xy * self.yx
    }

    pub fn invert(&self) -> Option<Affine> {
        let d = self.det();
        if d.abs() < 1e-300 || !d.is_finite() {
            return None;
        }
        let xx = self.yy / d;
        let xy = -self.xy / d;
        let yx = -self.yx / d;
        let yy = self.xx / d;
        Some(Affine {
            xx,
            xy,
            yx,
            yy,
            tx: -(xx * self.tx + xy * self.ty),
            ty: -(yx * self.tx + yy * self.ty),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_quarter_turns() {
        assert_eq!(sin_cos_deg(90.0), (1.0, 0.0));
        assert_eq!(sin_cos_deg(-90.0), (-1.0, 0.0));
        assert_eq!(sin_cos_deg(180.0), (0.0, -1.0));
        assert_eq!(sin_cos_deg(720.0), (0.0, 1.0));
        let (s, _) = sin_cos_deg(30.0);
        assert!((s - 0.5).abs() < 1e-12);
    }

    #[test]
    fn clockwise_rotation() {
        let p = Affine::rotate(90.0).apply(Point::new(1.0, 0.0));
        assert_eq!(p, Point::new(0.0, 1.0)); // right → down is clockwise with y down
    }

    #[test]
    fn affine_inverse_roundtrip() {
        let m = Affine::translate(-3.0, 4.0)
            .then(&Affine::scale(2.0, -0.5))
            .then(&Affine::rotate(17.0))
            .then(&Affine::translate(100.0, 7.0));
        let inv = m.invert().unwrap();
        for p in [Point::new(0.0, 0.0), Point::new(12.5, -9.0), Point::new(1e4, 3e3)] {
            let q = inv.apply(m.apply(p));
            assert!(q.dist(p) < 1e-9, "{p:?} -> {q:?}");
        }
    }

    #[test]
    fn rotrect_normalize() {
        let r = RotRect {
            cx: 0.0,
            cy: 0.0,
            width: 10.0,
            height: 4.0,
            angle: 80.0,
        }
        .normalized();
        assert!((r.angle - -10.0).abs() < 1e-12);
        assert_eq!((r.width, r.height), (4.0, 10.0));
        let r = RotRect {
            cx: 0.0,
            cy: 0.0,
            width: 10.0,
            height: 4.0,
            angle: -45.0,
        }
        .normalized();
        assert!((r.angle - 45.0).abs() < 1e-12);
        let r = RotRect {
            cx: 0.0,
            cy: 0.0,
            width: 10.0,
            height: 4.0,
            angle: 45.0,
        }
        .normalized();
        assert!((r.angle - 45.0).abs() < 1e-12);
    }

    #[test]
    fn rotrect_corners_and_contains() {
        let r = RotRect {
            cx: 5.0,
            cy: 5.0,
            width: 4.0,
            height: 2.0,
            angle: 90.0,
        };
        let c = r.corners();
        assert!(c[0].dist(Point::new(6.0, 3.0)) < 1e-12);
        assert!(r.contains(Point::new(5.0, 6.9), 0.0));
        assert!(!r.contains(Point::new(6.5, 5.0), 0.0));
    }

    #[test]
    fn angle_normalisation() {
        assert_eq!(normalize_angle(180.0), 180.0);
        assert_eq!(normalize_angle(-180.0), 180.0);
        assert_eq!(normalize_angle(190.0), -170.0);
    }
}
