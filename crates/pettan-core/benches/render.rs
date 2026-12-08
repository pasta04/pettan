//! Renderer benchmarks (spec 02 §6). Run with `cargo bench -p pettan-core --features synth`.

use criterion::{criterion_group, criterion_main, Criterion};
use pettan_core::geom::Rect;
use pettan_core::model::{Adjustments, DocState, LayerKind};
use pettan_core::render::{render, render_bgra, OutFormat, Quality, RenderRequest};
use pettan_core::synth::smooth_texture;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn state(w: u32, h: u32) -> DocState {
    let img = smooth_texture(w, h, 1);
    img.ensure_mips();
    let mut s = DocState::from_image(Arc::new(img), 1);
    if let LayerKind::Image { adjust, .. } = &mut s.layers[0].kind {
        *adjust = Adjustments {
            exposure: 0.3,
            contrast: 15.0,
            saturation: 10.0,
            shadows: 20.0,
            ..Default::default()
        };
    }
    s
}

fn bench(c: &mut Criterion) {
    let cancel = AtomicBool::new(false);
    let s = state(6000, 4000);
    let mut g = c.benchmark_group("render");
    g.sample_size(10);
    // Fit a 24 MP image into a 1920×1080 view.
    let scale = (1920.0 / 6000.0f64).min(1080.0 / 4000.0);
    g.bench_function("preview_fit_1080p", |b| {
        let req = RenderRequest {
            region: Rect::new(0.0, 0.0, 6000.0, 4000.0),
            scale,
            quality: Quality::Preview,
            adjustments: true,
            out: OutFormat::Bgra8Premul,
        };
        b.iter(|| render_bgra(&s, &req, &cancel).unwrap())
    });
    g.bench_function("preview_100pct_1920x1080", |b| {
        let req = RenderRequest {
            region: Rect::new(1000.0, 1000.0, 1920.0, 1080.0),
            scale: 1.0,
            quality: Quality::Preview,
            adjustments: true,
            out: OutFormat::Bgra8Premul,
        };
        b.iter(|| render_bgra(&s, &req, &cancel).unwrap())
    });
    let plain = DocState::from_image(Arc::new(smooth_texture(6000, 4000, 1)), 1);
    g.bench_function("preview_100pct_1920x1080_no_adjust", |b| {
        let req = RenderRequest {
            region: Rect::new(1000.0, 1000.0, 1920.0, 1080.0),
            scale: 1.0,
            quality: Quality::Preview,
            adjustments: true,
            out: OutFormat::Bgra8Premul,
        };
        b.iter(|| render_bgra(&plain, &req, &cancel).unwrap())
    });
    g.bench_function("export_24mp_final", |b| {
        let req = RenderRequest::full(&s, Quality::Final, OutFormat::Rgba8);
        b.iter(|| render(&s, &req, &cancel).unwrap())
    });
    g.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
