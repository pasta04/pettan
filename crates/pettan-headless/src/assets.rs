//! `--make-asset <kind> <path>`: deterministic test images built with `pettan_core::synth`
//! (spec 07 §5). Test images are generated rather than committed.

use pettan_core::codec::{Codec, EncodeOptions, FileFormat, ImageCrateCodec};
use pettan_core::command::BitDepth;
use pettan_core::export;
use pettan_core::geom::RotRect;
use pettan_core::image::{Image, PixelFormat};
use pettan_core::synth::{self, Bg, ItemKind, SynthItem};
use pettan_core::{Error, Result};
use serde_json::{json, Value};
use std::path::Path;

pub const KINDS: [&str; 4] = ["photo_24mp", "scan_3items", "scan_text", "gray16"];

const SCAN_SEED: u64 = 3;
const TEXT_SEED: u64 = 5;
const PHOTO_SEED: u64 = 1;
const GRAY_SEED: u64 = 7;

fn rr(cx: f64, cy: f64, width: f64, height: f64, angle: f64) -> RotRect {
    RotRect {
        cx,
        cy,
        width,
        height,
        angle,
    }
}

/// Three photos at different angles on a light lid, with shadows and mild noise. The items do
/// not overlap and keep at least 100 px from each other and from the edges.
fn scan_3items() -> (u32, u32, Vec<SynthItem>) {
    let items = vec![
        SynthItem {
            rect: rr(520.0, 480.0, 700.0, 500.0, -4.0),
            kind: ItemKind::Photo,
        },
        SynthItem {
            rect: rr(1560.0, 540.0, 600.0, 800.0, 6.0),
            kind: ItemKind::Photo,
        },
        SynthItem {
            rect: rr(900.0, 1320.0, 1000.0, 600.0, 2.0),
            kind: ItemKind::Photo,
        },
    ];
    (2400, 1750, items)
}

/// A text page tilted by 3 degrees that fills the whole canvas (content-based skew).
fn scan_text() -> (u32, u32, Vec<SynthItem>) {
    let items = vec![SynthItem {
        rect: rr(1000.0, 750.0, 2400.0, 1900.0, 3.0),
        kind: ItemKind::Text,
    }];
    (2000, 1500, items)
}

fn kind_name(k: ItemKind) -> &'static str {
    match k {
        ItemKind::Photo => "photo",
        ItemKind::Text => "text",
        ItemKind::White => "white",
        ItemKind::Card => "card",
    }
}

/// A 16-bit gray image: a horizontal ramp with smooth texture, using values an 8-bit image
/// cannot represent.
fn gray16(w: u32, h: u32) -> Result<Image> {
    let tex = synth::smooth_texture(w, h, GRAY_SEED);
    let mut samples = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        for x in 0..w {
            let t = tex.rgba_f32(x, y);
            let luma = 0.2126 * t[0] + 0.7152 * t[1] + 0.0722 * t[2];
            let ramp = x as f32 / (w.max(2) - 1) as f32;
            let v = (0.1 + 0.6 * ramp + 0.5 * (luma - 0.25)).clamp(0.0, 1.0);
            let s = (v * 65535.0).round() as u16;
            samples.extend_from_slice(&[s, s, s, 65535]);
        }
    }
    Image::from_u16(w, h, PixelFormat::Rgba16, &samples)
}

/// Creates the asset and returns a JSON description (size, format and, for scans, the true
/// positions of the items) for tests and people.
pub fn make(kind: &str, path: &Path) -> Result<Value> {
    let (format, depth) = match kind {
        "photo_24mp" => (FileFormat::Jpeg, BitDepth::Auto),
        "scan_3items" | "scan_text" => (FileFormat::Png, BitDepth::Auto),
        "gray16" => (FileFormat::Tiff, BitDepth::Sixteen),
        _ => {
            return Err(Error::invalid(format!(
                "不明な種類です: {kind}。{} のどれかを指定してください",
                KINDS.join("、")
            )))
        }
    };
    if FileFormat::from_path(path) != format {
        return Err(Error::invalid(format!(
            "{kind} は {} で書き出します。出力パスの拡張子を .{} にしてください: {}",
            format.export_name(),
            format.extension(),
            path.display()
        )));
    }
    let mut info = json!({"kind": kind});
    let (image, seed) = match kind {
        "photo_24mp" => (synth::smooth_texture(6000, 4000, PHOTO_SEED), PHOTO_SEED),
        "gray16" => (gray16(1600, 1200)?, GRAY_SEED),
        _ => {
            let (seed, (w, h, items), bg, noise, shadow) = if kind == "scan_3items" {
                (SCAN_SEED, scan_3items(), Bg::Light, 0.01, true)
            } else {
                (TEXT_SEED, scan_text(), Bg::Light, 0.01, false)
            };
            info["items"] = items
                .iter()
                .enumerate()
                .map(|(i, it)| {
                    json!({
                        "index": i, "kind": kind_name(it.kind), "seed": synth::item_seed(seed, i),
                        "cx": it.rect.cx, "cy": it.rect.cy, "width": it.rect.width,
                        "height": it.rect.height, "angle": it.rect.angle,
                    })
                })
                .collect();
            (synth::synth_scan(w, h, bg, &items, noise, shadow, seed), seed)
        }
    };
    let buf = export::prepare(&image, format, depth, [255, 255, 255])?;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| pettan_core::codec::io_error(dir, &e))?;
    }
    let opts = EncodeOptions {
        format,
        quality: 92,
        dpi: (300.0, 300.0),
        icc: None,
        metadata_from: None,
    };
    let bytes = ImageCrateCodec.encode_file(&buf, &opts, path)?;
    info["path"] = json!(path.to_string_lossy());
    info["width"] = json!(image.width);
    info["height"] = json!(image.height);
    info["format"] = json!(format.export_name());
    info["bit_depth"] = json!(ImageCrateCodec.stored_bit_depth(buf.pixel, format));
    info["bytes"] = json!(bytes);
    info["seed"] = json!(seed);
    Ok(info)
}
