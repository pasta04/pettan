//! The single renderer used by the view, export, previews and detection (spec 02 §1–§3, §5).
//!
//! Output is split into bands of 128 rows processed in parallel. Each band is computed
//! with padding (for spatial filters) in a premultiplied f32 RGBA buffer.

pub mod adjust;
mod blend;
mod sample;

use crate::error::{Error, Result};
use crate::geom::{Affine, Rect};
use crate::image::{check_dimensions, Image, PixelFormat};
use crate::model::{BlendMode, DocState, LayerKind};
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

pub use blend::blend_pixel;

const BAND_ROWS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    /// Bilinear on the chosen mip.
    Preview,
    /// Catmull-Rom bicubic on the chosen mip.
    Final,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutFormat {
    Rgba8,
    Rgba16,
    /// Premultiplied B, G, R, A bytes for Direct2D (see [`render_bgra`]).
    Bgra8Premul,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderRequest {
    /// Canvas-space area to draw. May extend past the canvas (transparent there).
    pub region: Rect,
    /// Output px per canvas px, 0 < scale ≤ 1.
    pub scale: f64,
    pub quality: Quality,
    /// `false` disables every layer's adjustments and skips adjustment layers.
    pub adjustments: bool,
    pub out: OutFormat,
}

impl RenderRequest {
    /// The whole canvas at full size.
    pub fn full(state: &DocState, quality: Quality, out: OutFormat) -> RenderRequest {
        RenderRequest {
            region: Rect::new(0.0, 0.0, state.frame.size.width, state.frame.size.height),
            scale: 1.0,
            quality,
            adjustments: true,
            out,
        }
    }

    /// Output size `(ceil(w·scale), ceil(h·scale))`, each at least 1.
    pub fn output_size(&self) -> (u32, u32) {
        let f = |v: f64| ((v * self.scale - 1e-9).ceil().max(1.0)) as u32;
        (f(self.region.width), f(self.region.height))
    }
}

/// A band of premultiplied pixels covering output columns `-pad..ow+pad` and rows `y0-pad..y1+pad`.
pub(crate) struct Band {
    pub px: Vec<[f32; 4]>,
    pub w: usize,
    pub pad: usize,
}

/// Renders to an 8- or 16-bit straight-alpha image.
pub fn render(state: &DocState, req: &RenderRequest, cancel: &AtomicBool) -> Result<Image> {
    let (w, h) = req.output_size();
    let (fmt, bps) = match req.out {
        OutFormat::Rgba8 => (PixelFormat::Rgba8, 1usize),
        OutFormat::Rgba16 => (PixelFormat::Rgba16, 2usize),
        OutFormat::Bgra8Premul => return Err(Error::internal("Bgra8Premul は render_bgra を使ってください")),
    };
    let data = render_bytes(state, req, cancel, 4 * bps)?;
    Image::new(w, h, fmt, data)
}

/// Renders premultiplied BGRA bytes; returns `(width, height, bytes)`.
pub fn render_bgra(
    state: &DocState,
    req: &RenderRequest,
    cancel: &AtomicBool,
) -> Result<(u32, u32, Vec<u8>)> {
    let req = RenderRequest {
        out: OutFormat::Bgra8Premul,
        ..*req
    };
    let (w, h) = req.output_size();
    Ok((w, h, render_bytes(state, &req, cancel, 4)?))
}

/// Spec 02 §4 stage 11: small previews of binarised layers are computed at twice the
/// resolution and box-filtered down, so thin strokes survive.
fn needs_supersample(state: &DocState, req: &RenderRequest) -> bool {
    req.quality == Quality::Preview
        && req.adjustments
        && req.scale <= 0.5
        && state
            .layers
            .iter()
            .any(|l| l.visible && l.opacity > 0.0 && l.adjust().binarize.enabled)
}

fn render_bytes(state: &DocState, req: &RenderRequest, cancel: &AtomicBool, bpp: usize) -> Result<Vec<u8>> {
    if !(req.scale > 0.0 && req.scale <= 1.0) || req.region.is_empty() {
        return Err(Error::invalid("描画範囲または倍率が不正です"));
    }
    let (w, h) = req.output_size();
    check_dimensions(w as u64, h as u64)?;
    if needs_supersample(state, req) {
        return render_supersampled(state, req, cancel, w as usize, h as usize, bpp);
    }
    let prepared = prepare_layers(state, req);
    let row = w as usize * bpp;
    let mut out = vec![0u8; row * h as usize];
    out.par_chunks_mut(row * BAND_ROWS)
        .enumerate()
        .try_for_each(|(b, chunk)| {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::cancelled());
            }
            let y0 = b * BAND_ROWS;
            let rows = chunk.len() / row;
            let band = render_band_with(state, req, &prepared, w as usize, y0, rows)?;
            write_band(&band, chunk, w as usize, rows, req.out);
            Ok(())
        })?;
    Ok(out)
}

fn render_supersampled(
    state: &DocState,
    req: &RenderRequest,
    cancel: &AtomicBool,
    w: usize,
    h: usize,
    bpp: usize,
) -> Result<Vec<u8>> {
    let big = RenderRequest {
        scale: req.scale * 2.0,
        out: OutFormat::Rgba16,
        ..*req
    };
    let (bw, bh) = big.output_size();
    let src = render_bytes(state, &big, cancel, 8)?;
    let (bw, bh) = (bw as usize, bh as usize);
    let px = |x: usize, y: usize| -> [f32; 4] {
        let i = (y.min(bh - 1) * bw + x.min(bw - 1)) * 8;
        let v = |c: usize| u16::from_ne_bytes([src[i + 2 * c], src[i + 2 * c + 1]]) as f32 / 65535.0;
        let a = v(3);
        [v(0) * a, v(1) * a, v(2) * a, a]
    };
    let mut out = vec![0u8; w * h * bpp];
    out.par_chunks_mut(w * bpp).enumerate().for_each(|(y, row)| {
        let line: Vec<[f32; 4]> = (0..w)
            .map(|x| {
                let q = [
                    px(2 * x, 2 * y),
                    px(2 * x + 1, 2 * y),
                    px(2 * x, 2 * y + 1),
                    px(2 * x + 1, 2 * y + 1),
                ];
                [0, 1, 2, 3].map(|c| q.iter().map(|p| p[c]).sum::<f32>() / 4.0)
            })
            .collect();
        write_pixels(&line, row, req.out);
    });
    Ok(out)
}

/// Total padding in output px needed by the spatial filters of all visible layers (spec 02 §2).
fn band_padding(state: &DocState, req: &RenderRequest) -> usize {
    if !req.adjustments {
        return 0;
    }
    let sum: f64 = state
        .layers
        .iter()
        .filter(|l| l.visible && l.opacity > 0.0)
        .map(|l| adjust::spatial_radius(l.adjust(), req.scale))
        .sum();
    if sum > 0.0 {
        sum.ceil() as usize + 2
    } else {
        0
    }
}

/// Output pixel → canvas point (pixel centres are at +0.5).
fn output_to_canvas(req: &RenderRequest) -> Affine {
    Affine::scale(1.0 / req.scale, 1.0 / req.scale).then(&Affine::translate(req.region.x, req.region.y))
}

/// Per-layer prepared adjustments (`None` when the layer's adjustments do not apply).
fn prepare_layers(state: &DocState, req: &RenderRequest) -> Vec<Option<adjust::Prepared>> {
    // Build any mip pyramid the bands will need *before* entering the parallel section:
    // `ensure_mips` itself uses rayon inside a `OnceLock`, and initialising it from several
    // rayon workers at once deadlocks (each blocked worker is one the initialiser needs).
    let out_to_base = output_to_canvas(req).then(&state.frame.canvas_to_base());
    for l in &state.layers {
        if let LayerKind::Image {
            pixels, transform, ..
        } = &l.kind
        {
            if !l.visible || pixels.mips_ready() {
                continue;
            }
            let l2b = transform.layer_to_base(pixels.width as f64, pixels.height as f64);
            if let Some(b2l) = l2b.invert() {
                if out_to_base.then(&b2l).det().abs().sqrt() >= 2.0 {
                    pixels.ensure_mips();
                }
            }
        }
    }
    state
        .layers
        .iter()
        .map(|l| {
            (req.adjustments && !l.adjust().is_identity()).then(|| adjust::prepare(l.adjust(), req.scale))
        })
        .collect()
}

#[cfg(test)]
pub(crate) fn render_band(
    state: &DocState,
    req: &RenderRequest,
    ow: usize,
    y0: usize,
    rows: usize,
) -> Result<Band> {
    render_band_with(state, req, &prepare_layers(state, req), ow, y0, rows)
}

pub(crate) fn render_band_with(
    state: &DocState,
    req: &RenderRequest,
    prepared: &[Option<adjust::Prepared>],
    ow: usize,
    y0: usize,
    rows: usize,
) -> Result<Band> {
    let pad = band_padding(state, req);
    let bw = ow + 2 * pad;
    let bh = rows + 2 * pad;
    let mut band = Band {
        px: vec![[0.0; 4]; bw * bh],
        w: bw,
        pad,
    };
    // Band pixel (bx, by) is output pixel (bx - pad, y0 + by - pad).
    let band_to_out = Affine::translate(-(pad as f64), y0 as f64 - pad as f64);
    let to_canvas = band_to_out.then(&output_to_canvas(req));
    let to_base = to_canvas.then(&state.frame.canvas_to_base());

    let mut layer_buf: Vec<[f32; 4]> = Vec::new();
    let mut acc_empty = true;
    for (layer, prep) in state.layers.iter().zip(prepared) {
        if !layer.visible || layer.opacity <= 0.0 {
            continue;
        }
        match &layer.kind {
            LayerKind::Image {
                pixels, transform, ..
            } => {
                let to_layer = transform
                    .layer_to_base(pixels.width as f64, pixels.height as f64)
                    .invert()
                    .ok_or_else(|| Error::internal("レイヤーの変形が退化しています"))?;
                let m = to_base.then(&to_layer);
                if acc_empty && layer.blend == BlendMode::Normal && layer.opacity >= 1.0 {
                    // Normal at full opacity over nothing is the layer itself: skip the blend pass.
                    sample::resample(pixels, &m, req.quality, &mut band.px, bw, bh);
                    if let Some(p) = prep {
                        adjust::apply_prepared(&mut band.px, bw, bh, p);
                    }
                } else {
                    layer_buf.clear();
                    layer_buf.resize(bw * bh, [0.0; 4]);
                    sample::resample(pixels, &m, req.quality, &mut layer_buf, bw, bh);
                    if let Some(p) = prep {
                        adjust::apply_prepared(&mut layer_buf, bw, bh, p);
                    }
                    for (a, s) in band.px.iter_mut().zip(layer_buf.iter()) {
                        *a = blend_pixel(*a, *s, layer.blend, layer.opacity);
                    }
                }
                acc_empty = false;
            }
            LayerKind::Adjustment { .. } => {
                let Some(p) = prep else { continue };
                layer_buf.clear();
                layer_buf.extend_from_slice(&band.px);
                adjust::apply_prepared(&mut layer_buf, bw, bh, p);
                let t = layer.opacity;
                for (a, s) in band.px.iter_mut().zip(layer_buf.iter()) {
                    // Blend mode is ignored for adjustment layers; alpha is kept.
                    for c in 0..3 {
                        a[c] += (s[c] - a[c]) * t;
                    }
                }
            }
        }
    }
    Ok(band)
}

fn write_band(band: &Band, out: &mut [u8], ow: usize, rows: usize, fmt: OutFormat) {
    let bpp = match fmt {
        OutFormat::Rgba16 => 8,
        _ => 4,
    };
    for y in 0..rows {
        let src = &band.px[(y + band.pad) * band.w + band.pad..][..ow];
        write_pixels(src, &mut out[y * ow * bpp..(y + 1) * ow * bpp], fmt);
    }
}

/// Converts premultiplied pixels to the output format.
fn write_pixels(src: &[[f32; 4]], dst: &mut [u8], fmt: OutFormat) {
    for (x, p) in src.iter().enumerate() {
        let a = p[3].clamp(0.0, 1.0);
        match fmt {
            OutFormat::Bgra8Premul => {
                let q = |v: f32| (v.clamp(0.0, a) * 255.0).round() as u8;
                dst[x * 4..x * 4 + 4].copy_from_slice(&[q(p[2]), q(p[1]), q(p[0]), q(a)]);
            }
            OutFormat::Rgba8 => {
                let px = straight(p, a).map(|v| (v * 255.0).round() as u8);
                dst[x * 4..x * 4 + 4].copy_from_slice(&px);
            }
            OutFormat::Rgba16 => {
                let px = straight(p, a).map(|v| (v * 65535.0).round() as u16);
                for (c, v) in px.iter().enumerate() {
                    dst[x * 8 + 2 * c..x * 8 + 2 * c + 2].copy_from_slice(&v.to_ne_bytes());
                }
            }
        }
    }
}

/// Un-premultiplies; fully transparent pixels become (0, 0, 0, 0).
#[inline]
fn straight(p: &[f32; 4], a: f32) -> [f32; 4] {
    if a <= 0.0 {
        return [0.0; 4];
    }
    [
        (p[0] / a).clamp(0.0, 1.0),
        (p[1] / a).clamp(0.0, 1.0),
        (p[2] / a).clamp(0.0, 1.0),
        a,
    ]
}

#[cfg(test)]
mod tests;
