//! Adjustment pipeline (spec 02 §4). Implemented in task T2-3.

use crate::model::Adjustments;

/// Radius in output px of the spatial filters `a` enables at `scale`.
pub fn spatial_radius(_a: &Adjustments, _scale: f64) -> f64 {
    0.0
}

/// Applies `a` in place to a premultiplied band of `w × h` pixels.
pub fn apply(_px: &mut [[f32; 4]], _w: usize, _h: usize, _a: &Adjustments, _scale: f64) {}
