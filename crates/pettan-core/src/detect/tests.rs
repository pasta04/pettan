//! Spec 03 §6 acceptance tests on synthetic scans.

use super::auto::{auto_adjust, trim_rect, AutoValues};
use super::skew::{by_content, estimate};
use super::*;
use crate::command::{AutoAdjustKind, SkewMethod};
use crate::model::DocState;
use crate::synth::{item_seed, item_texture, synth_scan, Bg, ItemKind, SynthItem};
use std::sync::Arc;

fn doc(img: Image) -> DocState {
    DocState::from_image(Arc::new(img), 1)
}

fn no_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

fn item(cx: f64, cy: f64, w: f64, h: f64, angle: f64, kind: ItemKind) -> SynthItem {
    SynthItem {
        rect: RotRect {
            cx,
            cy,
            width: w,
            height: h,
            angle,
        },
        kind,
    }
}

/// Errors (angle °, centre px, max size px) between a detected and a true rectangle.
fn errors(got: &RotRect, want: &RotRect) -> (f64, f64, f64) {
    let (g, w) = (got.normalized(), want.normalized());
    let da = (g.angle - w.angle).abs();
    let dc = g.center().dist(w.center());
    let ds = (g.width - w.width).abs().max((g.height - w.height).abs());
    (da, dc, ds)
}

fn detect(state: &DocState) -> Vec<Region> {
    detect_regions(state, &DetectOptions::default(), &no_cancel()).unwrap()
}

fn check(regions: &[Region], want: &RotRect, tol: (f64, f64, f64)) {
    let r = regions
        .iter()
        .min_by(|a, b| {
            a.rect
                .center()
                .dist(want.center())
                .total_cmp(&b.rect.center().dist(want.center()))
        })
        .expect("a region near the item");
    let (da, dc, ds) = errors(&r.rect, want);
    assert!(
        da <= tol.0 && dc <= tol.1 && ds <= tol.2,
        "want {want:?}\n got {:?}\n errors angle {da:.4} centre {dc:.3} size {ds:.3}",
        r.rect
    );
}

#[test]
fn single_clean() {
    for (k, angle) in [-10.0, -7.5, -5.0, -2.5, 0.0, 1.3, 4.0, 7.0, 10.0]
        .into_iter()
        .enumerate()
    {
        let it = item(1480.0, 1030.0, 1400.0, 900.0, angle, ItemKind::Photo);
        let img = synth_scan(3000, 2000, Bg::Light, &[it], 0.0, false, 11 + k as u64);
        let regions = detect(&doc(img));
        assert_eq!(regions.len(), 1, "angle {angle}");
        check(&regions, &it.rect, (0.05, 1.0, 2.0));
        assert!(
            regions[0].confidence >= 0.8,
            "angle {angle}: confidence {}",
            regions[0].confidence
        );
    }
}

#[test]
fn multiple_in_reading_order() {
    let items = [
        item(800.0, 520.0, 1000.0, 700.0, 3.0, ItemKind::Photo),
        item(2200.0, 500.0, 900.0, 650.0, -6.0, ItemKind::Photo),
        item(780.0, 1480.0, 950.0, 640.0, -2.0, ItemKind::Photo),
        item(2250.0, 1500.0, 1000.0, 600.0, 8.0, ItemKind::Photo),
    ];
    let img = synth_scan(3000, 2000, Bg::Light, &items, 0.0, false, 5);
    let regions = detect(&doc(img));
    assert_eq!(regions.len(), 4);
    for (r, it) in regions.iter().zip(&items) {
        let (da, dc, ds) = errors(&r.rect, &it.rect);
        assert!(
            da <= 0.05 && dc <= 1.0 && ds <= 2.0,
            "index {}: {da} {dc} {ds}",
            r.index
        );
    }
    assert_eq!(
        regions.iter().map(|r| r.index).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
}

#[test]
fn noisy_with_shadow() {
    let it = item(1500.0, 1000.0, 1300.0, 900.0, -4.0, ItemKind::Photo);
    let img = synth_scan(3000, 2000, Bg::Light, &[it], 0.02, true, 3);
    check(&detect(&doc(img)), &it.rect, (0.15, 2.0, 4.0));
}

#[test]
fn dark_background() {
    let it = item(1500.0, 1000.0, 1300.0, 900.0, 6.0, ItemKind::Photo);
    let img = synth_scan(3000, 2000, Bg::Dark, &[it], 0.0, false, 4);
    let regions = detect(&doc(img));
    assert_eq!(regions.len(), 1);
    check(&regions, &it.rect, (0.05, 1.0, 2.0));
    assert!(regions[0].confidence >= 0.8);
}

#[test]
fn large_image_is_refined() {
    let it = item(3500.0, 2500.0, 4000.0, 3000.0, 2.7, ItemKind::Photo);
    let img = synth_scan(7000, 5000, Bg::Light, &[it], 0.0, false, 6);
    let regions = detect(&doc(img));
    assert_eq!(regions.len(), 1);
    let (da, _, _) = errors(&regions[0].rect, &it.rect);
    assert!(da <= 0.05, "angle error {da}");
}

#[test]
fn white_paper_on_white_lid() {
    let it = item(1000.0, 700.0, 1100.0, 800.0, 3.0, ItemKind::White);
    let img = synth_scan(2000, 1400, Bg::Light, &[it], 0.0, true, 8);
    let regions = detect(&doc(img));
    assert!(!regions.is_empty(), "white paper must be found");
    let (da, _, _) = errors(&regions[0].rect, &it.rect);
    assert!(da <= 0.3, "angle error {da}");
    // The shadow (bottom right) is skipped and the inset frame (4 px in) is not taken for the edge.
    let off = side_offsets(&regions[0].rect, &it.rect);
    assert!(off.iter().all(|o| o.abs() <= 1.5), "side offsets {off:.2?}");
}

#[test]
fn empty_scan_has_no_regions() {
    let img = synth_scan(1500, 1000, Bg::Light, &[], 0.02, false, 9);
    assert!(detect(&doc(img)).is_empty());
}

#[test]
fn dust_is_ignored() {
    let mut items = vec![item(1500.0, 1000.0, 1200.0, 800.0, 1.0, ItemKind::Photo)];
    for k in 0..5 {
        items.push(item(
            200.0 + 500.0 * k as f64,
            1850.0,
            20.0,
            20.0,
            0.0,
            ItemKind::Photo,
        ));
    }
    let img = synth_scan(3000, 2000, Bg::Light, &items, 0.0, false, 10);
    assert_eq!(detect(&doc(img)).len(), 1);
}

#[test]
fn skew_from_text_content() {
    for angle in [-8.0, -3.5, 0.0, 2.25, 8.0] {
        let it = item(800.0, 600.0, 2600.0, 2200.0, angle, ItemKind::Text);
        let img = synth_scan(1600, 1200, Bg::Light, &[it], 0.0, false, 12);
        let s = by_content(&doc(img), &no_cancel()).unwrap();
        assert!(
            (s.skew_angle - angle).abs() <= 0.1,
            "want {angle}, got {}",
            s.skew_angle
        );
        assert!(s.confidence >= 0.5, "angle {angle}: confidence {}", s.confidence);
        assert_eq!(s.correction_angle(), -s.skew_angle);
    }
}

#[test]
fn skew_without_structure_is_unconfident() {
    let img = crate::synth::smooth_texture(1600, 1200, 13);
    let s = by_content(&doc(img), &no_cancel()).unwrap();
    assert!(s.confidence < 0.3, "confidence {}", s.confidence);
}

#[test]
fn skew_auto_prefers_edges_for_a_photo() {
    let it = item(1000.0, 700.0, 1200.0, 800.0, -3.0, ItemKind::Photo);
    let img = synth_scan(2000, 1400, Bg::Light, &[it], 0.0, false, 14);
    let s = estimate(&doc(img), SkewMethod::Auto, &no_cancel()).unwrap();
    assert_eq!(s.method, SkewMethod::Edges);
    assert!((s.skew_angle + 3.0).abs() <= 0.05, "{s:?}");
}

#[test]
fn extracted_region_matches_texture() {
    let it = item(1500.0, 1000.0, 1200.0, 800.0, 6.0, ItemKind::Photo);
    let img = synth_scan(3000, 2000, Bg::Light, &[it], 0.0, false, 15);
    let state = doc(img);
    let regions = detect(&state);
    let cropped = crate::ops::crop(&state, &regions[0].rect).unwrap();
    let req = RenderRequest::full(&cropped, Quality::Final, OutFormat::Rgba8);
    let out = render::render(&cropped, &req, &no_cancel()).unwrap();
    let tex = item_texture(&it, item_seed(15, 0));
    // Compare the shared interior (the outer 4 px hold anti-aliased edges).
    let (w, h) = (out.width.min(tex.width), out.height.min(tex.height));
    let (mut sum, mut n) = (0.0, 0.0);
    for y in 4..h - 4 {
        for x in 4..w - 4 {
            for c in 0..3 {
                sum += (out.sample(x, y, c) as f64 - tex.sample(x, y, c) as f64).abs();
                n += 1.0;
            }
        }
    }
    let mae = sum / n;
    assert!(mae <= 4.0, "mean abs error {mae}");
}

#[test]
fn trim_axis_aligned() {
    let it = item(430.0, 380.0, 500.0, 360.0, 0.0, ItemKind::Photo);
    let img = synth_scan(1000, 800, Bg::Light, &[it], 0.0, false, 16);
    let r = trim_rect(&doc(img), crate::command::Background::Auto, &no_cancel()).unwrap();
    let want = Rect::new(180.0, 200.0, 500.0, 360.0);
    for (g, w) in [
        (r.x, want.x),
        (r.y, want.y),
        (r.right(), want.right()),
        (r.bottom(), want.bottom()),
    ] {
        assert!((g - w).abs() <= 2.0, "got {r:?}, want {want:?}");
    }
    let blank = synth_scan(300, 200, Bg::Light, &[], 0.0, false, 1);
    assert!(trim_rect(&doc(blank), crate::command::Background::Auto, &no_cancel()).is_err());
}

fn gray_image(w: u32, h: u32, f: impl Fn(u32, u32) -> [f32; 3]) -> Image {
    let mut d = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let c = f(x, y);
            d.extend_from_slice(&[
                (c[0] * 255.0).round() as u8,
                (c[1] * 255.0).round() as u8,
                (c[2] * 255.0).round() as u8,
                255,
            ]);
        }
    }
    Image::from_rgba8(w, h, d).unwrap()
}

#[test]
fn auto_levels() {
    let img = gray_image(400, 300, |x, _| {
        let v = 0.2 + 0.5 * x as f32 / 399.0;
        [v, v, v]
    });
    let v = auto_adjust(&doc(img), 1, AutoAdjustKind::Levels, &no_cancel()).unwrap();
    let AutoValues::Levels(Some((b, w))) = v else {
        panic!("{v:?}")
    };
    assert!((b - 0.2).abs() <= 0.02 && (w - 0.7).abs() <= 0.02, "{b} {w}");
    let flat = gray_image(50, 50, |_, _| [0.5; 3]);
    assert_eq!(
        auto_adjust(&doc(flat), 1, AutoAdjustKind::Levels, &no_cancel()).unwrap(),
        AutoValues::Levels(None)
    );
}

#[test]
fn auto_white_balance() {
    use crate::render::adjust::{to_encoded, to_linear};
    // Paper (linear 0.8) under a warm cast, with dark text lines.
    let cast = [1.0f32, 0.92, 0.75];
    let img = gray_image(400, 300, |_, y| {
        let lin = if y % 14 < 4 { 0.03 } else { 0.8 };
        cast.map(|k| to_encoded(lin * k))
    });
    let mut state = doc(img);
    let v = auto_adjust(&state, 1, AutoAdjustKind::WhiteBalance, &no_cancel()).unwrap();
    v.apply(state.layers[0].adjust_mut());
    let w = WorkImage::render(&state, true, &no_cancel()).unwrap();
    let paper = w.rgb[5 * w.width as usize + 5];
    let spread =
        paper.iter().fold(f32::MIN, |a, &b| a.max(b)) - paper.iter().fold(f32::MAX, |a, &b| a.min(b));
    assert!(spread <= 0.02, "paper after correction {paper:?} ({v:?})");
    let _ = to_linear(0.5);
}

#[test]
fn auto_threshold_between_peaks() {
    let img = gray_image(200, 100, |x, _| if x < 70 { [0.2; 3] } else { [0.8; 3] });
    let v = auto_adjust(&doc(img), 1, AutoAdjustKind::Threshold, &no_cancel()).unwrap();
    let AutoValues::Threshold(t) = v else { panic!() };
    assert!(t > 51.0 && t <= 204.0, "threshold {t}");
    let mut a = crate::model::Adjustments::default();
    v.apply(&mut a);
    assert!(a.binarize.enabled);
}

/// Signed offsets (top, right, bottom, left) of each side of `got` from the same side of `want`,
/// measured along `want`'s outward normals: positive = outside the true edge.
fn side_offsets(got: &RotRect, want: &RotRect) -> [f64; 4] {
    let (s, c) = crate::geom::sin_cos_deg(want.angle);
    let (u, v) = (Point::new(c, s), Point::new(-s, c));
    let dot = |p: Point, a: Point| p.x * a.x + p.y * a.y;
    let corners = got.corners();
    let wc = want.center();
    // Distances of the outermost corner of `got` along each outward normal.
    let extent = |n: Point| corners.iter().map(|p| dot(*p - wc, n)).fold(f64::MIN, f64::max);
    [
        extent(v * -1.0) - want.height / 2.0,
        extent(u) - want.width / 2.0,
        extent(v) - want.height / 2.0,
        extent(u * -1.0) - want.width / 2.0,
    ]
}

/// Issue #12: a card with a light outer margin and a dark printed frame. The weak step from the
/// background to the margin is the physical edge, not the strong one from the margin to the frame.
#[test]
fn card_with_light_margin_snaps_to_physical_edge() {
    // Two 63 × 88 mm cards at 300 dpi on an A4 scan, as in the report.
    let items = [
        item(700.0, 1000.0, 744.0, 1039.0, -2.9, ItemKind::Card),
        item(1800.0, 1050.0, 744.0, 1039.0, -0.33, ItemKind::Card),
    ];
    let mut failures = Vec::new();
    for (noise, shadow) in [(0.0, false), (0.0, true), (0.02, true)] {
        let img = synth_scan(2552, 3508, Bg::Light, &items, noise, shadow, 17);
        let regions = detect(&doc(img));
        assert_eq!(regions.len(), 2, "noise {noise}");
        for (r, it) in regions.iter().zip(&items) {
            let off = side_offsets(&r.rect, &it.rect);
            let (da, _, _) = errors(&r.rect, &it.rect);
            let msg = format!(
                "noise {noise} shadow {shadow}: side offsets (top, right, bottom, left) {off:.2?}, angle error {da:.3}"
            );
            if !(off.iter().all(|o| o.abs() <= 2.0) && da <= 0.15) {
                failures.push(msg);
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
