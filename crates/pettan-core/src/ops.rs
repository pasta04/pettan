//! Pure operations `&DocState → DocState` (spec 01 §5).

use crate::error::{Error, Result};
use crate::geom::{normalize_angle, sin_cos_deg, Point, Rect, RotRect, Size};
use crate::image::{check_dimensions, Image};
use crate::model::{Adjustments, BlendMode, DocState, Frame, Layer, LayerId, LayerKind, LayerTransform};
use crate::params;
use serde::Deserialize;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RotateMode {
    Keep,
    #[default]
    Expand,
    Crop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum Quarter {
    #[serde(rename = "cw")]
    Cw,
    #[serde(rename = "ccw")]
    Ccw,
    #[serde(rename = "180")]
    Half,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    Horizontal,
    Vertical,
}

fn check_canvas(w: f64, h: f64) -> Result<Size> {
    check_dimensions(w.max(0.0) as u64, h.max(0.0) as u64)?;
    Ok(Size::new(w, h))
}

fn finite(v: f64, name: &str) -> Result<f64> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(Error::invalid(format!("{name} に有限の数値を指定してください")))
    }
}

/// Half-extents `(u, v)` maximising `u·v` under constraints `a·u + b·v <= r` (`a, b >= 0`).
/// `None` when no rectangle of positive area satisfies them.
///
/// The feasible set is a convex polygon and `u·v` is quasi-concave, so the optimum is either
/// where one constraint line touches a level curve of `u·v` (`u = r/2a`, `v = r/2b`) or at a
/// vertex where two lines cross. Trying every such candidate is exact and cheap.
fn max_centered_rect(cons: &[(f64, f64, f64)]) -> Option<(f64, f64)> {
    if cons.iter().any(|&(_, _, r)| r <= 0.0) {
        return None;
    }
    let feasible = |u: f64, v: f64| {
        u > 0.0
            && v > 0.0
            && cons
                .iter()
                .all(|&(a, b, r)| a * u + b * v <= r * (1.0 + 1e-12) + 1e-12)
    };
    let mut best: Option<(f64, f64)> = None;
    let mut consider = |u: f64, v: f64| {
        if feasible(u, v) && best.is_none_or(|(bu, bv)| u * v > bu * bv) {
            best = Some((u, v));
        }
    };
    for &(a, b, r) in cons {
        if a > 0.0 && b > 0.0 {
            consider(r / (2.0 * a), r / (2.0 * b));
        }
    }
    for (i, &(a1, b1, r1)) in cons.iter().enumerate() {
        for &(a2, b2, r2) in &cons[i + 1..] {
            let det = a1 * b2 - a2 * b1;
            if det.abs() > 1e-15 {
                consider((r1 * b2 - r2 * b1) / det, (a1 * r2 - a2 * r1) / det);
            }
        }
    }
    best
}

/// The two constraints that keep a rectangle centred on `c` at base-space angle `angle`,
/// with half-extents `(u, v)`, inside `k` (spec 01 §5): with `φ = angle − k.angle` and `d` the
/// offset of `c` from `k`'s centre along `k`'s axes,
/// `u·|cos φ| + v·|sin φ| <= k.width/2 − |d.x|` and `u·|sin φ| + v·|cos φ| <= k.height/2 − |d.y|`.
fn inside_constraints(k: &RotRect, c: Point, angle: f64) -> [(f64, f64, f64); 2] {
    let (s, co) = sin_cos_deg(angle - k.angle);
    let (n, co) = (s.abs(), co.abs());
    let (ks, kc) = sin_cos_deg(k.angle);
    let d = c - k.center();
    let dx = kc * d.x + ks * d.y;
    let dy = -ks * d.x + kc * d.y;
    [
        (co, n, k.width / 2.0 - dx.abs()),
        (n, co, k.height / 2.0 - dy.abs()),
    ]
}

/// Whole-pixel size of the half-extents `(u, v)`, each at least 1.
fn whole_size(u: f64, v: f64) -> (f64, f64) {
    // Guard against float error pushing the floor down by one (e.g. 299.99999999 for 300).
    (
        (2.0 * u + 1e-9).floor().max(1.0),
        (2.0 * v + 1e-9).floor().max(1.0),
    )
}

/// Largest axis-aligned rectangle inside a `w × h` rectangle rotated by θ, centred on it.
pub fn inscribed_size(w: f64, h: f64, theta: f64) -> (f64, f64) {
    let k = RotRect {
        cx: 0.0,
        cy: 0.0,
        width: w,
        height: h,
        angle: 0.0,
    };
    let cons = inside_constraints(&k, Point::new(0.0, 0.0), theta);
    max_centered_rect(&cons).map_or((1.0, 1.0), |(u, v)| whole_size(u, v))
}

/// The original extent (spec 01 §5): the placement of the bottom image layer in base space,
/// i.e. the area `reset_frame` fits the frame to (before rounding its size).
pub fn original_extent(state: &DocState) -> RotRect {
    let layer = state.bottom_image_layer();
    let LayerKind::Image {
        pixels, transform: t, ..
    } = &layer.kind
    else {
        // `bottom_image_layer` only returns image layers; the frame is a harmless fallback.
        return state.frame.as_rot_rect();
    };
    let (w, h) = (pixels.width as f64, pixels.height as f64);
    RotRect {
        cx: w / 2.0 + t.tx,
        cy: h / 2.0 + t.ty,
        width: w * t.scale_x.abs(),
        height: h * t.scale_y.abs(),
        angle: normalize_angle(t.rotation),
    }
}

/// Canvas size for `rotate(crop)` to base-space angle `angle` (spec 01 §5): the largest
/// rectangle centred on the current frame centre that lies inside the original extent and
/// inside `crop_bound` when there is one. It depends only on the centre, the new angle and
/// those two rectangles, never on the current size, so repeated straightening does not shrink
/// cumulatively and turning back restores the size.
pub fn straighten_size(state: &DocState, angle: f64) -> Result<(f64, f64)> {
    let c = state.frame.center;
    let mut cons = inside_constraints(&original_extent(state), c, angle).to_vec();
    if let Some(b) = &state.crop_bound {
        cons.extend(inside_constraints(b, c, angle));
    }
    let (u, v) = max_centered_rect(&cons).ok_or_else(|| {
        Error::invalid(
            "キャンバスの中心が元の画像の外にあるため、余白が出ないように回転できません。\
             フレームをリセットするか、mode に keep か expand を指定してください",
        )
    })?;
    Ok(whole_size(u, v))
}

/// Rotates the image clockwise by `theta` degrees on screen.
pub fn rotate(state: &DocState, theta: f64, mode: RotateMode) -> Result<DocState> {
    let theta = finite(theta, "angle")?;
    let f = state.frame;
    let (w, h) = (f.size.width, f.size.height);
    let angle = normalize_angle(f.angle - f.sigma() * theta);
    let size = match mode {
        RotateMode::Keep => f.size,
        RotateMode::Expand => {
            let (s, c) = sin_cos_deg(theta);
            let (n, c) = (s.abs(), c.abs());
            check_canvas((w * c + h * n).round().max(1.0), (w * n + h * c).round().max(1.0))?
        }
        RotateMode::Crop => {
            let (a, b) = straighten_size(state, angle)?;
            check_canvas(a, b)?
        }
    };
    let mut next = state.clone();
    next.frame = Frame { size, angle, ..f };
    Ok(next)
}

pub fn rotate_90(state: &DocState, q: Quarter) -> Result<DocState> {
    let theta = match q {
        Quarter::Cw => 90.0,
        Quarter::Ccw => -90.0,
        Quarter::Half => 180.0,
    };
    rotate(state, theta, RotateMode::Expand)
}

pub fn flip(state: &DocState, axis: Axis) -> DocState {
    let mut next = state.clone();
    next.frame.flip_h = !next.frame.flip_h;
    if axis == Axis::Vertical {
        next.frame.angle = normalize_angle(next.frame.angle + 180.0);
    }
    next
}

/// Crops to a rotated rectangle in canvas coordinates (straightening it at the same time).
pub fn crop(state: &DocState, r: &RotRect) -> Result<DocState> {
    for (v, n) in [
        (r.cx, "cx"),
        (r.cy, "cy"),
        (r.width, "width"),
        (r.height, "height"),
        (r.angle, "angle"),
    ] {
        finite(v, n)?;
    }
    let (w, h) = (r.width.round(), r.height.round());
    if w < 1.0 || h < 1.0 {
        return Err(Error::invalid("切り抜く範囲の幅と高さは 1 以上にしてください"));
    }
    let size = check_canvas(w, h)?;
    let f = state.frame;
    let center = f.canvas_to_base().apply(Point::new(r.cx, r.cy));
    let mut next = state.clone();
    next.frame = Frame {
        center,
        size,
        angle: normalize_angle(f.angle + f.sigma() * r.angle),
        flip_h: f.flip_h,
    };
    next.crop_bound = Some(next.frame.as_rot_rect());
    Ok(next)
}

pub fn crop_rect(state: &DocState, r: &Rect) -> Result<DocState> {
    crop(state, &RotRect::from_rect(r))
}

/// Fits the frame to the bottom image layer's placement (the original extent) and forgets
/// the crop bound.
pub fn reset_frame(state: &DocState) -> Result<DocState> {
    let e = original_extent(state);
    let size = check_canvas(e.width.round().max(1.0), e.height.round().max(1.0))?;
    let mut next = state.clone();
    next.frame = Frame {
        center: e.center(),
        size,
        angle: e.angle,
        flip_h: false,
    };
    next.crop_bound = None;
    Ok(next)
}

/// Removes the fine angle, keeping quarter turns and crops.
pub fn reset_angle(state: &DocState) -> Result<DocState> {
    rotate(state, -state.frame.fine_angle(), RotateMode::Keep)
}

// ---- Layers ----

fn layer_not_found(id: LayerId) -> Error {
    Error::not_found(format!("レイヤー {id} が見つかりません"))
}

/// Initial transform that shows a `w × h` image centred, upright and unmirrored on the current canvas.
pub fn initial_layer_transform(frame: &Frame, w: f64, h: f64) -> LayerTransform {
    LayerTransform {
        tx: frame.center.x - w / 2.0,
        ty: frame.center.y - h / 2.0,
        rotation: frame.angle,
        scale_x: frame.sigma(),
        scale_y: 1.0,
    }
}

fn insert_at(layers: &mut Vec<Layer>, index: Option<i64>, layer: Layer) {
    let i = index.map_or(layers.len(), |i| i.clamp(0, layers.len() as i64) as usize);
    layers.insert(i, layer);
}

pub fn add_image_layer(
    state: &DocState,
    id: LayerId,
    image: Arc<Image>,
    name: String,
    index: Option<i64>,
) -> DocState {
    let mut next = state.clone();
    let transform = initial_layer_transform(&state.frame, image.width as f64, image.height as f64);
    let layer = Layer {
        id,
        name,
        visible: true,
        opacity: 1.0,
        blend: BlendMode::Normal,
        kind: LayerKind::Image {
            pixels: image,
            transform,
            adjust: Adjustments::default(),
        },
    };
    insert_at(&mut next.layers, index, layer);
    next.selected_layer = id;
    next
}

pub fn add_adjustment_layer(state: &DocState, id: LayerId, name: String, index: Option<i64>) -> DocState {
    let mut next = state.clone();
    let layer = Layer {
        id,
        name,
        visible: true,
        opacity: 1.0,
        blend: BlendMode::Normal,
        kind: LayerKind::Adjustment {
            adjust: Adjustments::default(),
        },
    };
    insert_at(&mut next.layers, index, layer);
    next.selected_layer = id;
    next
}

/// Partial transform for `update_layer`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransformPatch {
    pub tx: Option<f64>,
    pub ty: Option<f64>,
    pub rotation: Option<f64>,
    pub scale_x: Option<f64>,
    pub scale_y: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LayerPatch {
    pub name: Option<String>,
    pub visible: Option<bool>,
    pub opacity: Option<f32>,
    pub blend: Option<BlendMode>,
    pub transform: Option<TransformPatch>,
    /// Position counted from the bottom (0 = bottom).
    pub index: Option<i64>,
}

pub fn update_layer(state: &DocState, id: LayerId, p: &LayerPatch) -> Result<DocState> {
    let mut next = state.clone();
    let i = next.layer_index(id).ok_or_else(|| layer_not_found(id))?;
    {
        let layer = &mut next.layers[i];
        if let Some(n) = &p.name {
            let n = n.trim();
            if n.is_empty() {
                return Err(Error::invalid("レイヤー名を空にはできません"));
            }
            layer.name = n.to_string();
        }
        if let Some(v) = p.visible {
            layer.visible = v;
        }
        if let Some(o) = p.opacity {
            if !o.is_finite() {
                return Err(Error::invalid("opacity に有限の数値を指定してください"));
            }
            layer.opacity = o.clamp(0.0, 1.0);
        }
        if let Some(b) = p.blend {
            layer.blend = b;
        }
        if let Some(tp) = &p.transform {
            let LayerKind::Image { transform, .. } = &mut layer.kind else {
                return Err(Error::invalid("調整レイヤーには transform を指定できません"));
            };
            let mut t = *transform;
            for (v, slot, name) in [
                (tp.tx, &mut t.tx, "tx"),
                (tp.ty, &mut t.ty, "ty"),
                (tp.rotation, &mut t.rotation, "rotation"),
                (tp.scale_x, &mut t.scale_x, "scale_x"),
                (tp.scale_y, &mut t.scale_y, "scale_y"),
            ] {
                if let Some(v) = v {
                    *slot = finite(v, name)?;
                }
            }
            if t.scale_x == 0.0 || t.scale_y == 0.0 {
                return Err(Error::invalid("拡大率に 0 は指定できません"));
            }
            t.rotation = normalize_angle(t.rotation);
            *transform = t.clamped();
        }
    }
    if let Some(idx) = p.index {
        let layer = next.layers.remove(i);
        insert_at(&mut next.layers, Some(idx), layer);
    }
    Ok(next)
}

pub fn delete_layer(state: &DocState, id: LayerId) -> Result<DocState> {
    let i = state.layer_index(id).ok_or_else(|| layer_not_found(id))?;
    if state.layers[i].is_image() && state.layers.iter().filter(|l| l.is_image()).count() == 1 {
        return Err(Error::invalid("最後の画像レイヤーは削除できません"));
    }
    let mut next = state.clone();
    next.layers.remove(i);
    if next.selected_layer == id {
        // One below, or else one above (which is now at index i).
        let j = if i > 0 { i - 1 } else { 0 };
        next.selected_layer = next.layers[j].id;
    }
    Ok(next)
}

pub fn select_layer(state: &DocState, id: LayerId) -> Result<DocState> {
    state.layer(id).ok_or_else(|| layer_not_found(id))?;
    let mut next = state.clone();
    next.selected_layer = id;
    Ok(next)
}

fn with_adjust(
    state: &DocState,
    id: LayerId,
    f: impl FnOnce(&mut Adjustments) -> Result<()>,
) -> Result<DocState> {
    let mut next = state.clone();
    let layer = next.layer_mut(id).ok_or_else(|| layer_not_found(id))?;
    f(layer.adjust_mut())?;
    Ok(next)
}

/// Partial update; returns the new state and the parameter names given.
pub fn set_adjustments(
    state: &DocState,
    id: LayerId,
    values: &serde_json::Value,
) -> Result<(DocState, Vec<&'static str>)> {
    let mut names = Vec::new();
    let next = with_adjust(state, id, |a| {
        names = params::apply_partial(a, values)?;
        Ok(())
    })?;
    Ok((next, names))
}

pub fn nudge_adjustment(
    state: &DocState,
    id: LayerId,
    param: &str,
    delta: f32,
) -> Result<(DocState, params::ParamValue)> {
    let mut value = params::ParamValue::Number(0.0);
    let next = with_adjust(state, id, |a| {
        value = params::nudge(a, param, delta)?;
        Ok(())
    })?;
    Ok((next, value))
}

pub fn reset_adjustments(state: &DocState, id: LayerId, names: Option<&[String]>) -> Result<DocState> {
    with_adjust(state, id, |a| params::reset(a, names))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::PixelFormat;
    use crate::model::DocState;

    fn doc(w: u32, h: u32) -> DocState {
        let img = Image::new(w, h, PixelFormat::Gray8, vec![0; (w * h) as usize]).unwrap();
        DocState::from_image(Arc::new(img), 1)
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn rotate_roundtrip_keep() {
        let s = doc(300, 200);
        let r = rotate(
            &rotate(&s, 13.0, RotateMode::Keep).unwrap(),
            -13.0,
            RotateMode::Keep,
        )
        .unwrap();
        assert!(close(r.frame.angle, 0.0));
        assert_eq!(r.frame.size, s.frame.size);
    }

    #[test]
    fn expand_sizes() {
        let s = doc(300, 200);
        let r = rotate_90(&s, Quarter::Cw).unwrap();
        assert_eq!(r.frame.size, Size::new(200.0, 300.0));
        assert_eq!(r.frame.angle, -90.0);
        let r = rotate(&s, 30.0, RotateMode::Expand).unwrap();
        let (sn, cs) = (0.5f64, 3f64.sqrt() / 2.0);
        assert_eq!(
            r.frame.size,
            Size::new(
                (300.0 * cs + 200.0 * sn).round(),
                (300.0 * sn + 200.0 * cs).round()
            )
        );
        let r = rotate_90(&s, Quarter::Half).unwrap();
        assert_eq!(r.frame.size, s.frame.size);
        assert_eq!(r.frame.angle, 180.0);
    }

    #[test]
    fn crop_mode_rect_is_inside() {
        // The inscribed rectangle's corners, mapped to base space, lie inside the original image.
        for (w, h, theta) in [
            (300.0, 200.0, 7.0),
            (200.0, 300.0, -25.0),
            (400.0, 100.0, 40.0),
            (500.0, 500.0, 45.0),
        ] {
            let s = doc(w as u32, h as u32);
            let r = rotate(&s, theta, RotateMode::Crop).unwrap();
            let m = r.frame.canvas_to_base();
            let (cw, ch) = (r.frame.size.width, r.frame.size.height);
            for p in [
                Point::new(0.0, 0.0),
                Point::new(cw, 0.0),
                Point::new(cw, ch),
                Point::new(0.0, ch),
            ] {
                let q = m.apply(p);
                assert!(
                    q.x >= -1e-6 && q.y >= -1e-6 && q.x <= w + 1e-6 && q.y <= h + 1e-6,
                    "{w}×{h} θ={theta}: {q:?}"
                );
            }
            assert!(cw >= 1.0 && ch >= 1.0);
        }
    }

    #[test]
    fn inscribed_known_values() {
        assert_eq!(inscribed_size(300.0, 200.0, 0.0), (300.0, 200.0));
        assert_eq!(inscribed_size(300.0, 200.0, 90.0), (200.0, 300.0));
        // A square at 45° keeps a square of side w/√2.
        let (a, b) = inscribed_size(100.0, 100.0, 45.0);
        assert_eq!((a, b), (70.0, 70.0));
    }

    /// The closed form spec 01 §5 used before the general solver, as a cross-check.
    fn inscribed_closed_form(w: f64, h: f64, theta: f64) -> (f64, f64) {
        let (s, c) = sin_cos_deg(theta);
        let (n, c) = (s.abs(), c.abs());
        let long = w.max(h);
        let short = w.min(h);
        let (wr, hr) = if short <= 2.0 * n * c * long || (n - c).abs() < 1e-10 {
            let x = short / 2.0;
            if w >= h {
                (x / n, x / c)
            } else {
                (x / c, x / n)
            }
        } else {
            let d = c * c - n * n;
            ((w * c - h * n) / d, (h * c - w * n) / d)
        };
        ((wr + 1e-9).floor().max(1.0), (hr + 1e-9).floor().max(1.0))
    }

    #[test]
    fn solver_matches_the_closed_form() {
        for (w, h) in [
            (300.0, 200.0),
            (200.0, 300.0),
            (400.0, 100.0),
            (500.0, 500.0),
            (37.0, 1000.0),
        ] {
            for theta in [0.5, 3.0, 7.0, -13.0, 25.0, 40.0, 44.9, 45.0, 60.0, -80.0] {
                let got = inscribed_size(w, h, theta);
                let want = inscribed_closed_form(w, h, theta);
                assert!(got == want, "{w}×{h} θ={theta}: {got:?} vs {want:?}");
            }
        }
    }

    /// Corners of the frame in base space all lie inside `k` (within `eps` pixels).
    fn frame_inside(f: &Frame, k: &RotRect, eps: f64) -> bool {
        f.as_rot_rect().corners().iter().all(|&q| k.contains(q, eps))
    }

    #[test]
    fn straighten_there_and_back_restores_the_size() {
        for s in [
            doc(300, 200),
            flip(&doc(300, 200), Axis::Horizontal),
            doc(1001, 999),
        ] {
            let a = rotate(&s, 3.0, RotateMode::Crop).unwrap();
            assert!(a.frame.size.width < s.frame.size.width);
            let b = rotate(&a, -3.0, RotateMode::Crop).unwrap();
            assert_eq!(b.frame.size, s.frame.size);
            assert!(close(b.frame.angle, s.frame.angle));
            assert!(b.frame.center.dist(s.frame.center) < 1e-9);
        }
    }

    #[test]
    fn small_straightens_equal_one_by_the_sum() {
        let s = doc(640, 480);
        let mut r = s.clone();
        for _ in 0..7 {
            r = rotate(&r, 0.5, RotateMode::Crop).unwrap();
        }
        let once = rotate(&s, 3.5, RotateMode::Crop).unwrap();
        assert_eq!(r.frame.size, once.frame.size);
        assert!(close(r.frame.angle, once.frame.angle));
        // Alternating directions does not shrink either.
        let mut z = s.clone();
        for d in [2.0, -4.0, 1.5, 0.5] {
            z = rotate(&z, d, RotateMode::Crop).unwrap();
        }
        assert_eq!(z.frame.size, s.frame.size);
    }

    #[test]
    fn straighten_stays_inside_the_original_extent() {
        let s = doc(400, 300);
        let e = original_extent(&s);
        let mut r = s.clone();
        for d in [7.0, -2.0, 30.0, -44.0, 12.5, 90.0, -3.0] {
            r = rotate(&r, d, RotateMode::Crop).unwrap();
            assert!(frame_inside(&r.frame, &e, 1e-6), "{:?}", r.frame);
            // The kept area is as large as the canvas-only formula for a single turn.
            let total = -r.frame.angle;
            let (w, h) = inscribed_size(400.0, 300.0, total);
            assert_eq!(r.frame.size, Size::new(w, h), "total {total}");
        }
    }

    #[test]
    fn straighten_after_a_crop_keeps_inside_the_crop() {
        let s = doc(1000, 800);
        let c = crop_rect(&s, &Rect::new(100.0, 100.0, 300.0, 200.0)).unwrap();
        let b = c.crop_bound.unwrap();
        let r = rotate(&c, 4.0, RotateMode::Crop).unwrap();
        assert!(frame_inside(&r.frame, &b, 1e-6));
        assert_eq!(
            r.frame.size,
            Size::new(
                inscribed_size(300.0, 200.0, 4.0).0,
                inscribed_size(300.0, 200.0, 4.0).1
            )
        );
        let back = rotate(
            &rotate(&r, 2.0, RotateMode::Crop).unwrap(),
            -6.0,
            RotateMode::Crop,
        )
        .unwrap();
        assert_eq!(back.frame.size, Size::new(300.0, 200.0));
        assert_eq!(back.crop_bound, c.crop_bound);
        // reset_frame forgets the crop: straightening then uses the whole image again.
        let f = reset_frame(&r).unwrap();
        assert_eq!(f.crop_bound, None);
        assert_eq!(f.frame, s.frame);
    }

    #[test]
    fn straighten_a_crop_reaching_past_the_image() {
        // A crop that extends 50 px past the right edge: straightening also trims the
        // transparent part, staying inside both the crop and the image.
        let s = doc(400, 300);
        let c = crop_rect(&s, &Rect::new(200.0, 0.0, 250.0, 300.0)).unwrap();
        let r = rotate(&c, 0.0001, RotateMode::Crop).unwrap();
        assert!(frame_inside(&r.frame, &original_extent(&s), 1e-6));
        assert!(frame_inside(&r.frame, &c.crop_bound.unwrap(), 1e-6));
        assert!(r.frame.size.width <= 150.0);
    }

    #[test]
    fn straighten_off_centre_and_outside() {
        // The bottom layer moved: the frame centre is off the extent's centre.
        let s = doc(400, 300);
        let mut moved = s.clone();
        if let LayerKind::Image { transform, .. } = &mut moved.layers[0].kind {
            transform.tx = 100.0;
        }
        let r = rotate(&moved, 5.0, RotateMode::Crop).unwrap();
        assert!(frame_inside(&r.frame, &original_extent(&moved), 1e-6));
        assert!(r.frame.center.dist(s.frame.center) < 1e-9);
        // The centre outside the image: no rectangle fits.
        let out = crop_rect(&s, &Rect::new(500.0, 0.0, 50.0, 50.0)).unwrap();
        assert!(rotate(&out, 2.0, RotateMode::Crop).is_err());
    }

    #[test]
    fn flips_compose() {
        let s = doc(10, 10);
        let h = flip(&s, Axis::Horizontal);
        assert!(h.frame.flip_h);
        let hv = flip(&h, Axis::Vertical);
        assert!(!hv.frame.flip_h && close(hv.frame.angle, 180.0));
        // Flipping both ways equals a half turn.
        let half = rotate_90(&s, Quarter::Half).unwrap();
        let m1 = hv.frame.canvas_to_base();
        let m2 = half.frame.canvas_to_base();
        for p in [Point::new(1.0, 2.0), Point::new(9.0, 0.5)] {
            assert!(m1.apply(p).dist(m2.apply(p)) < 1e-9);
        }
    }

    #[test]
    fn rotate_under_flip_matches_screen() {
        // Rotating a mirrored canvas clockwise must look clockwise on screen.
        let s = flip(&doc(100, 100), Axis::Horizontal);
        let r = rotate(&s, 10.0, RotateMode::Keep).unwrap();
        assert!(close(r.frame.apparent_angle(), s.frame.apparent_angle() + 10.0));
    }

    #[test]
    fn crop_maps_center_and_angle() {
        let s = doc(400, 300);
        let r = crop(
            &s,
            &RotRect {
                cx: 100.0,
                cy: 50.0,
                width: 80.4,
                height: 39.6,
                angle: 3.0,
            },
        )
        .unwrap();
        assert_eq!(r.frame.size, Size::new(80.0, 40.0));
        assert!(r.frame.center.dist(Point::new(100.0, 50.0)) < 1e-9);
        assert!(close(r.frame.angle, 3.0));
        // Cropping again in the new canvas composes.
        let r2 = crop(
            &r,
            &RotRect {
                cx: 40.0,
                cy: 20.0,
                width: 10.0,
                height: 10.0,
                angle: -3.0,
            },
        )
        .unwrap();
        assert!(close(r2.frame.angle, 0.0));
        assert!(r2.frame.center.dist(Point::new(100.0, 50.0)) < 1e-9);
        assert!(crop(
            &s,
            &RotRect {
                cx: 0.0,
                cy: 0.0,
                width: 0.2,
                height: 5.0,
                angle: 0.0
            }
        )
        .is_err());
        assert!(crop(
            &s,
            &RotRect {
                cx: 0.0,
                cy: 0.0,
                width: 70_000.0,
                height: 5.0,
                angle: 0.0
            }
        )
        .is_err());
        assert!(crop(
            &s,
            &RotRect {
                cx: 0.0,
                cy: 0.0,
                width: 30_000.0,
                height: 30_000.0,
                angle: 0.0
            }
        )
        .is_err());
    }

    #[test]
    fn reset_frame_and_angle() {
        let s = doc(300, 200);
        let r = rotate_90(
            &crop(
                &s,
                &RotRect {
                    cx: 50.0,
                    cy: 50.0,
                    width: 20.0,
                    height: 20.0,
                    angle: 5.0,
                },
            )
            .unwrap(),
            Quarter::Cw,
        )
        .unwrap();
        let a = reset_angle(&r).unwrap();
        assert!(close(a.frame.fine_angle(), 0.0));
        assert!(close(a.frame.apparent_angle(), 90.0));
        let f = reset_frame(&r).unwrap();
        assert_eq!(f.frame, s.frame);
    }

    #[test]
    fn layer_lifecycle() {
        let s = doc(100, 80);
        let img = Arc::new(Image::new(10, 10, PixelFormat::Gray8, vec![0; 100]).unwrap());
        let s2 = add_image_layer(&s, 2, img, "x".into(), None);
        assert_eq!(s2.layers.len(), 2);
        assert_eq!(s2.selected_layer, 2);
        let LayerKind::Image { transform, .. } = &s2.layers[1].kind else {
            panic!()
        };
        assert_eq!((transform.tx, transform.ty), (45.0, 35.0));
        let s3 = add_adjustment_layer(&s2, 3, "調整 1".into(), Some(0));
        assert_eq!(s3.layers[0].id, 3);
        let s4 = update_layer(
            &s3,
            3,
            &LayerPatch {
                index: Some(99),
                opacity: Some(2.0),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(s4.layers.last().unwrap().id, 3);
        assert_eq!(s4.layers.last().unwrap().opacity, 1.0);
        assert!(update_layer(
            &s4,
            3,
            &LayerPatch {
                transform: Some(TransformPatch::default()),
                ..Default::default()
            }
        )
        .is_err());
        let s5 = delete_layer(&s4, 2).unwrap();
        assert!(delete_layer(&s5, 1).is_err(), "last image layer");
        let s6 = delete_layer(&s5, 3).unwrap();
        assert_eq!(s6.selected_layer, 1);
        assert!(select_layer(&s6, 42).is_err());
    }

    #[test]
    fn added_layer_on_rotated_canvas_is_upright() {
        let s = rotate(&flip(&doc(100, 100), Axis::Horizontal), 30.0, RotateMode::Keep).unwrap();
        let t = initial_layer_transform(&s.frame, 20.0, 10.0);
        // Layer x-axis direction on canvas: base direction mapped back to canvas must be +x.
        let m = t.layer_to_base(20.0, 10.0).then(&s.frame.base_to_canvas());
        let d = m.apply_vec(Point::new(1.0, 0.0));
        assert!(close(d.x, 1.0) && close(d.y, 0.0), "{d:?}");
        let c = m.apply(Point::new(10.0, 5.0));
        assert!(c.dist(Point::new(50.0, 50.0)) < 1e-9);
    }
}
