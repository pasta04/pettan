//! Layer blending (spec 02 §3.2). Inputs and output are premultiplied.

use crate::model::BlendMode;

#[inline]
fn mix(mode: BlendMode, cb: f32, cs: f32) -> f32 {
    match mode {
        BlendMode::Normal => cs,
        BlendMode::Multiply => cb * cs,
        BlendMode::Screen => cb + cs - cb * cs,
        BlendMode::Overlay => {
            if cb <= 0.5 {
                2.0 * cb * cs
            } else {
                1.0 - 2.0 * (1.0 - cb) * (1.0 - cs)
            }
        }
        BlendMode::Darken => cb.min(cs),
        BlendMode::Lighten => cb.max(cs),
        BlendMode::Difference => (cb - cs).abs(),
    }
}

/// Composites `src` over `acc` with `mode` and layer `opacity`.
#[inline]
pub fn blend_pixel(acc: [f32; 4], src: [f32; 4], mode: BlendMode, opacity: f32) -> [f32; 4] {
    let as_ = (src[3] * opacity).clamp(0.0, 1.0);
    if as_ <= 0.0 {
        return acc;
    }
    let ab = acc[3].clamp(0.0, 1.0);
    let ao = as_ + ab * (1.0 - as_);
    if mode == BlendMode::Normal {
        // Equivalent to the general formula with B = cs: plain "over".
        let k = opacity;
        return [
            src[0] * k + acc[0] * (1.0 - as_),
            src[1] * k + acc[1] * (1.0 - as_),
            src[2] * k + acc[2] * (1.0 - as_),
            ao,
        ];
    }
    let mut out = [0.0, 0.0, 0.0, ao];
    for c in 0..3 {
        let cs = if src[3] > 0.0 {
            (src[c] / src[3]).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cb = if ab > 0.0 {
            (acc[c] / ab).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cm = (1.0 - ab) * cs + ab * mix(mode, cb, cs);
        out[c] = as_ * cm + (1.0 - as_) * ab * cb;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn premul(c: [f32; 3], a: f32) -> [f32; 4] {
        [c[0] * a, c[1] * a, c[2] * a, a]
    }

    #[test]
    fn modes_on_opaque() {
        let b = premul([0.2, 0.6, 1.0], 1.0);
        let s = premul([0.5, 0.5, 0.5], 1.0);
        let r = |m| blend_pixel(b, s, m, 1.0);
        let close = |x: [f32; 4], y: [f32; 4]| x.iter().zip(y.iter()).all(|(a, b)| (a - b).abs() < 1e-6);
        assert!(close(r(BlendMode::Normal), s));
        assert!(close(r(BlendMode::Multiply), [0.1, 0.3, 0.5, 1.0]));
        assert!(close(r(BlendMode::Screen), [0.6, 0.8, 1.0, 1.0]));
        assert!(close(r(BlendMode::Overlay), [0.2, 0.6, 1.0, 1.0]));
        assert!(close(r(BlendMode::Darken), [0.2, 0.5, 0.5, 1.0]));
        assert!(close(r(BlendMode::Lighten), [0.5, 0.6, 1.0, 1.0]));
        assert!(close(r(BlendMode::Difference), [0.3, 0.1, 0.5, 1.0]));
    }

    #[test]
    fn opacity_zero_keeps_below() {
        let b = premul([0.2, 0.6, 1.0], 0.7);
        for m in [BlendMode::Normal, BlendMode::Multiply, BlendMode::Difference] {
            assert_eq!(blend_pixel(b, premul([1.0, 0.0, 0.0], 1.0), m, 0.0), b);
        }
    }

    #[test]
    fn general_formula_matches_normal_fast_path() {
        // With B = cs the general formula reduces to "over"; check a semi-transparent case.
        let b = premul([0.3, 0.4, 0.5], 0.6);
        let s = premul([0.9, 0.1, 0.2], 0.5);
        let fast = blend_pixel(b, s, BlendMode::Normal, 0.8);
        let as_ = 0.5 * 0.8;
        let ab = 0.6;
        let cs = [0.9, 0.1, 0.2];
        let cb = [0.3, 0.4, 0.5];
        for c in 0..3 {
            let cm = (1.0 - ab) * cs[c] + ab * cs[c];
            let expect = as_ * cm + (1.0 - as_) * ab * cb[c];
            assert!((fast[c] - expect).abs() < 1e-6);
        }
        assert!((fast[3] - (as_ + ab * (1.0 - as_))).abs() < 1e-6);
    }
}
