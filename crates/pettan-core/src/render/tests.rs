//! Renderer tests (spec 02 §10).

use super::*;
use crate::geom::{Point, Rect, Size};
use crate::model::{BlendMode, Frame, Layer, LayerTransform};
use std::sync::Arc;

fn no_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

fn pattern(w: u32, h: u32, fmt: PixelFormat, seed: u32) -> Image {
    let n = w as usize * h as usize * fmt.channels();
    let mut x = seed.wrapping_mul(2_654_435_761).max(1);
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x
    };
    if fmt.is_16bit() {
        let mut s: Vec<u16> = (0..n).map(|_| next() as u16).collect();
        if fmt == PixelFormat::Rgba16 {
            for p in s.chunks_mut(4) {
                p[3] = p[3].max(1); // alpha-0 pixels are compared separately
            }
        }
        Image::from_u16(w, h, fmt, &s).unwrap()
    } else {
        let mut d: Vec<u8> = (0..n).map(|_| next() as u8).collect();
        if fmt == PixelFormat::Rgba8 {
            for p in d.chunks_mut(4) {
                p[3] = p[3].max(1);
            }
        }
        Image::new(w, h, fmt, d).unwrap()
    }
}

fn state_of(img: Image) -> DocState {
    DocState::from_image(Arc::new(img), 1)
}

fn render_full(state: &DocState, q: Quality, out: OutFormat) -> Image {
    render(state, &RenderRequest::full(state, q, out), &no_cancel()).unwrap()
}

/// Compares straight-alpha output with a source in the same format (gray expands to RGB).
fn assert_same(src: &Image, out: &Image) {
    assert_eq!((src.width, src.height), (out.width, out.height));
    for y in 0..src.height {
        for x in 0..src.width {
            let o: [u16; 4] = [0, 1, 2, 3].map(|c| out.sample(x, y, c));
            let s: [u16; 4] = if src.format.channels() == 1 {
                let v = src.sample(x, y, 0);
                let max = if src.format.is_16bit() { 65535 } else { 255 };
                [v, v, v, max]
            } else {
                [0, 1, 2, 3].map(|c| src.sample(x, y, c))
            };
            assert_eq!(o, s, "pixel ({x}, {y})");
        }
    }
}

#[test]
fn identity_render_is_bit_exact() {
    for fmt in [
        PixelFormat::Gray8,
        PixelFormat::Gray16,
        PixelFormat::Rgba8,
        PixelFormat::Rgba16,
    ] {
        let img = pattern(301, 157, fmt, 7);
        let out_fmt = if fmt.is_16bit() {
            OutFormat::Rgba16
        } else {
            OutFormat::Rgba8
        };
        for q in [Quality::Final, Quality::Preview] {
            let out = render_full(&state_of(img.clone()), q, out_fmt);
            assert_same(&img, &out);
        }
    }
}

#[test]
fn transparent_pixels_render_as_zero() {
    let img = Image::from_rgba8(2, 1, vec![200, 100, 50, 0, 1, 2, 3, 255]).unwrap();
    let out = render_full(&state_of(img), Quality::Final, OutFormat::Rgba8);
    assert_eq!(out.data(), &[0, 0, 0, 0, 1, 2, 3, 255]);
}

fn rotated_state(img: Image, quarter_turns: i32) -> DocState {
    let mut s = state_of(img);
    for _ in 0..quarter_turns.rem_euclid(4) {
        // rotate(90, expand): angle' = angle − 90, size swaps (spec 01 §5).
        s.frame.angle -= 90.0;
        s.frame.size = Size::new(s.frame.size.height, s.frame.size.width);
    }
    s
}

#[test]
fn quarter_turns_are_permutations() {
    let img = pattern(37, 23, PixelFormat::Rgba8, 3);
    let out = render_full(&rotated_state(img.clone(), 1), Quality::Final, OutFormat::Rgba8);
    assert_eq!((out.width, out.height), (23, 37));
    // Clockwise: output (x, y) shows source (y, H-1-x).
    for y in 0..37 {
        for x in 0..23 {
            let s: [u16; 4] = [0, 1, 2, 3].map(|c| img.sample(y, 22 - x, c));
            let o: [u16; 4] = [0, 1, 2, 3].map(|c| out.sample(x, y, c));
            assert_eq!(o, s);
        }
    }
    let four = render_full(&rotated_state(img.clone(), 4), Quality::Final, OutFormat::Rgba8);
    assert_same(&img, &four);
}

#[test]
fn integer_crop_is_subarray() {
    let img = pattern(64, 48, PixelFormat::Rgba8, 11);
    let mut s = state_of(img.clone());
    // Crop to x 10..40, y 5..25.
    s.frame = Frame {
        center: Point::new(25.0, 15.0),
        size: Size::new(30.0, 20.0),
        angle: 0.0,
        flip_h: false,
    };
    let out = render_full(&s, Quality::Final, OutFormat::Rgba8);
    for y in 0..20 {
        for x in 0..30 {
            for c in 0..4 {
                assert_eq!(out.sample(x, y, c), img.sample(x + 10, y + 5, c));
            }
        }
    }
}

#[test]
fn flip_mirrors() {
    let img = pattern(9, 4, PixelFormat::Gray8, 5);
    let mut s = state_of(img.clone());
    s.frame.flip_h = true;
    let out = render_full(&s, Quality::Final, OutFormat::Rgba8);
    for y in 0..4 {
        for x in 0..9 {
            assert_eq!(out.sample(x, y, 0), img.sample(8 - x, y, 0));
        }
    }
}

#[test]
fn outside_canvas_is_transparent() {
    let img = Image::new(4, 4, PixelFormat::Gray8, vec![200; 16]).unwrap();
    let s = state_of(img);
    let req = RenderRequest {
        region: Rect::new(-4.0, 0.0, 8.0, 4.0),
        scale: 1.0,
        quality: Quality::Final,
        adjustments: true,
        out: OutFormat::Rgba8,
    };
    let out = render(&s, &req, &no_cancel()).unwrap();
    assert_eq!(out.sample(1, 1, 3), 0);
    assert_eq!(out.sample(6, 1, 0), 200);
}

#[test]
fn outside_a_cropped_canvas_shows_layer_pixels() {
    // Spec 02 §1: the renderer does not clip to the frame. Around a 2 × 2 crop of an 8 × 8
    // image, the rest of the image is drawn; beyond the image it is transparent (spec 05 §6.3).
    let img = Image::new(8, 8, PixelFormat::Gray8, vec![200; 64]).unwrap();
    let s = crate::ops::crop_rect(&state_of(img), &Rect::new(3.0, 3.0, 2.0, 2.0)).unwrap();
    let req = RenderRequest {
        region: Rect::new(-5.0, -5.0, 12.0, 12.0),
        scale: 1.0,
        quality: Quality::Final,
        adjustments: true,
        out: OutFormat::Rgba8,
    };
    let out = render(&s, &req, &no_cancel()).unwrap();
    // Output (x, y) is canvas (x − 5, y − 5) = image (x − 2, y − 2).
    assert_eq!([out.sample(2, 2, 0), out.sample(2, 2, 3)], [200, 255]);
    assert_eq!([out.sample(9, 9, 0), out.sample(9, 9, 3)], [200, 255]);
    assert_eq!(out.sample(1, 5, 3), 0);
    assert_eq!(out.sample(10, 5, 3), 0);
}

#[test]
fn rotation_accuracy_on_smooth_texture() {
    // Spec 02 §10: rotate, bake into a new image, rotate back; compare the central area.
    let src = crate::synth_texture_for_tests(240, 180);
    for theta in [3.0, 17.0, 45.0] {
        let mut a = state_of(src.clone());
        a.frame = rotate_expand(&a.frame, theta);
        let baked = render_full(&a, Quality::Final, OutFormat::Rgba8);
        let mut b = state_of(baked);
        b.frame = rotate_expand(&b.frame, -theta);
        let back = render_full(&b, Quality::Final, OutFormat::Rgba8);
        // `back` is larger; its centre aligns with the source centre.
        let ox = (back.width as f64 - 240.0) / 2.0;
        let oy = (back.height as f64 - 180.0) / 2.0;
        let mut sum = 0.0;
        let mut n = 0.0;
        for y in 36..144 {
            for x in 48..192 {
                let bx = (x as f64 + ox).round() as u32;
                let by = (y as f64 + oy).round() as u32;
                for c in 0..3 {
                    sum += (src.sample(x, y, c) as f64 - back.sample(bx, by, c) as f64).abs();
                    n += 1.0;
                }
            }
        }
        assert!(
            (ox.fract()).abs() < 1e-9 && (oy.fract()).abs() < 1e-9,
            "test assumes integral offset"
        );
        let mae = sum / n;
        assert!(mae <= 2.0, "θ = {theta}: mean abs error {mae}");
    }
}

/// `ops::rotate(θ, expand)`, with the canvas grown by one pixel where needed so the size keeps the
/// source's parity: the centre then stays on the pixel grid and the comparison needs no resampling.
fn rotate_expand(f: &Frame, theta: f64) -> Frame {
    let img = Image::new(1, 1, PixelFormat::Gray8, vec![0]).unwrap();
    let mut s = DocState::from_image(Arc::new(img), 1);
    s.frame = *f;
    let mut r = crate::ops::rotate(&s, theta, crate::ops::RotateMode::Expand)
        .unwrap()
        .frame;
    if (r.size.width - f.size.width) % 2.0 != 0.0 {
        r.size.width += 1.0;
    }
    if (r.size.height - f.size.height) % 2.0 != 0.0 {
        r.size.height += 1.0;
    }
    r
}

#[test]
fn layers_blend_with_opacity() {
    let base = Image::new(2, 1, PixelFormat::Gray8, vec![100, 100]).unwrap();
    let top = Image::from_rgba8(2, 1, vec![200, 200, 200, 255, 200, 200, 200, 0]).unwrap();
    let mut s = state_of(base);
    s.layers.push(Layer {
        id: 2,
        name: "top".into(),
        visible: true,
        opacity: 0.5,
        blend: BlendMode::Normal,
        kind: LayerKind::Image {
            pixels: Arc::new(top),
            transform: LayerTransform::default(),
            adjust: Default::default(),
        },
    });
    let out = render_full(&s, Quality::Final, OutFormat::Rgba8);
    assert_eq!(out.sample(0, 0, 0), 150);
    assert_eq!(out.sample(1, 0, 0), 100);
    s.layers[1].visible = false;
    let out = render_full(&s, Quality::Final, OutFormat::Rgba8);
    assert_eq!(out.sample(0, 0, 0), 100);
}

#[test]
fn downscaled_output_size_and_mips() {
    let img = pattern(1000, 600, PixelFormat::Rgba8, 1);
    let s = state_of(img);
    let req = RenderRequest {
        scale: 0.25,
        ..RenderRequest::full(&s, Quality::Preview, OutFormat::Rgba8)
    };
    let out = render(&s, &req, &no_cancel()).unwrap();
    assert_eq!((out.width, out.height), (250, 150));
}

#[test]
fn bgra_premultiplied() {
    let img = Image::from_rgba8(1, 1, vec![255, 128, 0, 128]).unwrap();
    let s = state_of(img);
    let (w, h, d) = render_bgra(
        &s,
        &RenderRequest::full(&s, Quality::Preview, OutFormat::Bgra8Premul),
        &no_cancel(),
    )
    .unwrap();
    assert_eq!((w, h), (1, 1));
    assert_eq!(d, vec![0, 64, 128, 128]);
}

#[test]
fn cancellation() {
    let s = state_of(pattern(64, 300, PixelFormat::Gray8, 2));
    let c = AtomicBool::new(true);
    let e = render(&s, &RenderRequest::full(&s, Quality::Final, OutFormat::Rgba8), &c).unwrap_err();
    assert_eq!(e.code, crate::ErrorCode::Cancelled);
}

#[test]
fn rejects_bad_scale() {
    let s = state_of(pattern(4, 4, PixelFormat::Gray8, 2));
    let req = RenderRequest {
        scale: 1.5,
        ..RenderRequest::full(&s, Quality::Final, OutFormat::Rgba8)
    };
    assert!(render(&s, &req, &no_cancel()).is_err());
}

#[test]
fn band_split_matches_single_band() {
    // Spec 02 §10: spatial filters across band boundaries give the same result as one band.
    use crate::model::{Adjustments, BinarizeMethod};
    let img = crate::synth_texture_for_tests(97, 300);
    let mut s = state_of(img);
    let mut adj = Adjustments {
        denoise: 60.0,
        sharpen: 80.0,
        contrast: 20.0,
        ..Default::default()
    };
    adj.binarize.enabled = true;
    adj.binarize.method = BinarizeMethod::Adaptive;
    adj.binarize.radius = 6.0;
    adj.binarize.softness = 50.0;
    if let LayerKind::Image { adjust, .. } = &mut s.layers[0].kind {
        *adjust = adj.clone();
    }
    // An adjustment layer on top chains another spatial filter.
    s.layers.push(Layer {
        id: 2,
        name: "adj".into(),
        visible: true,
        opacity: 0.7,
        blend: BlendMode::Normal,
        kind: LayerKind::Adjustment {
            adjust: Adjustments {
                sharpen: 50.0,
                ..Default::default()
            },
        },
    });
    let req = RenderRequest::full(&s, Quality::Final, OutFormat::Rgba16);
    let split = render(&s, &req, &no_cancel()).unwrap();
    let (w, h) = req.output_size();
    let single = render_band(&s, &req, w as usize, 0, h as usize).unwrap();
    let mut whole = vec![0u8; w as usize * h as usize * 8];
    write_band(&single, &mut whole, w as usize, h as usize, OutFormat::Rgba16);
    assert_eq!(split.data(), &whole[..]);
}

#[test]
fn binarized_preview_supersamples() {
    use crate::model::Adjustments;
    // 1-px dark lines every 4 px: at scale 0.25 a plain render would alias them away or not.
    let w = 400u32;
    let d: Vec<u8> = (0..w * 40)
        .map(|i| if (i % w).is_multiple_of(4) { 20 } else { 230 })
        .collect();
    let mut s = state_of(Image::new(w, 40, PixelFormat::Gray8, d).unwrap());
    let mut adj = Adjustments::default();
    adj.binarize.enabled = true;
    if let LayerKind::Image { adjust, .. } = &mut s.layers[0].kind {
        *adjust = adj;
    }
    let req = RenderRequest {
        scale: 0.25,
        ..RenderRequest::full(&s, Quality::Preview, OutFormat::Rgba8)
    };
    let out = render(&s, &req, &no_cancel()).unwrap();
    assert_eq!((out.width, out.height), (100, 10));
    // Lines remain visible as grey (not pure white) after averaging.
    let min = (0..100).map(|x| out.sample(x, 5, 0)).min().unwrap();
    assert!(min < 255);
}
