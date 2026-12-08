//! OS-independent core of pettan: document model, rendering, detection, commands and
//! MCP protocol handling. See `docs/spec/01-core-model.md`.
#![forbid(unsafe_code)]

pub mod codec;
pub mod command;
pub mod detect;
pub mod error;
pub mod export;
pub mod geom;
pub mod history;
pub mod image;
pub mod mcp;
pub mod model;
pub mod ops;
pub mod overlay;
pub mod params;
pub mod render;
pub mod session;
#[cfg(any(test, feature = "synth"))]
pub mod synth;

pub use error::{Error, ErrorCode, Result};

/// Version of the application, shared by all binaries.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Smooth test texture (spec 03 §6) without requiring the `synth` feature.
#[cfg(test)]
pub(crate) fn synth_texture_for_tests(w: u32, h: u32) -> image::Image {
    // A tiny copy of synth::smooth_texture's idea: low-frequency, values 0.25..0.65.
    let mut d = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        for x in 0..w {
            let fx = x as f64 / 23.0;
            let fy = y as f64 / 19.0;
            let r = 0.45 + 0.2 * (fx.sin() * (fy * 0.7).cos());
            let g = 0.45 + 0.2 * ((fx * 0.6 + fy).sin());
            let b = 0.45 + 0.2 * ((fx * 1.3).cos() * fy.sin());
            for v in [r, g, b] {
                d.push((v * 255.0).round() as u8);
            }
            d.push(255);
        }
    }
    image::Image::from_rgba8(w, h, d).expect("valid size")
}
