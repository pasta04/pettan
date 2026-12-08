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

/// Largest axis-aligned rectangle inside a `w × h` rectangle rotated by θ (spec 01 §5).
pub fn inscribed_size(w: f64, h: f64, theta: f64) -> (f64, f64) {
    let (s, c) = sin_cos_deg(theta);
    let (n, c) = (s.abs(), c.abs());
    if n == 0.0 {
        return (w, h);
    }
    if c == 0.0 {
        return (h, w);
    }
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
    // Guard against float error pushing the floor up by one.
    ((wr + 1e-9).floor().max(1.0), (hr + 1e-9).floor().max(1.0))
}

/// Rotates the image clockwise by `theta` degrees on screen.
pub fn rotate(state: &DocState, theta: f64, mode: RotateMode) -> Result<DocState> {
    let theta = finite(theta, "angle")?;
    let f = state.frame;
    let (w, h) = (f.size.width, f.size.height);
    let size = match mode {
        RotateMode::Keep => f.size,
        RotateMode::Expand => {
            let (s, c) = sin_cos_deg(theta);
            let (n, c) = (s.abs(), c.abs());
            check_canvas((w * c + h * n).round().max(1.0), (w * n + h * c).round().max(1.0))?
        }
        RotateMode::Crop => {
            let (a, b) = inscribed_size(w, h, theta);
            check_canvas(a, b)?
        }
    };
    let mut next = state.clone();
    next.frame = Frame {
        size,
        angle: normalize_angle(f.angle - f.sigma() * theta),
        ..f
    };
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
    Ok(next)
}

pub fn crop_rect(state: &DocState, r: &Rect) -> Result<DocState> {
    crop(state, &RotRect::from_rect(r))
}

/// Fits the frame to the bottom image layer's placement.
pub fn reset_frame(state: &DocState) -> Result<DocState> {
    let layer = state.bottom_image_layer();
    let LayerKind::Image {
        pixels, transform: t, ..
    } = &layer.kind
    else {
        return Err(Error::internal("最下層の画像レイヤーが見つかりません"));
    };
    let (w, h) = (pixels.width as f64, pixels.height as f64);
    let size = check_canvas(
        (w * t.scale_x.abs()).round().max(1.0),
        (h * t.scale_y.abs()).round().max(1.0),
    )?;
    let mut next = state.clone();
    next.frame = Frame {
        center: Point::new(w / 2.0 + t.tx, h / 2.0 + t.ty),
        size,
        angle: normalize_angle(t.rotation),
        flip_h: false,
    };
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
