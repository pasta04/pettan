//! Scan-region detection, skew estimation, auto trim and auto adjust (spec 03).

pub mod auto;
pub mod skew;

use crate::command::Background;
use crate::error::Result;
use crate::geom::{Affine, Point, Rect, RotRect};
use crate::image::Image;
use crate::model::{DocState, LayerKind, Region};
use crate::render::adjust::luma;
use crate::render::{self, OutFormat, Quality, RenderRequest};
use std::sync::atomic::AtomicBool;

/// Downscaled render used for statistics (spec 03 §1).
pub struct WorkImage {
    /// Encoded values 0..1.
    pub rgb: Vec<[f32; 3]>,
    pub alpha: Vec<f32>,
    pub width: u32,
    pub height: u32,
    /// Work px per canvas px.
    pub scale: f64,
}

impl WorkImage {
    /// Renders `state` at `min(1, 1000 / long side)` with Preview quality.
    pub fn render(state: &DocState, adjustments: bool, cancel: &AtomicBool) -> Result<WorkImage> {
        let (cw, ch) = (state.frame.size.width, state.frame.size.height);
        let scale = (1000.0 / cw.max(ch)).min(1.0);
        let req = RenderRequest {
            region: Rect::new(0.0, 0.0, cw, ch),
            scale,
            quality: Quality::Preview,
            adjustments,
            out: OutFormat::Rgba8,
        };
        let img = render::render(state, &req, cancel)?;
        Ok(WorkImage::from_rgba8(&img, scale))
    }

    pub fn from_rgba8(img: &Image, scale: f64) -> WorkImage {
        let n = img.pixel_count();
        let mut rgb = Vec::with_capacity(n);
        let mut alpha = Vec::with_capacity(n);
        for p in img.data().as_chunks::<4>().0 {
            rgb.push([p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]);
            alpha.push(p[3] as f32 / 255.0);
        }
        WorkImage {
            rgb,
            alpha,
            width: img.width,
            height: img.height,
            scale,
        }
    }

    pub fn luma(&self, i: usize) -> f32 {
        let [r, g, b] = self.rgb[i];
        luma(r, g, b)
    }
}

/// Full-resolution luminance of the composite without adjustments (spec 03 §1).
pub struct CanvasSampler<'a> {
    canvas_w: f64,
    canvas_h: f64,
    /// (image, canvas → layer pixel, opacity), bottom to top.
    layers: Vec<(&'a Image, Affine, f32)>,
}

impl<'a> CanvasSampler<'a> {
    pub fn new(state: &'a DocState) -> CanvasSampler<'a> {
        let c2b = state.frame.canvas_to_base();
        let layers = state
            .layers
            .iter()
            .filter(|l| l.visible && l.opacity > 0.0)
            .filter_map(|l| match &l.kind {
                LayerKind::Image {
                    pixels, transform, ..
                } => {
                    let l2b = transform.layer_to_base(pixels.width as f64, pixels.height as f64);
                    let b2l = l2b.invert()?;
                    Some((pixels.as_ref(), c2b.then(&b2l), l.opacity))
                }
                LayerKind::Adjustment { .. } => None,
            })
            .collect();
        CanvasSampler {
            canvas_w: state.frame.size.width,
            canvas_h: state.frame.size.height,
            layers,
        }
    }

    /// Bilinear straight RGBA at layer point `q` (pixel centres at +0.5); None outside the image.
    fn sample(img: &Image, q: Point) -> Option<[f32; 4]> {
        let (w, h) = (img.width as f64, img.height as f64);
        if q.x < 0.0 || q.y < 0.0 || q.x > w || q.y > h {
            return None;
        }
        let fx = (q.x - 0.5).clamp(0.0, w - 1.0);
        let fy = (q.y - 0.5).clamp(0.0, h - 1.0);
        let (x0, y0) = (fx.floor() as u32, fy.floor() as u32);
        let (x1, y1) = ((x0 + 1).min(img.width - 1), (y0 + 1).min(img.height - 1));
        let (tx, ty) = ((fx - x0 as f64) as f32, (fy - y0 as f64) as f32);
        let p = |x, y| img.rgba_f32(x, y);
        let (a, b, c, d) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
        Some(std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * tx;
            let bot = c[i] + (d[i] - c[i]) * tx;
            top + (bot - top) * ty
        }))
    }

    /// Luminance Y (0..1) at canvas point `p`; None outside the canvas or every image.
    pub fn luma(&self, p: Point) -> Option<f32> {
        if p.x < 0.0 || p.y < 0.0 || p.x > self.canvas_w || p.y > self.canvas_h {
            return None;
        }
        if let [(img, m, _)] = self.layers.as_slice() {
            let [r, g, b, _] = Self::sample(img, m.apply(p))?;
            return Some(luma(r, g, b));
        }
        // Normal "over" compositing of straight colours, bottom to top.
        let mut acc = [0f32; 3];
        let mut acc_a = 0f32;
        let mut hit = false;
        for (img, m, op) in &self.layers {
            if let Some([r, g, b, a]) = Self::sample(img, m.apply(p)) {
                hit = true;
                let a = a * op;
                let out_a = a + acc_a * (1.0 - a);
                if out_a > 0.0 {
                    for (c, v) in acc.iter_mut().zip([r, g, b]) {
                        *c = (v * a + *c * acc_a * (1.0 - a)) / out_a;
                    }
                }
                acc_a = out_a;
            }
        }
        hit.then(|| luma(acc[0], acc[1], acc[2]))
    }
}

// ---- Shared mask steps (spec 03 §2 steps 1–3) ----

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackgroundEstimate {
    pub light: bool,
    pub rgb: [f32; 3],
}

fn median(v: &mut [f32]) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let mid = v.len() / 2;
    *v.select_nth_unstable_by(mid, |a, b| a.total_cmp(b)).1
}

/// Step 1: background colour from the border band.
pub fn estimate_background(w: &WorkImage, mode: Background) -> BackgroundEstimate {
    let (iw, ih) = (w.width as usize, w.height as usize);
    let band = (0.02 * iw.min(ih) as f64).round().max(4.0) as usize;
    let mut idx = Vec::new();
    for y in 0..ih {
        for x in 0..iw {
            let border = x < band || y < band || x + band >= iw || y + band >= ih;
            let i = y * iw + x;
            if border && w.alpha[i] >= 0.5 {
                idx.push(i);
            }
        }
    }
    let mut lumas: Vec<f32> = idx.iter().map(|&i| w.luma(i)).collect();
    let lm = median(&mut lumas.clone());
    let light = match mode {
        Background::Light => true,
        Background::Dark => false,
        Background::Auto => idx.is_empty() || lm >= 0.5,
    };
    if idx.is_empty() {
        return BackgroundEstimate {
            light,
            rgb: if light { [1.0; 3] } else { [0.0; 3] },
        };
    }
    // The background half of the band: brighter half on a light lid, darker half on a dark one.
    let cut = median(&mut lumas);
    let side: Vec<usize> = idx
        .into_iter()
        .filter(|&i| if light { w.luma(i) >= cut } else { w.luma(i) <= cut })
        .collect();
    let rgb = std::array::from_fn(|c| median(&mut side.iter().map(|&i| w.rgb[i][c]).collect::<Vec<_>>()));
    BackgroundEstimate { light, rgb }
}

/// Otsu's threshold on a 256-bin histogram of values in 0..1; returns the upper edge of the low class.
pub fn otsu(values: impl Iterator<Item = f32>) -> f32 {
    let mut hist = [0u64; 256];
    for v in values {
        hist[((v.clamp(0.0, 1.0) * 255.0).round()) as usize] += 1;
    }
    otsu_hist(&hist) as f32 / 255.0
}

/// Index k maximising the between-class variance of classes [0..=k] and [k+1..].
pub fn otsu_hist(hist: &[u64; 256]) -> usize {
    let total: u64 = hist.iter().sum();
    let sum: f64 = hist.iter().enumerate().map(|(i, &c)| i as f64 * c as f64).sum();
    let (mut w0, mut sum0) = (0f64, 0f64);
    let (mut best, mut best_k) = (-1.0, 0);
    for (k, &c) in hist.iter().enumerate().take(255) {
        w0 += c as f64;
        sum0 += k as f64 * c as f64;
        let w1 = total as f64 - w0;
        if w0 == 0.0 || w1 == 0.0 {
            continue;
        }
        let (m0, m1) = (sum0 / w0, (sum - sum0) / w1);
        let between = w0 * w1 * (m0 - m1) * (m0 - m1);
        if between > best {
            best = between;
            best_k = k;
        }
    }
    best_k
}

/// Binary mask of a work image.
pub struct Mask {
    pub w: usize,
    pub h: usize,
    pub px: Vec<bool>,
}

fn box_blur3(src: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0f32; src.len()];
    for y in 0..h {
        for x in 0..w {
            let (mut s, mut n) = (0f32, 0f32);
            for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    s += src[yy * w + xx];
                    n += 1.0;
                }
            }
            out[y * w + x] = s / n;
        }
    }
    out
}

/// Separable square max (dilate = true) or min filter of radius r.
fn morph(m: &Mask, r: usize, dilate: bool) -> Mask {
    let (w, h) = (m.w, m.h);
    let pick = |a: bool, b: bool| if dilate { a || b } else { a && b };
    let mut tmp = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut v = !dilate;
            for xx in x.saturating_sub(r)..=(x + r).min(w - 1) {
                v = pick(v, m.px[y * w + xx]);
            }
            tmp[y * w + x] = v;
        }
    }
    let mut out = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut v = !dilate;
            for yy in y.saturating_sub(r)..=(y + r).min(h - 1) {
                v = pick(v, tmp[yy * w + x]);
            }
            out[y * w + x] = v;
        }
    }
    Mask { w, h, px: out }
}

fn fill_holes(m: &mut Mask) {
    let (w, h) = (m.w, m.h);
    let mut reached = vec![false; w * h];
    let mut stack = Vec::new();
    for x in 0..w {
        stack.push(x);
        stack.push((h - 1) * w + x);
    }
    for y in 0..h {
        stack.push(y * w);
        stack.push(y * w + w - 1);
    }
    while let Some(i) = stack.pop() {
        if reached[i] || m.px[i] {
            continue;
        }
        reached[i] = true;
        let (x, y) = (i % w, i / w);
        if x > 0 {
            stack.push(i - 1);
        }
        if x + 1 < w {
            stack.push(i + 1);
        }
        if y > 0 {
            stack.push(i - w);
        }
        if y + 1 < h {
            stack.push(i + w);
        }
    }
    for (p, r) in m.px.iter_mut().zip(&reached) {
        *p = !*r;
    }
}

/// Steps 1–3: background estimate and the cleaned-up foreground mask.
pub fn foreground_mask(w: &WorkImage, mode: Background) -> (BackgroundEstimate, Mask) {
    let bg = estimate_background(w, mode);
    let (iw, ih) = (w.width as usize, w.height as usize);
    let d: Vec<f32> = w
        .rgb
        .iter()
        .zip(&w.alpha)
        .map(|(p, &a)| {
            if a < 0.5 {
                0.0
            } else {
                (0..3).map(|c| (p[c] - bg.rgb[c]).abs()).fold(0.0, f32::max)
            }
        })
        .collect();
    let d = box_blur3(&d, iw, ih);
    let t = otsu(d.iter().copied()).clamp(0.03, 0.5);
    let mask = Mask {
        w: iw,
        h: ih,
        px: d.iter().map(|&v| v > t).collect(),
    };
    let long = iw.max(ih) as f64;
    let rc = ((0.006 * long).round() as usize).max(2);
    let ro = ((0.003 * long).round() as usize).max(1);
    let closed = morph(&morph(&mask, rc, true), rc, false);
    let mut opened = morph(&morph(&closed, ro, false), ro, true);
    fill_holes(&mut opened);
    (bg, opened)
}

// ---- Components and rectangles (steps 4–5) ----

#[derive(Debug, Clone)]
struct Component {
    area: usize,
    /// Per row: (y, min x, max x).
    rows: Vec<(usize, usize, usize)>,
    bbox: (usize, usize, usize, usize),
}

fn components(m: &Mask, min_area: f64, max_regions: usize) -> Vec<Component> {
    let (w, h) = (m.w, m.h);
    let mut label = vec![0u32; w * h];
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for start in 0..w * h {
        if !m.px[start] || label[start] != 0 {
            continue;
        }
        let id = out.len() as u32 + 1;
        label[start] = id;
        stack.push(start);
        let mut rows: std::collections::BTreeMap<usize, (usize, usize)> = Default::default();
        let mut area = 0;
        while let Some(i) = stack.pop() {
            area += 1;
            let (x, y) = (i % w, i / w);
            let e = rows.entry(y).or_insert((x, x));
            e.0 = e.0.min(x);
            e.1 = e.1.max(x);
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if m.px[j] && label[j] == 0 {
                        label[j] = id;
                        stack.push(j);
                    }
                }
            }
        }
        let rows: Vec<_> = rows.into_iter().map(|(y, (a, b))| (y, a, b)).collect();
        let x0 = rows.iter().map(|r| r.1).min().unwrap_or(0);
        let x1 = rows.iter().map(|r| r.2).max().unwrap_or(0);
        let (y0, y1) = (rows.first().map_or(0, |r| r.0), rows.last().map_or(0, |r| r.0));
        out.push(Component {
            area,
            rows,
            bbox: (x0, y0, x1, y1),
        });
    }
    out.retain(|c| {
        let (x0, y0, x1, y1) = c.bbox;
        let short = (x1 - x0 + 1).min(y1 - y0 + 1);
        c.area as f64 >= min_area && short >= 12
    });
    out.sort_by_key(|c| std::cmp::Reverse(c.area));
    out.truncate(max_regions);
    out
}

fn cross(o: Point, a: Point, b: Point) -> f64 {
    (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x)
}

/// Andrew's monotone chain.
pub fn convex_hull(mut pts: Vec<Point>) -> Vec<Point> {
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    pts.dedup();
    if pts.len() < 3 {
        return pts;
    }
    let mut lower: Vec<Point> = Vec::new();
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<Point> = Vec::new();
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// Minimum-area enclosing rectangle over hull edge directions, normalised.
pub fn min_area_rect(hull: &[Point]) -> RotRect {
    let mut best: Option<(f64, RotRect)> = None;
    let n = hull.len();
    for i in 0..n {
        let d = hull[(i + 1) % n] - hull[i];
        let len = (d.x * d.x + d.y * d.y).sqrt();
        if len == 0.0 {
            continue;
        }
        let u = Point::new(d.x / len, d.y / len);
        let v = Point::new(-u.y, u.x);
        let (mut u0, mut u1, mut v0, mut v1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
        for p in hull {
            let (a, b) = (p.x * u.x + p.y * u.y, p.x * v.x + p.y * v.y);
            u0 = u0.min(a);
            u1 = u1.max(a);
            v0 = v0.min(b);
            v1 = v1.max(b);
        }
        let area = (u1 - u0) * (v1 - v0);
        if best.as_ref().is_none_or(|(a, _)| area < *a) {
            let (cu, cv) = ((u0 + u1) / 2.0, (v0 + v1) / 2.0);
            let c = u * cu + v * cv;
            let r = RotRect {
                cx: c.x,
                cy: c.y,
                width: u1 - u0,
                height: v1 - v0,
                angle: u.y.atan2(u.x).to_degrees(),
            };
            best = Some((area, r));
        }
    }
    best.map(|(_, r)| r.normalized()).unwrap_or_default()
}

fn component_rect(c: &Component) -> RotRect {
    // The hull of the row extremes' pixel corners equals the hull of the whole pixel set.
    let mut pts = Vec::with_capacity(c.rows.len() * 4);
    for &(y, x0, x1) in &c.rows {
        let (y, x0, x1) = (y as f64, x0 as f64, x1 as f64 + 1.0);
        pts.extend([
            Point::new(x0, y),
            Point::new(x0, y + 1.0),
            Point::new(x1, y),
            Point::new(x1, y + 1.0),
        ]);
    }
    min_area_rect(&convex_hull(pts))
}

// ---- Step 6: refinement ----

/// Deterministic generator for RANSAC (splitmix64).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Total least squares line through `pts`: (centroid, unit direction).
fn tls(pts: &[Point]) -> (Point, Point) {
    let n = pts.len() as f64;
    let c = pts.iter().fold(Point::new(0.0, 0.0), |a, p| a + *p) * (1.0 / n);
    let (mut sxx, mut sxy, mut syy) = (0.0, 0.0, 0.0);
    for p in pts {
        let d = *p - c;
        sxx += d.x * d.x;
        sxy += d.x * d.y;
        syy += d.y * d.y;
    }
    let theta = 0.5 * (2.0 * sxy).atan2(sxx - syy);
    (c, Point::new(theta.cos(), theta.sin()))
}

/// RANSAC (200 rounds, 1 px) then TLS on the inliers. Returns (direction, inliers).
fn robust_line(pts: &[Point], rng: &mut Rng) -> Option<(Point, Vec<Point>)> {
    if pts.len() < 2 {
        return None;
    }
    let mut best: Vec<usize> = Vec::new();
    for _ in 0..200 {
        let i = rng.below(pts.len());
        let j = rng.below(pts.len());
        if i == j {
            continue;
        }
        let d = pts[j] - pts[i];
        let len = (d.x * d.x + d.y * d.y).sqrt();
        if len < 1e-9 {
            continue;
        }
        let nrm = Point::new(-d.y / len, d.x / len);
        let inl: Vec<usize> = (0..pts.len())
            .filter(|&k| {
                let q = pts[k] - pts[i];
                (q.x * nrm.x + q.y * nrm.y).abs() <= 1.0
            })
            .collect();
        if inl.len() > best.len() {
            best = inl;
        }
    }
    if best.len() < 2 {
        return None;
    }
    let inliers: Vec<Point> = best.iter().map(|&k| pts[k]).collect();
    let (_, dir) = tls(&inliers);
    Some((dir, inliers))
}

struct EdgeFit {
    ok: bool,
    rho: f64,
    angle: f64,
    inliers: Vec<Point>,
}

/// Gradients below this (per 0.5 px sample) end a run of the profile (spec 03 §2 step 6.3).
const RUN_EPS: f32 = 0.002;
/// Minimum level change of a step: the lower bound of the step 2 threshold.
const MIN_STEP: f32 = 0.03;
/// A band outside the paper is a shadow only if it is at least this much darker than the background…
const SHADOW_DEPTH: f32 = 0.1;
/// …and the step that closes it is at most this far inside (canvas px, ≈ 0.5 mm at 300 dpi).
const SHADOW_WIDTH: f64 = 6.0;

/// A monotone run of the smoothed profile: gradients `g[a..=b]` of one sign.
#[derive(Debug, Clone, Copy)]
struct Step {
    /// Level before and after the run.
    start: f32,
    end: f32,
    /// Index into `g` of the position chosen within the run.
    peak: usize,
    /// |g| at `peak`.
    slope: f32,
}

/// Index into `g` of the paper's edge on a profile read from outside to inside
/// (spec 03 §2 step 6.3). `sm` is the smoothed profile (`g[j] = sm[j + 1] − sm[j]`) and `bg` the
/// background luminance from step 1. None when the profile is flat.
fn pick_edge(sm: &[f32], g: &[f32], bg: f32) -> Option<usize> {
    let mut steps = Vec::new();
    let mut j = 0;
    while j < g.len() {
        if g[j].abs() < RUN_EPS {
            j += 1;
            continue;
        }
        let (a, rising) = (j, g[j] > 0.0);
        while j < g.len() && g[j].abs() >= RUN_EPS && (g[j] > 0.0) == rising {
            j += 1;
        }
        let b = j - 1;
        let (start, end) = (sm[a], sm[b + 1]);
        if (end - start).abs() < MIN_STEP {
            continue;
        }
        // Within one run, the innermost local peak of at least half its strongest: a drop shadow
        // that runs straight into a darker paper is one run, and the paper's edge is the inner peak.
        let m = g[a..=b].iter().fold(0f32, |acc, v| acc.max(v.abs()));
        let is_peak = |k: usize| {
            let v = g[k].abs();
            v >= 0.5 * m && (k == a || g[k - 1].abs() <= v) && (k == b || g[k + 1].abs() <= v)
        };
        let peak = (a..=b)
            .rev()
            .find(|&k| is_peak(k))
            .expect("the maximum itself qualifies");
        steps.push(Step {
            start,
            end,
            peak,
            slope: g[peak].abs(),
        });
    }
    // The outermost step that leads away from the background level. Steps that return towards it
    // (the far side of a neighbouring document) are not this document's edge.
    let Some(i) = steps
        .iter()
        .position(|s| (s.end - bg).abs() > (s.start - bg).abs())
    else {
        // No clear step (white paper on a white lid): the strongest gradient of either sign.
        return g
            .iter()
            .enumerate()
            .filter(|(_, v)| v.abs() > 0.0)
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .map(|(k, _)| k);
    };
    let s1 = steps[i];
    // A drop shadow: a narrow band clearly darker than the background, closed by a step at least
    // half as steep (the paper's edge is sharper than the shadow's soft outer side). Anything
    // else, such as a light margin before a dark printed frame, is the paper itself.
    if let Some(s2) = steps.get(i + 1) {
        let shadow = s1.end < s1.start
            && bg - s1.end >= SHADOW_DEPTH
            && 0.5 * (s2.peak - s1.peak) as f64 <= SHADOW_WIDTH
            && s2.slope >= 0.5 * s1.slope;
        if shadow {
            return Some(s2.peak);
        }
    }
    Some(s1.peak)
}

/// Edge points along one side (spec 03 §2 step 6.1–6.3).
fn edge_points(
    sampler: &CanvasSampler,
    mid: Point,
    dir: Point,
    outward: Point,
    len: f64,
    reach: f64,
    bg: f32,
) -> (usize, Vec<Point>) {
    let n = ((len / 8.0).round() as usize).clamp(16, 96);
    let steps = (2.0 * reach / 0.5).round() as usize;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = -0.4 * len + 0.8 * len * i as f64 / (n - 1) as f64;
        let q = mid + dir * t;
        // Sample from outside (s = +reach) to inside (s = −reach).
        let mut vals = Vec::with_capacity(steps + 1);
        for j in 0..=steps {
            let s = reach - 0.5 * j as f64;
            match sampler.luma(q + outward * s) {
                Some(v) => vals.push(v),
                None => break,
            }
        }
        if vals.len() != steps + 1 || vals.len() < 6 {
            continue;
        }
        let sm: Vec<f32> = vals.windows(3).map(|w| (w[0] + w[1] + w[2]) / 3.0).collect();
        let g: Vec<f32> = sm.windows(2).map(|w| w[1] - w[0]).collect();
        let Some(k) = pick_edge(&sm, &g, bg) else {
            continue;
        };
        let delta = if k > 0 && k + 1 < g.len() {
            let (a, b, c) = (g[k - 1].abs() as f64, g[k].abs() as f64, g[k + 1].abs() as f64);
            let den = a - 2.0 * b + c;
            if den.abs() > 1e-12 {
                ((a - c) / (2.0 * den)).clamp(-1.0, 1.0)
            } else {
                0.0
            }
        } else {
            0.0
        };
        // g[k] lies between smoothed samples k and k+1, centred on raw sample k + 1.5.
        let s = reach - 0.5 * (k as f64 + delta + 1.5);
        out.push(q + outward * s);
    }
    (n, out)
}

/// Refines a canvas-space rectangle on full-resolution pixels. Returns (rect, mean ρ).
fn refine(sampler: &CanvasSampler, init: RotRect, scale: f64, bg: f32, rng: &mut Rng) -> (RotRect, f64) {
    let reach = 3.0 / scale + 4.0;
    let (s, c) = crate::geom::sin_cos_deg(init.angle);
    let (u, v) = (Point::new(c, s), Point::new(-s, c));
    let ctr = init.center();
    let (hw, hh) = (init.width / 2.0, init.height / 2.0);
    // top, right, bottom, left: (mid, direction, outward normal, length, horizontal?)
    let sides = [
        (ctr - v * hh, u, v * -1.0, init.width, true),
        (ctr + u * hw, v, u, init.height, false),
        (ctr + v * hh, u, v, init.width, true),
        (ctr - u * hw, v, u * -1.0, init.height, false),
    ];
    let mut fits = Vec::new();
    for (mid, dir, out, len, horizontal) in sides {
        let (n, pts) = edge_points(sampler, mid, dir, out, len, reach, bg);
        let fit = robust_line(&pts, rng).map(|(d, inl)| {
            let mut a = d.y.atan2(d.x).to_degrees();
            if !horizontal {
                a -= 90.0;
            }
            // Bring within ±90° of the initial angle (lines have no direction).
            while a - init.angle > 90.0 {
                a -= 180.0;
            }
            while a - init.angle < -90.0 {
                a += 180.0;
            }
            (a, inl)
        });
        let e = match fit {
            Some((a, inl)) => {
                let rho = inl.len() as f64 / n as f64;
                let ok = rho >= 0.4 && inl.len() >= 8 && (a - init.angle).abs() <= 5.0;
                EdgeFit {
                    ok,
                    rho,
                    angle: a,
                    inliers: inl,
                }
            }
            None => EdgeFit {
                ok: false,
                rho: 0.0,
                angle: init.angle,
                inliers: Vec::new(),
            },
        };
        fits.push(e);
    }
    let mean_rho = fits.iter().map(|f| if f.ok { f.rho } else { 0.0 }).sum::<f64>() / 4.0;
    if !fits.iter().any(|f| f.ok) {
        return (init, mean_rho);
    }
    // Weighted median of the angles (weights = inlier counts).
    let mut aw: Vec<(f64, f64)> = fits
        .iter()
        .filter(|f| f.ok)
        .map(|f| (f.angle, f.inliers.len() as f64))
        .collect();
    aw.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total: f64 = aw.iter().map(|x| x.1).sum();
    let mut accw = 0.0;
    let mut theta = aw[0].0;
    for (a, w) in &aw {
        accw += w;
        if accw >= total / 2.0 {
            theta = *a;
            break;
        }
    }
    let (s, c) = crate::geom::sin_cos_deg(theta);
    let (u2, v2) = (Point::new(c, s), Point::new(-s, c));
    let dot = |p: Point, a: Point| p.x * a.x + p.y * a.y;
    let pos = |i: usize, axis: Point, fallback: Point| -> f64 {
        let f = &fits[i];
        if f.ok {
            let mut proj: Vec<f32> = f.inliers.iter().map(|p| dot(*p, axis) as f32).collect();
            median(&mut proj) as f64
        } else {
            dot(fallback, axis)
        }
    };
    let top = pos(0, v2, sides[0].0);
    let right = pos(1, u2, sides[1].0);
    let bottom = pos(2, v2, sides[2].0);
    let left = pos(3, u2, sides[3].0);
    let center = u2 * ((left + right) / 2.0) + v2 * ((top + bottom) / 2.0);
    let r = RotRect {
        cx: center.x,
        cy: center.y,
        width: right - left,
        height: bottom - top,
        angle: theta,
    };
    (r.normalized(), mean_rho)
}

/// Options for `detect_regions`.
#[derive(Debug, Clone, Copy)]
pub struct DetectOptions {
    pub background: Background,
    pub min_area_ratio: f64,
    pub max_regions: usize,
}

impl Default for DetectOptions {
    fn default() -> Self {
        DetectOptions {
            background: Background::Auto,
            min_area_ratio: 0.005,
            max_regions: 32,
        }
    }
}

/// A region before ordering, with the extra values `estimate_skew(edges)` needs.
#[derive(Debug, Clone, Copy)]
pub struct Found {
    pub rect: RotRect,
    pub confidence: f32,
    /// Mean inlier ratio of the four sides.
    pub edge: f64,
    /// Component area in work px (for picking the largest).
    pub area: usize,
}

/// Steps 1–7 without ordering.
pub fn find_regions(state: &DocState, opts: &DetectOptions, cancel: &AtomicBool) -> Result<Vec<Found>> {
    let work = WorkImage::render(state, false, cancel)?;
    let (bg, mask) = foreground_mask(&work, opts.background);
    let min_area = opts.min_area_ratio * mask.w as f64 * mask.h as f64;
    let comps = components(&mask, min_area, opts.max_regions);
    let sampler = CanvasSampler::new(state);
    let (cw, ch) = (state.frame.size.width, state.frame.size.height);
    let mut rng = Rng(0x5EED_1234);
    let mut out = Vec::new();
    for comp in &comps {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(crate::error::Error::cancelled());
        }
        let wr = component_rect(comp);
        let fill = comp.area as f64 / (wr.width * wr.height).max(1.0);
        let s = work.scale;
        let init = RotRect {
            cx: wr.cx / s,
            cy: wr.cy / s,
            width: wr.width / s,
            height: wr.height / s,
            angle: wr.angle,
        };
        let (rect, edge) = refine(&sampler, init, s, luma(bg.rgb[0], bg.rgb[1], bg.rgb[2]), &mut rng);
        let mut conf = (0.5 * edge + 0.5 * ((fill - 0.5) / 0.4).clamp(0.0, 1.0)).clamp(0.0, 1.0);
        let outside = rect
            .corners()
            .iter()
            .any(|p| p.x < -2.0 || p.y < -2.0 || p.x > cw + 2.0 || p.y > ch + 2.0);
        if outside {
            conf *= 0.7;
        }
        out.push(Found {
            rect,
            confidence: conf as f32,
            edge,
            area: comp.area,
        });
    }
    Ok(out)
}

/// Reading order and 1-based indices (step 7).
pub fn order(found: &[Found]) -> Vec<Region> {
    let mut items: Vec<&Found> = found.iter().collect();
    items.sort_by(|a, b| a.rect.cy.total_cmp(&b.rect.cy));
    let mut rows: Vec<Vec<&Found>> = Vec::new();
    for f in items {
        match rows.last_mut() {
            Some(row) if (f.rect.cy - row[0].rect.cy).abs() <= 0.5 * row[0].rect.height => row.push(f),
            _ => rows.push(vec![f]),
        }
    }
    let mut out = Vec::new();
    for mut row in rows {
        row.sort_by(|a, b| a.rect.cx.total_cmp(&b.rect.cx));
        for f in row {
            out.push(Region {
                index: out.len() as u32 + 1,
                rect: f.rect,
                confidence: f.confidence,
            });
        }
    }
    out
}

pub fn detect_regions(state: &DocState, opts: &DetectOptions, cancel: &AtomicBool) -> Result<Vec<Region>> {
    Ok(order(&find_regions(state, opts, cancel)?))
}

#[cfg(test)]
mod tests;
