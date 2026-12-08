//! `estimate_skew` (spec 03 §3).

use super::{find_regions, DetectOptions, WorkImage};
use crate::command::SkewMethod;
use crate::error::Result;
use crate::model::DocState;
use std::sync::atomic::AtomicBool;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Skew {
    /// How many degrees the content is turned clockwise.
    pub skew_angle: f64,
    pub confidence: f64,
    /// The method actually used (`Edges` or `Content`).
    pub method: SkewMethod,
}

impl Skew {
    pub fn correction_angle(&self) -> f64 {
        -self.skew_angle
    }
}

/// §3.1: the largest region's angle, confidence = its mean inlier ratio.
pub fn by_edges(state: &DocState, cancel: &AtomicBool) -> Result<Skew> {
    let found = find_regions(state, &DetectOptions::default(), cancel)?;
    let best = found.iter().max_by_key(|f| f.area);
    Ok(match best {
        Some(f) => Skew {
            skew_angle: f.rect.angle,
            confidence: f.edge.clamp(0.0, 1.0),
            method: SkewMethod::Edges,
        },
        None => Skew {
            skew_angle: 0.0,
            confidence: 0.0,
            method: SkewMethod::Edges,
        },
    })
}

/// Edge pixels kept for the projection profile: (x, y, strength).
fn edge_pixels(w: &WorkImage) -> Vec<(f32, f32, f32)> {
    let (iw, ih) = (w.width as usize, w.height as usize);
    if iw < 3 || ih < 3 {
        return Vec::new();
    }
    let raw: Vec<f32> = (0..iw * ih)
        .map(|i| if w.alpha[i] >= 0.5 { w.luma(i) } else { 0.0 })
        .collect();
    // A small Gaussian first: the downscaled work image aliases fine periodic structure (text
    // lines) into moiré at other orientations, which Sobel would otherwise pick up.
    let l = blur5(&raw, iw, ih);
    let mut e = vec![0f32; iw * ih];
    for y in 4..ih.saturating_sub(4) {
        for x in 4..iw.saturating_sub(4) {
            let p = |dx: isize, dy: isize| l[(y as isize + dy) as usize * iw + (x as isize + dx) as usize];
            let gx = (p(1, -1) + 2.0 * p(1, 0) + p(1, 1)) - (p(-1, -1) + 2.0 * p(-1, 0) + p(-1, 1));
            let gy = (p(-1, 1) + 2.0 * p(0, 1) + p(1, 1)) - (p(-1, -1) + 2.0 * p(0, -1) + p(1, -1));
            e[y * iw + x] = gx.abs() + gy.abs();
        }
    }
    // Keep the strongest 10%.
    let mut sorted: Vec<f32> = e.iter().copied().filter(|v| *v > 0.0).collect();
    if sorted.is_empty() {
        return Vec::new();
    }
    let k = ((sorted.len() as f64 * 0.9) as usize).min(sorted.len() - 1);
    let cut = *sorted.select_nth_unstable_by(k, |a, b| a.total_cmp(b)).1;
    // Each pixel is an area, not a point: a fixed pseudo-random offset within the pixel keeps the
    // pixel grid from aliasing with the 1 px profile bins (which otherwise makes 0° and angles with
    // simple slopes such as tan φ = 1/19 look sharply "aligned" even for structureless images).
    (0..iw * ih)
        .filter(|&i| e[i] >= cut && e[i] > 0.0)
        .map(|i| {
            let h = mix(i as u64);
            let jx = (h & 0xFFFF) as f32 / 65536.0 - 0.5;
            let jy = ((h >> 16) & 0xFFFF) as f32 / 65536.0 - 0.5;
            ((i % iw) as f32 + 0.5 + jx, (i / iw) as f32 + 0.5 + jy, e[i])
        })
        .collect()
}

/// Separable [1 4 6 4 1] / 16 blur with clamped edges.
fn blur5(src: &[f32], w: usize, h: usize) -> Vec<f32> {
    const K: [f32; 5] = [1.0 / 16.0, 4.0 / 16.0, 6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];
    let mut tmp = vec![0f32; src.len()];
    for y in 0..h {
        for x in 0..w {
            tmp[y * w + x] = (0..5)
                .map(|k| K[k] * src[y * w + (x + k).saturating_sub(2).min(w - 1)])
                .sum();
        }
    }
    let mut out = vec![0f32; src.len()];
    for y in 0..h {
        for x in 0..w {
            out[y * w + x] = (0..5)
                .map(|k| K[k] * tmp[(y + k).saturating_sub(2).min(h - 1) * w + x])
                .sum();
        }
    }
    out
}

fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// S(φ) = max over rows/columns of Σ (P[k+1] − P[k])².
fn score(px: &[(f32, f32, f32)], phi: f64, diag: f64) -> f64 {
    let (s, c) = (phi.to_radians().sin(), phi.to_radians().cos());
    let n = (2.0 * diag) as usize + 3;
    let mut rows = vec![0f64; n];
    let mut cols = vec![0f64; n];
    for &(x, y, e) in px {
        let (x, y) = (x as f64, y as f64);
        let yr = -x * s + y * c + diag;
        let xr = x * c + y * s + diag;
        // Linear splatting into the two nearest bins.
        for (p, v) in [(&mut rows, yr), (&mut cols, xr)] {
            let v = v.clamp(0.0, (n - 2) as f64);
            let k = v.floor() as usize;
            let f = v - k as f64;
            p[k] += e as f64 * (1.0 - f);
            p[k + 1] += e as f64 * f;
        }
    }
    let sharp = |p: &[f64]| p.windows(2).map(|w| (w[1] - w[0]) * (w[1] - w[0])).sum::<f64>();
    sharp(&rows).max(sharp(&cols))
}

/// §3.2: projection profiles over a coarse-to-fine angle search.
pub fn by_content(state: &DocState, cancel: &AtomicBool) -> Result<Skew> {
    let w = WorkImage::render(state, false, cancel)?;
    Ok(content_on(&w))
}

pub fn content_on(w: &WorkImage) -> Skew {
    let px = edge_pixels(w);
    let none = Skew {
        skew_angle: 0.0,
        confidence: 0.0,
        method: SkewMethod::Content,
    };
    if px.is_empty() {
        return none;
    }
    let diag = ((w.width as f64).powi(2) + (w.height as f64).powi(2)).sqrt();
    let search = |lo: f64, hi: f64, step: f64| -> (f64, f64, Vec<f64>) {
        let n = ((hi - lo) / step).round() as i64;
        let mut all = Vec::new();
        let (mut best, mut best_s) = (lo, f64::MIN);
        for i in 0..=n {
            let phi = lo + step * i as f64;
            let sc = score(&px, phi, diag);
            all.push(sc);
            if sc > best_s {
                best_s = sc;
                best = phi;
            }
        }
        (best, best_s, all)
    };
    // The true peak is only ~0.2° wide for text lines across the page, so the coarse step must be
    // finer than that or it can step over the peak and settle on a side lobe (spec 03 §3.2).
    let (b0, _, mut coarse) = search(-15.0, 15.0, 0.1);
    let (b2, s_best, _) = search(b0 - 0.1, b0 + 0.1, 0.01);
    let mid = coarse.len() / 2;
    let s_med = *coarse.select_nth_unstable_by(mid, |a, b| a.total_cmp(b)).1;
    let confidence = if s_med > 0.0 {
        ((s_best / s_med - 1.0) / 25.0).clamp(0.0, 1.0)
    } else {
        0.0
    };
    // Round away float noise from the 0.01° grid.
    let skew_angle = (b2 * 100.0).round() / 100.0;
    Skew {
        skew_angle,
        confidence,
        method: SkewMethod::Content,
    }
}

/// §3.3: both, the more confident wins (ties go to edges).
pub fn estimate(state: &DocState, method: SkewMethod, cancel: &AtomicBool) -> Result<Skew> {
    match method {
        SkewMethod::Edges => by_edges(state, cancel),
        SkewMethod::Content => by_content(state, cancel),
        SkewMethod::Auto => {
            let e = by_edges(state, cancel)?;
            let c = by_content(state, cancel)?;
            Ok(if c.confidence > e.confidence { c } else { e })
        }
    }
}
