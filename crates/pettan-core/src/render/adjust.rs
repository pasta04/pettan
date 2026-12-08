//! Adjustment pipeline (spec 02 §4). Operates on a premultiplied band in place.
//!
//! Stages run in a fixed order on straight colour; each is skipped when its parameters are at
//! their defaults. Spatial stages (1, 10 and adaptive 11) weight neighbours by alpha.

use crate::model::{Adjustments, BinarizeMethod};
use rayon::prelude::*;
use std::sync::OnceLock;

/// Rec. 709 luma on encoded values.
#[inline]
pub fn luma(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[inline]
fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

pub fn to_linear_exact(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

pub fn to_encoded_exact(l: f32) -> f32 {
    if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

const LUT_SIZE: usize = 4096;
const WB_LUT: usize = 1024;

struct SrgbLut {
    lin: Vec<f32>,
    enc: Vec<f32>,
}

fn srgb_lut() -> &'static SrgbLut {
    static LUT: OnceLock<SrgbLut> = OnceLock::new();
    LUT.get_or_init(|| {
        let f = |g: fn(f32) -> f32| (0..=LUT_SIZE).map(|i| g(i as f32 / LUT_SIZE as f32)).collect();
        SrgbLut {
            lin: f(to_linear_exact),
            enc: f(to_encoded_exact),
        }
    })
}

#[inline]
fn lut_lookup(t: &[f32], v: f32) -> f32 {
    let x = clamp01(v) * LUT_SIZE as f32;
    let i = (x as usize).min(LUT_SIZE - 1);
    let f = x - i as f32;
    t[i] + (t[i + 1] - t[i]) * f
}

/// sRGB → linear for inputs in 0..1 (inputs are clamped).
#[inline]
pub fn to_linear(v: f32) -> f32 {
    lut_lookup(&srgb_lut().lin, v)
}

/// Linear → sRGB, clamped to 0..1 (the pipeline clamps after this stage anyway).
#[inline]
pub fn to_encoded(l: f32) -> f32 {
    lut_lookup(&srgb_lut().enc, l)
}

fn denoise_radius(a: &Adjustments, scale: f64) -> Option<usize> {
    (a.denoise > 0.0 && 2.0 * scale >= 0.5).then(|| ((2.0 * scale).round() as usize).max(1))
}

fn sharpen_sigma(a: &Adjustments, scale: f64) -> Option<f64> {
    let s = scale;
    (a.sharpen > 0.0 && s >= 0.3).then_some(s)
}

fn adaptive_radius(a: &Adjustments, scale: f64) -> Option<usize> {
    (a.binarize.enabled && a.binarize.method == BinarizeMethod::Adaptive)
        .then(|| ((a.binarize.radius as f64 * scale).round() as usize).max(1))
}

/// Radius in output px of the spatial filters `a` enables at `scale` (spec 02 §2).
pub fn spatial_radius(a: &Adjustments, scale: f64) -> f64 {
    let mut r = 0.0;
    if let Some(d) = denoise_radius(a, scale) {
        r += d as f64;
    }
    if let Some(s) = sharpen_sigma(a, scale) {
        r += (3.0 * s).ceil();
    }
    if let Some(b) = adaptive_radius(a, scale) {
        r += b as f64;
    }
    r
}

/// Per-pixel constants for stages 2–9.
struct PointOps {
    wb: Option<[f32; 3]>,
    /// Stage 2 folded into one table per channel: `clamp01(enc(lin(v)·g))`.
    wb_lut: Option<Box<[[f32; WB_LUT + 1]; 3]>>,
    levels: Option<(f32, f32, f32)>,
    brightness: Option<f32>,
    contrast: Option<f32>,
    hs: Option<(f32, f32)>,
    sat: Option<(f32, f32)>,
    hue: Option<[[f32; 3]; 3]>,
    grayscale: bool,
    invert: bool,
}

impl PointOps {
    fn new(a: &Adjustments) -> PointOps {
        let wb = (a.exposure != 0.0 || a.temperature != 0.0 || a.tint != 0.0).then(|| {
            let t = a.temperature / 100.0;
            let g = a.tint / 100.0;
            let gr = 2f32.powf(0.4 * t);
            let gb = 2f32.powf(-0.4 * t);
            let gg = 2f32.powf(-0.4 * g);
            let n = 0.2126 * gr + 0.7152 * gg + 0.0722 * gb;
            let k = 2f32.powf(a.exposure) / n;
            [gr * k, gg * k, gb * k]
        });
        let levels = (a.black_point != 0.0 || a.white_point != 1.0 || a.gamma != 1.0).then_some((
            a.black_point,
            a.white_point,
            1.0 / a.gamma,
        ));
        let brightness = (a.brightness != 0.0).then(|| 2f32.powf(-a.brightness / 100.0));
        let contrast = (a.contrast != 0.0).then(|| 2f32.powf(2.0 * a.contrast / 100.0));
        let hs =
            (a.highlights != 0.0 || a.shadows != 0.0).then_some((a.highlights / 100.0, a.shadows / 100.0));
        let sat = (a.saturation != 0.0 || a.vibrance != 0.0)
            .then_some((1.0 + a.saturation / 100.0, a.vibrance / 100.0));
        let hue = (a.hue != 0.0).then(|| hue_matrix(a.hue));
        PointOps {
            wb,
            wb_lut: None,
            levels,
            brightness,
            contrast,
            hs,
            sat,
            hue,
            grayscale: a.grayscale,
            invert: a.invert,
        }
    }

    /// Builds the stage-2 table from the exact functions (once per render).
    fn with_wb_lut(mut self) -> Self {
        if let Some(g) = self.wb {
            let mut t = Box::new([[0.0f32; WB_LUT + 1]; 3]);
            for (c, row) in t.iter_mut().enumerate() {
                for (i, v) in row.iter_mut().enumerate() {
                    *v = clamp01(to_encoded_exact(to_linear_exact(i as f32 / WB_LUT as f32) * g[c]));
                }
            }
            self.wb_lut = Some(t);
        }
        self
    }

    #[inline(always)]
    fn apply(&self, c: &mut [f32; 3], to_lin: impl Fn(f32) -> f32, to_enc: impl Fn(f32) -> f32) {
        if let Some(t) = &self.wb_lut {
            for i in 0..3 {
                let x = clamp01(c[i]) * WB_LUT as f32;
                let k = (x as usize).min(WB_LUT - 1);
                let row = &t[i];
                c[i] = row[k] + (row[k + 1] - row[k]) * (x - k as f32);
            }
        } else if let Some(g) = self.wb {
            for i in 0..3 {
                c[i] = clamp01(to_enc(to_lin(clamp01(c[i])) * g[i]));
            }
        }
        if let Some((b, w, inv_g)) = self.levels {
            for v in c.iter_mut() {
                *v = clamp01((*v - b) / (w - b)).powf(inv_g);
            }
        }
        if let Some(e) = self.brightness {
            for v in c.iter_mut() {
                *v = clamp01(*v).powf(e);
            }
        }
        if let Some(k) = self.contrast {
            for v in c.iter_mut() {
                *v = clamp01(0.5 + (*v - 0.5) * k);
            }
        }
        if let Some((hl, sh)) = self.hs {
            let l = clamp01(luma(c[0], c[1], c[2]));
            let ws = l * (1.0 - l).powi(3) / 0.105_468_75;
            let wh = (1.0 - l) * l.powi(3) / 0.105_468_75;
            let d = 0.25 * (sh * ws + hl * wh);
            for v in c.iter_mut() {
                *v = clamp01(*v + d);
            }
        }
        if let Some((s, vib)) = self.sat {
            let l = luma(c[0], c[1], c[2]);
            let m = c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]);
            let f = (s * (1.0 + vib * (1.0 - m))).max(0.0);
            for v in c.iter_mut() {
                *v = clamp01(l + (*v - l) * f);
            }
        }
        if let Some(m) = self.hue {
            let o = [0, 1, 2].map(|r| clamp01(m[r][0] * c[0] + m[r][1] * c[1] + m[r][2] * c[2]));
            *c = o;
        }
        if self.grayscale {
            let l = luma(c[0], c[1], c[2]);
            *c = [l; 3];
        }
        if self.invert {
            for v in c.iter_mut() {
                *v = 1.0 - *v;
            }
        }
    }
}

/// Rotation about the grey axis (spec 02 §4 stage 8).
fn hue_matrix(deg: f32) -> [[f32; 3]; 3] {
    let (s, c) = (deg as f64).to_radians().sin_cos();
    let j = (1.0 - c) / 3.0;
    let k = s / 3f64.sqrt();
    let m = [
        [c + j, j - k, j + k],
        [j + k, c + j, j - k],
        [j - k, j + k, c + j],
    ];
    m.map(|r| r.map(|v| v as f32))
}

/// Straight colour and alpha planes of a band.
struct Planes {
    rgb: Vec<[f32; 3]>,
    alpha: Vec<f32>,
}

/// Adjustments with their per-render constants precomputed.
pub struct Prepared {
    a: Adjustments,
    ops: PointOps,
    scale: f64,
}

/// Precomputes constants for rendering `a` at `scale`; reuse it for every band.
pub fn prepare(a: &Adjustments, scale: f64) -> Prepared {
    Prepared {
        a: a.clone(),
        ops: PointOps::new(a).with_wb_lut(),
        scale,
    }
}

/// Applies `a` in place to a premultiplied band of `w × h` pixels.
pub fn apply(px: &mut [[f32; 4]], w: usize, h: usize, a: &Adjustments, scale: f64) {
    if !a.is_identity() {
        apply_prepared(px, w, h, &prepare(a, scale));
    }
}

/// Applies prepared adjustments in place to a premultiplied band.
pub fn apply_prepared(px: &mut [[f32; 4]], w: usize, h: usize, p: &Prepared) {
    let (a, ops, scale) = (&p.a, &p.ops, p.scale);
    if a.is_identity() {
        return;
    }
    let lut = srgb_lut();
    let lin = |v: f32| lut_lookup(&lut.lin, v);
    let enc = |v: f32| lut_lookup(&lut.enc, v);
    let spatial = denoise_radius(a, scale).is_some()
        || sharpen_sigma(a, scale).is_some()
        || adaptive_radius(a, scale).is_some();

    if !spatial {
        // Fast path: every stage is a point operation, so do it all in one pass.
        let fixed = a
            .binarize
            .enabled
            .then(|| (a.binarize.threshold / 255.0, a.binarize.softness / 100.0 * 0.2));
        px.par_chunks_mut(4096).for_each(|chunk| {
            for q in chunk {
                let al = q[3];
                if al <= 0.0 {
                    *q = [0.0; 4];
                    continue;
                }
                let inv = 1.0 / al;
                let mut c = [clamp01(q[0] * inv), clamp01(q[1] * inv), clamp01(q[2] * inv)];
                ops.apply(&mut c, lin, enc);
                if let Some((t, soft)) = fixed {
                    let v = threshold_value(luma(c[0], c[1], c[2]), t, soft);
                    c = [v; 3];
                }
                *q = [c[0] * al, c[1] * al, c[2] * al, al];
            }
        });
        return;
    }

    let mut p = Planes {
        rgb: px
            .iter()
            .map(|q| {
                if q[3] > 0.0 {
                    [q[0] / q[3], q[1] / q[3], q[2] / q[3]].map(clamp01)
                } else {
                    [0.0; 3]
                }
            })
            .collect(),
        alpha: px.iter().map(|q| q[3]).collect(),
    };
    if let Some(r) = denoise_radius(a, scale) {
        denoise(&mut p, w, h, r, a.denoise);
    }
    p.rgb
        .par_chunks_mut(4096)
        .zip(p.alpha.par_chunks(4096))
        .for_each(|(cs, als)| {
            for (c, &al) in cs.iter_mut().zip(als) {
                if al > 0.0 {
                    ops.apply(c, lin, enc);
                }
            }
        });
    if let Some(sigma) = sharpen_sigma(a, scale) {
        sharpen(&mut p, w, h, sigma, 1.5 * a.sharpen / 100.0);
    }
    if a.binarize.enabled {
        binarize(&mut p, w, h, a, scale);
    }
    for ((q, c), &al) in px.iter_mut().zip(p.rgb.iter()).zip(p.alpha.iter()) {
        *q = if al > 0.0 {
            [c[0] * al, c[1] * al, c[2] * al, al]
        } else {
            [0.0; 4]
        };
    }
}

#[inline]
fn threshold_value(l: f32, t: f32, soft: f32) -> f32 {
    if soft == 0.0 {
        if l >= t {
            1.0
        } else {
            0.0
        }
    } else {
        smoothstep(t - soft / 2.0, t + soft / 2.0, l)
    }
}

fn denoise(p: &mut Planes, w: usize, h: usize, r: usize, strength: f32) {
    let sigma_s = r as f32 / 2.0;
    let sigma_r = 0.02 + 0.10 * strength / 100.0;
    let inv_s = 1.0 / (2.0 * sigma_s * sigma_s);
    let inv_r = 1.0 / (2.0 * sigma_r * sigma_r);
    let ri = r as isize;
    let src = &p.rgb;
    let alpha = &p.alpha;
    let out: Vec<[f32; 3]> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            if alpha[i] <= 0.0 {
                return src[i];
            }
            let (x, y) = ((i % w) as isize, (i / w) as isize);
            let c0 = src[i];
            let mut acc = [0.0f32; 3];
            let mut wsum = 0.0f32;
            for dy in -ri..=ri {
                let yy = (y + dy).clamp(0, h as isize - 1) as usize;
                for dx in -ri..=ri {
                    let xx = (x + dx).clamp(0, w as isize - 1) as usize;
                    let j = yy * w + xx;
                    let al = alpha[j];
                    if al <= 0.0 {
                        continue;
                    }
                    let c = src[j];
                    let d2 = (c[0] - c0[0]).powi(2) + (c[1] - c0[1]).powi(2) + (c[2] - c0[2]).powi(2);
                    let wgt = al * (-((dx * dx + dy * dy) as f32) * inv_s).exp() * (-d2 * inv_r).exp();
                    for k in 0..3 {
                        acc[k] += wgt * c[k];
                    }
                    wsum += wgt;
                }
            }
            if wsum > 0.0 {
                acc.map(|v| v / wsum)
            } else {
                c0
            }
        })
        .collect();
    p.rgb = out;
}

fn gaussian_kernel(sigma: f64) -> Vec<f32> {
    let r = (3.0 * sigma).ceil() as isize;
    let k: Vec<f64> = (-r..=r)
        .map(|i| (-(i * i) as f64 / (2.0 * sigma * sigma)).exp())
        .collect();
    let s: f64 = k.iter().sum();
    k.iter().map(|v| (v / s) as f32).collect()
}

/// Alpha-weighted separable convolution of `n`-channel data with a symmetric kernel.
fn blur_weighted<const N: usize>(
    data: &[[f32; N]],
    alpha: &[f32],
    w: usize,
    h: usize,
    k: &[f32],
) -> Vec<[f32; N]> {
    let r = (k.len() / 2) as isize;
    // Horizontal pass on premultiplied values (value·alpha) and alpha.
    let pass = |src: &[([f32; N], f32)], horizontal: bool| -> Vec<([f32; N], f32)> {
        (0..w * h)
            .into_par_iter()
            .map(|i| {
                let (x, y) = ((i % w) as isize, (i / w) as isize);
                let mut acc = [0.0f32; N];
                let mut aw = 0.0f32;
                for (t, &kv) in k.iter().enumerate() {
                    let o = t as isize - r;
                    let j = if horizontal {
                        y as usize * w + (x + o).clamp(0, w as isize - 1) as usize
                    } else {
                        (y + o).clamp(0, h as isize - 1) as usize * w + x as usize
                    };
                    let (v, a) = src[j];
                    for c in 0..N {
                        acc[c] += kv * v[c];
                    }
                    aw += kv * a;
                }
                (acc, aw)
            })
            .collect()
    };
    let pre: Vec<([f32; N], f32)> = data
        .iter()
        .zip(alpha)
        .map(|(v, &a)| (v.map(|c| c * a), a))
        .collect();
    let hpass = pass(&pre, true);
    let vpass = pass(&hpass, false);
    vpass
        .into_iter()
        .map(|(v, a)| if a > 0.0 { v.map(|c| c / a) } else { [0.0; N] })
        .collect()
}

fn sharpen(p: &mut Planes, w: usize, h: usize, sigma: f64, amount: f32) {
    let k = gaussian_kernel(sigma);
    let blur = blur_weighted(&p.rgb, &p.alpha, w, h, &k);
    for (c, b) in p.rgb.iter_mut().zip(blur.iter()) {
        for i in 0..3 {
            c[i] = clamp01(c[i] + amount * (c[i] - b[i]));
        }
    }
}

/// Alpha-weighted box mean of `v` over a `(2r+1)²` window (separable).
fn box_mean(v: &[f32], alpha: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let k = vec![1.0f32; 2 * r + 1];
    let data: Vec<[f32; 1]> = v.iter().map(|&x| [x]).collect();
    blur_weighted(&data, alpha, w, h, &k)
        .into_iter()
        .map(|x| x[0])
        .collect()
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = clamp01((x - a) / (b - a));
    t * t * (3.0 - 2.0 * t)
}

fn binarize(p: &mut Planes, w: usize, h: usize, a: &Adjustments, scale: f64) {
    let lum: Vec<f32> = p.rgb.iter().map(|c| luma(c[0], c[1], c[2])).collect();
    let soft = a.binarize.softness / 100.0 * 0.2;
    let thresholds: Option<Vec<f32>> = adaptive_radius(a, scale).map(|r| {
        box_mean(&lum, &p.alpha, w, h, r)
            .into_iter()
            .map(|m| m - a.binarize.offset / 255.0)
            .collect()
    });
    let fixed = a.binarize.threshold / 255.0;
    for (i, c) in p.rgb.iter_mut().enumerate() {
        let t = thresholds.as_ref().map_or(fixed, |v| v[i]);
        *c = [threshold_value(lum[i], t, soft); 3];
    }
}

#[cfg(test)]
pub(crate) fn apply_point_reference(a: &Adjustments, c: [f32; 3]) -> [f32; 3] {
    let mut c = c;
    PointOps::new(a).apply(&mut c, to_linear_exact, |l| clamp01(to_encoded_exact(l)));
    c
}

#[cfg(test)]
pub(crate) fn apply_point_fast(a: &Adjustments, c: [f32; 3]) -> [f32; 3] {
    let mut c = c;
    PointOps::new(a)
        .with_wb_lut()
        .apply(&mut c, to_linear, to_encoded);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(a: &Adjustments, c: [f32; 3]) -> [f32; 3] {
        apply_point_reference(a, c)
    }

    fn close3(x: [f32; 3], y: [f32; 3], eps: f32) -> bool {
        x.iter().zip(y.iter()).all(|(a, b)| (a - b).abs() <= eps)
    }

    #[test]
    fn defaults_are_identity() {
        let a = Adjustments::default();
        let mut band = vec![[0.2, 0.3, 0.1, 0.5]; 9];
        let before = band.clone();
        apply(&mut band, 3, 3, &a, 1.0);
        assert_eq!(band, before);
    }

    #[test]
    fn exposure_doubles_linear_light() {
        let a = Adjustments {
            exposure: 1.0,
            ..Default::default()
        };
        let out = one(&a, [0.5, 0.5, 0.5]);
        let expect = to_encoded_exact(to_linear_exact(0.5) * 2.0);
        assert!(close3(out, [expect; 3], 1e-5), "{out:?}");
        // Clamped at white.
        assert_eq!(one(&a, [0.9, 0.9, 0.9]), [1.0; 3]);
        // Temperature warms: red up, blue down, grey luminance preserved in linear light.
        let a = Adjustments {
            temperature: 50.0,
            ..Default::default()
        };
        let o = one(&a, [0.5, 0.5, 0.5]);
        assert!(o[0] > 0.5 && o[2] < 0.5);
    }

    #[test]
    fn levels_brightness_contrast() {
        let a = Adjustments {
            black_point: 0.2,
            white_point: 0.8,
            ..Default::default()
        };
        assert!(close3(one(&a, [0.2, 0.5, 0.8]), [0.0, 0.5, 1.0], 1e-6));
        let a = Adjustments {
            gamma: 2.0,
            ..Default::default()
        };
        assert!(close3(one(&a, [0.25, 0.0, 1.0]), [0.5, 0.0, 1.0], 1e-6));
        let a = Adjustments {
            brightness: 100.0,
            ..Default::default()
        };
        assert!(close3(one(&a, [0.25, 0.0, 1.0]), [0.5, 0.0, 1.0], 1e-6));
        let a = Adjustments {
            contrast: 50.0,
            ..Default::default()
        };
        assert!(close3(one(&a, [0.5, 0.6, 0.75]), [0.5, 0.7, 1.0], 1e-6));
        let a = Adjustments {
            contrast: -100.0,
            ..Default::default()
        };
        assert!(close3(one(&a, [0.0, 1.0, 0.7]), [0.375, 0.625, 0.55], 1e-6));
    }

    #[test]
    fn highlights_shadows_weights() {
        // At L = 0.25 the shadow weight is 1: d = 0.25 · shadows/100.
        let a = Adjustments {
            shadows: 40.0,
            ..Default::default()
        };
        assert!(close3(one(&a, [0.25; 3]), [0.35; 3], 1e-6));
        let a = Adjustments {
            highlights: -40.0,
            ..Default::default()
        };
        assert!(close3(one(&a, [0.75; 3]), [0.65; 3], 1e-6));
        // Black and white are untouched.
        let a = Adjustments {
            shadows: 100.0,
            highlights: 100.0,
            ..Default::default()
        };
        assert!(close3(one(&a, [0.0; 3]), [0.0; 3], 1e-6));
    }

    #[test]
    fn saturation_vibrance_hue() {
        let a = Adjustments {
            saturation: -100.0,
            ..Default::default()
        };
        let o = one(&a, [0.8, 0.2, 0.4]);
        let l = luma(0.8, 0.2, 0.4);
        assert!(close3(o, [l; 3], 1e-6));
        let a = Adjustments {
            vibrance: 100.0,
            ..Default::default()
        };
        // m = 0 (grey) → unchanged; vibrance boosts low-saturation colours more.
        assert!(close3(one(&a, [0.5; 3]), [0.5; 3], 1e-6));
        let a = Adjustments {
            hue: 120.0,
            ..Default::default()
        };
        assert!(close3(one(&a, [1.0, 0.0, 0.0]), [0.0, 1.0, 0.0], 1e-5));
        let a = Adjustments {
            hue: -120.0,
            ..Default::default()
        };
        assert!(close3(one(&a, [1.0, 0.0, 0.0]), [0.0, 0.0, 1.0], 1e-5));
    }

    #[test]
    fn grayscale_and_invert() {
        let a = Adjustments {
            grayscale: true,
            invert: true,
            ..Default::default()
        };
        let l = luma(0.8, 0.2, 0.4);
        assert!(close3(one(&a, [0.8, 0.2, 0.4]), [1.0 - l; 3], 1e-6));
    }

    #[test]
    fn lut_matches_reference() {
        // Spec 02 §4.1: optimised path within 1/255 of the reference on random inputs.
        let mut s = 12345u64;
        let mut rnd = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 11) as f32 / (1u64 << 53) as f32
        };
        for _ in 0..100 {
            let a = Adjustments {
                exposure: rnd() * 6.0 - 3.0,
                temperature: rnd() * 200.0 - 100.0,
                tint: rnd() * 200.0 - 100.0,
                contrast: rnd() * 100.0 - 50.0,
                gamma: 0.5 + rnd() * 2.0,
                saturation: rnd() * 100.0 - 50.0,
                ..Default::default()
            };
            for _ in 0..50 {
                let c = [rnd(), rnd(), rnd()];
                let r = apply_point_reference(&a, c);
                let f = apply_point_fast(&a, c);
                assert!(close3(r, f, 1.0 / 255.0), "{a:?} {c:?}: {r:?} vs {f:?}");
            }
        }
    }

    fn gray_band(w: usize, h: usize, f: impl Fn(usize, usize) -> f32) -> Vec<[f32; 4]> {
        (0..w * h)
            .map(|i| {
                let v = f(i % w, i / w);
                [v, v, v, 1.0]
            })
            .collect()
    }

    #[test]
    fn binarize_fixed_and_soft() {
        let mut a = Adjustments::default();
        a.binarize.enabled = true;
        a.binarize.threshold = 128.0;
        let mut b = gray_band(3, 1, |x, _| [0.49, 0.51, 0.9][x]);
        apply(&mut b, 3, 1, &a, 1.0);
        assert_eq!(b.iter().map(|p| p[0]).collect::<Vec<_>>(), vec![0.0, 1.0, 1.0]);
        a.binarize.softness = 100.0;
        let mut b = gray_band(1, 1, |_, _| 128.0 / 255.0);
        apply(&mut b, 1, 1, &a, 1.0);
        assert!((b[0][0] - 0.5).abs() < 1e-4);
    }

    #[test]
    fn adaptive_binarize_handles_uneven_lighting() {
        // Paper brightness ramps 0.4 → 0.95 left to right; dark strokes are 0.25 below paper.
        let (w, h) = (200, 40);
        let paper = |x: usize| 0.4 + 0.55 * x as f32 / w as f32;
        let stroke = |x: usize, y: usize| x % 20 < 3 && (10..30).contains(&y);
        let band = gray_band(w, h, |x, y| if stroke(x, y) { paper(x) - 0.25 } else { paper(x) });
        let mut a = Adjustments::default();
        a.binarize.enabled = true;
        a.binarize.method = BinarizeMethod::Adaptive;
        a.binarize.radius = 10.0;
        a.binarize.offset = 10.0;
        let mut out = band.clone();
        apply(&mut out, w, h, &a, 1.0);
        let mut wrong = 0;
        for y in 12..28 {
            for x in 0..w {
                let expect = if stroke(x, y) { 0.0 } else { 1.0 };
                if out[y * w + x][0] != expect {
                    wrong += 1;
                }
            }
        }
        assert!(wrong < 20, "{wrong} wrong pixels");
        // A fixed threshold cannot do this.
        a.binarize.method = BinarizeMethod::Fixed;
        let mut fixed = band.clone();
        apply(&mut fixed, w, h, &a, 1.0);
        let lost = (0..w)
            .filter(|&x| stroke(x, 20) && fixed[20 * w + x][0] == 1.0)
            .count();
        let kept = (0..w)
            .filter(|&x| !stroke(x, 20) && fixed[20 * w + x][0] == 0.0)
            .count();
        assert!(lost + kept > 20);
    }

    #[test]
    fn sharpen_increases_edge_contrast_and_denoise_smooths() {
        let (w, h) = (20, 5);
        let edge = gray_band(w, h, |x, _| if x < 10 { 0.3 } else { 0.7 });
        let a = Adjustments {
            sharpen: 100.0,
            ..Default::default()
        };
        let mut s = edge.clone();
        apply(&mut s, w, h, &a, 1.0);
        assert!(s[2 * w + 9][0] < 0.3 && s[2 * w + 10][0] > 0.7);
        assert!((s[2 * w + 2][0] - 0.3).abs() < 1e-5);

        let noisy = gray_band(w, h, |x, y| 0.5 + if (x + y) % 2 == 0 { 0.01 } else { -0.01 });
        let a = Adjustments {
            denoise: 100.0,
            ..Default::default()
        };
        let mut d = noisy.clone();
        apply(&mut d, w, h, &a, 1.0);
        assert!((d[2 * w + 5][0] - 0.5).abs() < 0.005);
    }

    #[test]
    fn transparent_neighbours_do_not_bleed() {
        // A red transparent pixel next to opaque grey must not tint the grey under blur.
        let (w, h) = (9, 1);
        let mut band: Vec<[f32; 4]> = (0..w).map(|_| [0.5, 0.5, 0.5, 1.0]).collect();
        band[4] = [0.0; 4];
        let a = Adjustments {
            sharpen: 100.0,
            denoise: 50.0,
            ..Default::default()
        };
        apply(&mut band, w, h, &a, 1.0);
        for (i, p) in band.iter().enumerate() {
            if i != 4 {
                assert!(
                    (p[0] - 0.5).abs() < 1e-5 && (p[0] - p[1]).abs() < 1e-6,
                    "{i}: {p:?}"
                );
            }
        }
        assert_eq!(band[4], [0.0; 4]);
    }

    #[test]
    fn hue_matrix_preserves_grey() {
        let m = hue_matrix(37.0);
        for row in m {
            assert!((row.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn radius_sum() {
        let mut a = Adjustments {
            denoise: 10.0,
            sharpen: 10.0,
            ..Default::default()
        };
        a.binarize.enabled = true;
        a.binarize.method = BinarizeMethod::Adaptive;
        // denoise r = 2, sharpen ceil(3·1) = 3, adaptive 25.
        assert_eq!(spatial_radius(&a, 1.0), 30.0);
        // At scale 0.2 denoise and sharpen are skipped; adaptive radius = 5.
        assert_eq!(spatial_radius(&a, 0.2), 5.0);
    }
}
