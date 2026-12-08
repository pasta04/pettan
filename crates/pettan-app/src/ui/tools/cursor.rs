//! Which mouse cursor shows what the pointer can do (spec 05 §7.10). Pure: the app gathers
//! the state into a [`CursorContext`], and the window maps the [`CursorKind`] to a Win32
//! cursor (`win/cursor.rs`).

use super::crop::{self, CropHit, Handle};
use super::move_tool::MoveHit;
use pettan_core::geom::{sin_cos_deg, Point, RotRect};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CursorKind {
    Arrow,
    /// Four arrows: moving a layer or the crop frame.
    Move,
    /// Two-headed arrows for resizing, by on-screen direction: ↕ ↔ ↘↖ ↗↙.
    SizeNs,
    SizeWe,
    SizeNwse,
    SizeNesw,
    /// A circular arrow (drawn by the app, no stock cursor).
    Rotate,
    /// An open hand: a drag here pans.
    Hand,
    /// A closed hand while panning (drawn by the app).
    Grabbing,
    /// Crosshair: drawing a line or a new frame.
    Cross,
}

/// What a press or the current drag acts on, for the cursor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Grip {
    Translate,
    Rotate,
    /// Resizing along this window-space direction (from the centre outwards).
    Resize(Point),
    /// Drawing: the straighten line or a new crop frame.
    Draw,
}

impl Grip {
    pub fn cursor(self) -> CursorKind {
        match self {
            Grip::Translate => CursorKind::Move,
            Grip::Rotate => CursorKind::Rotate,
            Grip::Resize(d) => resize_cursor(d),
            Grip::Draw => CursorKind::Cross,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CursorContext {
    /// A pan drag is in progress (hand tool, `Space` or the middle button).
    pub panning: bool,
    /// The grip of a tool drag in progress.
    pub drag: Option<Grip>,
    /// Over the canvas with the hand tool or `Space` held: a left drag would pan.
    pub pan_ready: bool,
    /// What a press at the pointer would grab with the current tool.
    pub hover: Option<Grip>,
}

/// A drag in progress keeps its cursor wherever the pointer goes; otherwise panning wins
/// over the tool under the pointer (spec 05 §7.10).
pub fn cursor_for(c: &CursorContext) -> CursorKind {
    if c.panning {
        CursorKind::Grabbing
    } else if let Some(g) = c.drag {
        g.cursor()
    } else if c.pan_ready {
        CursorKind::Hand
    } else {
        c.hover.map_or(CursorKind::Arrow, Grip::cursor)
    }
}

/// The resize cursor closest to window-space direction `d` (y down). Opposite directions
/// share a cursor; a zero vector gives the move cursor.
pub fn resize_cursor(d: Point) -> CursorKind {
    if d.x.hypot(d.y) < 1e-9 {
        return CursorKind::Move;
    }
    let a = d.y.atan2(d.x).to_degrees().rem_euclid(180.0);
    match a {
        a if !(22.5..157.5).contains(&a) => CursorKind::SizeWe,
        a if a < 67.5 => CursorKind::SizeNwse,
        a if a < 112.5 => CursorKind::SizeNs,
        _ => CursorKind::SizeNesw,
    }
}

fn unit(p: Point) -> Point {
    let l = p.x.hypot(p.y);
    if l < 1e-9 {
        Point::new(0.0, 0.0)
    } else {
        Point::new(p.x / l, p.y / l)
    }
}

/// Outward direction of move-tool handle `i` (window pixels, as `move_tool::hit` takes
/// them). Edge handles point along the edge normal; corners along the bisector of their two
/// edges, so the cursor follows the layer's rotation and flips but not its aspect ratio.
pub fn move_handle_direction(handles: &[Point; 8], i: usize) -> Point {
    let c = [0, 2, 4, 6].iter().fold(Point::new(0.0, 0.0), |acc, &k| {
        Point::new(acc.x + handles[k].x / 4.0, acc.y + handles[k].y / 4.0)
    });
    let out = |k: usize| unit(handles[k % 8] - c);
    if i % 2 == 1 {
        out(i)
    } else {
        let (a, b) = (out(i + 7), out(i + 1));
        Point::new(a.x + b.x, a.y + b.y)
    }
}

/// The grip of a move-tool press (spec 05 §8.1).
pub fn move_grip(handles: &[Point; 8], hit: MoveHit) -> Grip {
    match hit {
        MoveHit::Handle(i) => Grip::Resize(move_handle_direction(handles, i)),
        MoveHit::Inside => Grip::Translate,
        MoveHit::Outside => Grip::Rotate,
    }
}

/// Outward direction of crop handle `h` of `r`. The canvas is never rotated on screen, so
/// canvas directions are window directions.
pub fn crop_handle_direction(r: &RotRect, h: Handle) -> Point {
    let (s, c) = sin_cos_deg(r.angle);
    let (u, v) = (h.sx as f64, h.sy as f64);
    Point::new(c * u - s * v, s * u + c * v)
}

/// The grip of a crop-tool press (spec 05 §8.2). Outside the untouched initial frame a
/// drag spans a new frame.
pub fn crop_grip(r: &RotRect, hit: CropHit, initial: bool) -> Grip {
    match hit {
        CropHit::Handle(h) => Grip::Resize(crop_handle_direction(r, h)),
        CropHit::Inside => Grip::Translate,
        CropHit::Outside if initial => Grip::Draw,
        CropHit::Outside => Grip::Rotate,
    }
}

/// [`crop_grip`] for a canvas point, with the grab distance `tol` in canvas pixels.
pub fn crop_grip_at(r: &RotRect, p: Point, tol: f64, initial: bool) -> Grip {
    crop_grip(r, crop::hit_test(r, p, tol), initial)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tools::move_tool;
    use crate::ui::Scale;
    use CursorKind::*;

    #[test]
    fn directions_map_to_the_nearest_resize_cursor() {
        let at = |deg: f64| {
            let (s, c) = sin_cos_deg(deg);
            resize_cursor(Point::new(c, s))
        };
        assert_eq!(at(0.0), SizeWe);
        assert_eq!(at(180.0), SizeWe);
        assert_eq!(at(20.0), SizeWe);
        // y points down: 45° is towards the lower right.
        assert_eq!(at(45.0), SizeNwse);
        assert_eq!(at(225.0), SizeNwse);
        assert_eq!(at(90.0), SizeNs);
        assert_eq!(at(-90.0), SizeNs);
        assert_eq!(at(135.0), SizeNesw);
        assert_eq!(at(-45.0), SizeNesw);
        assert_eq!(at(160.0), SizeWe);
        assert_eq!(resize_cursor(Point::new(0.0, 0.0)), Move);
    }

    /// Handles of an axis-aligned box, as `move_tool` orders them.
    fn handles(x: f64, y: f64, w: f64, h: f64) -> [Point; 8] {
        std::array::from_fn(|i| {
            let p = move_tool::handle_local(i, w, h);
            Point::new(x + p.x, y + p.y)
        })
    }

    #[test]
    fn move_tool_cursors_follow_the_handles() {
        // A wide layer: the corner cursors are still diagonal.
        let hs = handles(100.0, 100.0, 400.0, 100.0);
        let kinds: Vec<_> = (0..8)
            .map(|i| move_grip(&hs, MoveHit::Handle(i)).cursor())
            .collect();
        assert_eq!(
            kinds,
            [SizeNwse, SizeNs, SizeNesw, SizeWe, SizeNwse, SizeNs, SizeNesw, SizeWe]
        );
        assert_eq!(move_grip(&hs, MoveHit::Inside).cursor(), Move);
        assert_eq!(move_grip(&hs, MoveHit::Outside).cursor(), Rotate);
        // Turned by 90°: the top edge's handle now points right.
        let turned: [Point; 8] = hs.map(|p| Point::new(-p.y, p.x));
        assert_eq!(move_grip(&turned, MoveHit::Handle(1)).cursor(), SizeWe);
        // Turned by 45°: the edge handles get the diagonal cursors.
        let (s, c) = sin_cos_deg(45.0);
        let rot: [Point; 8] = hs.map(|p| Point::new(c * p.x - s * p.y, s * p.x + c * p.y));
        assert_eq!(move_grip(&rot, MoveHit::Handle(1)).cursor(), SizeNesw);
        assert_eq!(move_grip(&rot, MoveHit::Handle(3)).cursor(), SizeNwse);
        assert_eq!(move_grip(&rot, MoveHit::Handle(0)).cursor(), SizeNs);
        // The hit test and the cursor agree.
        let hit = move_tool::hit(&hs, Point::new(500.0, 150.0), Scale(1.0));
        assert_eq!(move_grip(&hs, hit).cursor(), SizeWe);
    }

    #[test]
    fn crop_tool_cursors() {
        let r = RotRect {
            cx: 50.0,
            cy: 50.0,
            width: 100.0,
            height: 60.0,
            angle: 0.0,
        };
        let at = |p: Point, initial: bool| crop_grip_at(&r, p, 4.0, initial).cursor();
        assert_eq!(at(Point::new(0.0, 20.0), false), SizeNwse);
        assert_eq!(at(Point::new(100.0, 20.0), false), SizeNesw);
        assert_eq!(at(Point::new(50.0, 80.0), false), SizeNs);
        assert_eq!(at(Point::new(1.0, 50.0), false), SizeWe);
        assert_eq!(at(Point::new(50.0, 50.0), false), Move);
        assert_eq!(at(Point::new(150.0, 50.0), false), Rotate);
        assert_eq!(at(Point::new(150.0, 50.0), true), Cross);
        let turned = RotRect { angle: 90.0, ..r };
        let top = Handle { sx: 0, sy: -1 };
        assert_eq!(crop_grip(&turned, CropHit::Handle(top), false).cursor(), SizeWe);
    }

    #[test]
    fn panning_and_drags_take_precedence() {
        let hover = Some(Grip::Translate);
        let c = |panning, drag, pan_ready| CursorContext {
            panning,
            drag,
            pan_ready,
            hover,
        };
        assert_eq!(cursor_for(&CursorContext::default()), Arrow);
        assert_eq!(cursor_for(&c(false, None, false)), Move);
        assert_eq!(cursor_for(&c(false, None, true)), Hand);
        assert_eq!(cursor_for(&c(true, None, true)), Grabbing);
        // Space pressed during a rotation does not change the rotation's cursor.
        assert_eq!(cursor_for(&c(false, Some(Grip::Rotate), true)), Rotate);
        assert_eq!(cursor_for(&c(false, Some(Grip::Draw), false)), Cross);
    }
}
