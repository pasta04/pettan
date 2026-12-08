//! `auto_trim` and `auto_adjust` (spec 03 §4–§5).

use super::{foreground_mask, otsu_hist, WorkImage};
use crate::command::{AutoAdjustKind, Background};
use crate::error::{Error, Result};
use crate::geom::Rect;
use crate::model::{Adjustments, Binarize, DocState, LayerId};
use crate::render::adjust::to_linear;
use std::sync::atomic::AtomicBool;

/// §4: the axis-aligned canvas rectangle around everything that is not margin.
pub fn trim_rect(state: &DocState, background: Background, cancel: &AtomicBool) -> Result<Rect> {
    let work = WorkImage::render(state, false, cancel)?;
    let (_, mask) = foreground_mask(&work, background);
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for (i, &on) in mask.px.iter().enumerate() {
        if on {
            let (x, y) = (i % mask.w, i / mask.w);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    if x0 == usize::MAX {
        return Err(Error::invalid("余白以外の内容が見つかりません"));
    }
    let s = work.scale;
    let pad = 1.0 / s;
    let (cw, ch) = (state.frame.size.width, state.frame.size.height);
    let left = (x0 as f64 / s - pad).floor().max(0.0);
    let top = (y0 as f64 / s - pad).floor().max(0.0);
    let right = ((x1 + 1) as f64 / s + pad).ceil().min(cw);
    let bottom = ((y1 + 1) as f64 / s + pad).ceil().min(ch);
    Ok(Rect::new(left, top, right - left, bottom - top))
}

/// Values computed by `auto_adjust`; `None` means "leave unchanged" (spec 01 §8.1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AutoValues {
    Levels(Option<(f32, f32)>),
    WhiteBalance(Option<(f32, f32)>),
    Threshold(f32),
}

impl AutoValues {
    /// Writes only the computed fields into `a`.
    pub fn apply(&self, a: &mut Adjustments) {
        match *self {
            AutoValues::Levels(Some((b, w))) => {
                a.black_point = b;
                a.white_point = w;
            }
            AutoValues::WhiteBalance(Some((t, g))) => {
                a.temperature = t;
                a.tint = g;
            }
            AutoValues::Threshold(t) => {
                a.binarize.enabled = true;
                a.binarize.threshold = t;
            }
            AutoValues::Levels(None) | AutoValues::WhiteBalance(None) => {}
        }
    }
}

/// The composite from the bottom up to `layer`, with `edit` applied to that layer's adjustments.
fn target_composite(
    state: &DocState,
    layer: LayerId,
    edit: impl FnOnce(&mut Adjustments),
) -> Result<DocState> {
    let i = state
        .layer_index(layer)
        .ok_or_else(|| Error::not_found(format!("レイヤー {layer} が見つかりません")))?;
    let mut s = state.clone();
    s.layers.truncate(i + 1);
    edit(s.layers[i].adjust_mut());
    Ok(s)
}

/// Luma of opaque-enough pixels.
fn lumas(w: &WorkImage) -> impl Iterator<Item = (usize, f32)> + '_ {
    (0..w.rgb.len())
        .filter(|&i| w.alpha[i] >= 0.5)
        .map(|i| (i, w.luma(i)))
}

pub fn auto_adjust(
    state: &DocState,
    layer: LayerId,
    kind: AutoAdjustKind,
    cancel: &AtomicBool,
) -> Result<AutoValues> {
    match kind {
        AutoAdjustKind::Levels => {
            let s = target_composite(state, layer, |a| {
                let d = Adjustments::default();
                a.black_point = d.black_point;
                a.white_point = d.white_point;
                a.binarize = Binarize::default();
            })?;
            let w = WorkImage::render(&s, true, cancel)?;
            let mut hist = vec![0u64; 1024];
            for (_, y) in lumas(&w) {
                hist[((y.clamp(0.0, 1.0) * 1023.0).round()) as usize] += 1;
            }
            let total: u64 = hist.iter().sum();
            if total == 0 {
                return Ok(AutoValues::Levels(None));
            }
            let pct = |p: f64| {
                let target = (p * total as f64).ceil().max(1.0) as u64;
                let mut acc = 0;
                for (k, &c) in hist.iter().enumerate() {
                    acc += c;
                    if acc >= target {
                        return k as f32 / 1023.0;
                    }
                }
                1.0
            };
            let (b, wp) = (pct(0.005), pct(0.995));
            Ok(AutoValues::Levels((wp - b >= 0.05).then_some((b, wp))))
        }
        AutoAdjustKind::WhiteBalance => {
            let s = target_composite(state, layer, |a| *a = Adjustments::default())?;
            let w = WorkImage::render(&s, true, cancel)?;
            let mut cand: Vec<(usize, f32)> = lumas(&w).filter(|(_, y)| *y <= 0.98).collect();
            cand.sort_by(|a, b| b.1.total_cmp(&a.1));
            let n = (cand.len() as f64 * 0.05).round() as usize;
            if n < 100 {
                return Ok(AutoValues::WhiteBalance(None));
            }
            let mut sum = [0f64; 3];
            for &(i, _) in &cand[..n] {
                for (c, s) in sum.iter_mut().enumerate() {
                    *s += to_linear(w.rgb[i][c]) as f64;
                }
            }
            let [ar, ag, ab] = sum.map(|v| (v / n as f64).max(1e-6));
            let (gr, gg, gb) = (1.0 / ar, 1.0 / ag, 1.0 / ab);
            let temperature = (100.0 * (gr / gb).log2() / 0.8).clamp(-100.0, 100.0) as f32;
            let tint = (-100.0 * (gg / (gr * gb).sqrt()).log2() / 0.4).clamp(-100.0, 100.0) as f32;
            Ok(AutoValues::WhiteBalance(Some((temperature, tint))))
        }
        AutoAdjustKind::Threshold => {
            let s = target_composite(state, layer, |a| a.binarize.enabled = false)?;
            let w = WorkImage::render(&s, true, cancel)?;
            let mut hist = [0u64; 256];
            for (_, y) in lumas(&w) {
                hist[((y.clamp(0.0, 1.0) * 255.0).round()) as usize] += 1;
            }
            if hist.iter().all(|&c| c == 0) {
                return Err(Error::invalid(
                    "しきい値を求められる画素がありません(対象が透明です)",
                ));
            }
            // Bins 0..=k are the dark class; binarize maps L >= T to white, so T = k + 1.
            Ok(AutoValues::Threshold((otsu_hist(&hist) + 1) as f32))
        }
    }
}
