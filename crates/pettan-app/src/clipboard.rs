//! Clipboard pixel formats (spec 05 §7.6): the edit result as `CF_DIBV5` and pasted
//! `CF_DIBV5` / `CF_DIB` data as an [`Image`]. Pure byte conversion; the clipboard itself is
//! in `win/clipboard.rs`.

use pettan_core::image::Image;
use pettan_core::{Error, Result};

/// Copying stops above this many pixels (spec 05 §7.6).
pub const MAX_COPY_PIXELS: u64 = 100_000_000;

const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const V5_HEADER: usize = 124;
const INFO_HEADER: usize = 40;
const LCS_SRGB: u32 = 0x7352_4742;
const LCS_GM_IMAGES: u32 = 4;

fn dpi_to_ppm(dpi: f64) -> u32 {
    (dpi / 0.0254).round().clamp(0.0, u32::MAX as f64) as u32
}

fn ppm_to_dpi(ppm: i32) -> f64 {
    let d = ppm as f64 * 0.0254;
    if (1.0..=100_000.0).contains(&d) {
        (d * 100.0).round() / 100.0
    } else {
        96.0
    }
}

/// `CF_DIBV5` bytes of an 8-bit RGBA image: 32-bit BGRA with straight alpha, bottom-up.
pub fn image_to_dibv5(img: &Image, dpi: (f64, f64)) -> Result<Vec<u8>> {
    if img.format != pettan_core::image::PixelFormat::Rgba8 {
        return Err(Error::internal(
            "クリップボードには 8 bit RGBA の画像だけを置けます",
        ));
    }
    let (w, h) = (img.width as usize, img.height as usize);
    let size = w * h * 4;
    let mut out = Vec::with_capacity(V5_HEADER + size);
    let u32le = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
    u32le(&mut out, V5_HEADER as u32);
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    u32le(&mut out, BI_BITFIELDS);
    u32le(&mut out, size as u32);
    u32le(&mut out, dpi_to_ppm(dpi.0));
    u32le(&mut out, dpi_to_ppm(dpi.1));
    u32le(&mut out, 0); // colours used
    u32le(&mut out, 0); // important colours
    for mask in [0x00ff_0000u32, 0x0000_ff00, 0x0000_00ff, 0xff00_0000] {
        u32le(&mut out, mask);
    }
    u32le(&mut out, LCS_SRGB);
    out.extend_from_slice(&[0u8; 36]); // end points
    out.extend_from_slice(&[0u8; 12]); // gamma
    u32le(&mut out, LCS_GM_IMAGES);
    u32le(&mut out, 0); // profile data
    u32le(&mut out, 0); // profile size
    u32le(&mut out, 0); // reserved
    debug_assert_eq!(out.len(), V5_HEADER);
    let data = img.data();
    for y in (0..h).rev() {
        let (row, _) = data[y * w * 4..(y + 1) * w * 4].as_chunks::<4>();
        for px in row {
            out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    Ok(out)
}

fn read_u32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_i32(b: &[u8], at: usize) -> Option<i32> {
    read_u32(b, at).map(|v| v as i32)
}

fn read_u16(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}

fn broken() -> Error {
    Error::unsupported_format("クリップボードの画像を読めませんでした(データが壊れています)")
}

/// The resolution in a DIB header (96 DPI when absent or implausible).
pub fn dib_dpi(b: &[u8]) -> (f64, f64) {
    match (read_i32(b, 24), read_i32(b, 28)) {
        (Some(x), Some(y)) if read_u32(b, 0).is_some_and(|h| h >= INFO_HEADER as u32) => {
            (ppm_to_dpi(x), ppm_to_dpi(y))
        }
        _ => (96.0, 96.0),
    }
}

/// A pasted image and its resolution.
#[derive(Debug)]
pub struct Pasted {
    pub image: Image,
    pub dpi: (f64, f64),
}

/// Reads `CF_DIBV5` or `CF_DIB` data (32-bit or 24-bit, uncompressed or bit fields).
pub fn dib_to_image(b: &[u8]) -> Result<Pasted> {
    let header = read_u32(b, 0).ok_or_else(broken)? as usize;
    if header < INFO_HEADER {
        return Err(broken());
    }
    let width = read_i32(b, 4).ok_or_else(broken)?;
    let height = read_i32(b, 8).ok_or_else(broken)?;
    let bits = read_u16(b, 14).ok_or_else(broken)?;
    let compression = read_u32(b, 16).ok_or_else(broken)?;
    let dpi = (
        ppm_to_dpi(read_i32(b, 24).ok_or_else(broken)?),
        ppm_to_dpi(read_i32(b, 28).ok_or_else(broken)?),
    );
    let colors = read_u32(b, 32).ok_or_else(broken)? as usize;
    if width <= 0 || height == 0 {
        return Err(broken());
    }
    if !matches!(bits, 24 | 32) || !matches!(compression, BI_RGB | BI_BITFIELDS) {
        return Err(Error::unsupported_format(format!(
            "クリップボードの画像の形式({bits} bit、圧縮 {compression})には対応していません。別のアプリでファイルに保存してから開いてください"
        )));
    }
    let w = width as usize;
    let h = height.unsigned_abs() as usize;
    let top_down = height < 0;
    // Masks: inside a V4/V5 header, or three DWORDs after a plain info header.
    let (masks, mut offset) = if compression == BI_BITFIELDS {
        if header >= 56 {
            let m = [
                read_u32(b, 40).ok_or_else(broken)?,
                read_u32(b, 44).ok_or_else(broken)?,
                read_u32(b, 48).ok_or_else(broken)?,
                read_u32(b, 52).ok_or_else(broken)?,
            ];
            (m, header)
        } else {
            let m = [
                read_u32(b, header).ok_or_else(broken)?,
                read_u32(b, header + 4).ok_or_else(broken)?,
                read_u32(b, header + 8).ok_or_else(broken)?,
                0,
            ];
            (m, header + 12)
        }
    } else {
        // BI_RGB: alpha only if a V4/V5 header says so.
        let alpha = if header >= 56 {
            read_u32(b, 52).unwrap_or(0)
        } else {
            0
        };
        ([0x00ff_0000, 0x0000_ff00, 0x0000_00ff, alpha], header)
    };
    offset += colors * 4;
    let stride = (w * bits as usize).div_ceil(32) * 4;
    let need = offset + stride * h;
    if b.len() < need {
        return Err(broken());
    }
    let [r_mask, g_mask, b_mask, a_mask] = masks;
    let channel = |px: u32, mask: u32| -> u8 {
        if mask == 0 {
            return 255;
        }
        let shift = mask.trailing_zeros();
        let max = mask >> shift;
        let v = (px & mask) >> shift;
        if max == 255 {
            v as u8
        } else {
            ((v as f64 / max as f64) * 255.0).round() as u8
        }
    };
    let mut data = vec![0u8; w * h * 4];
    let mut any_alpha = false;
    for y in 0..h {
        let src_y = if top_down { y } else { h - 1 - y };
        let row = &b[offset + src_y * stride..];
        for x in 0..w {
            let px = if bits == 32 {
                u32::from_le_bytes([row[x * 4], row[x * 4 + 1], row[x * 4 + 2], row[x * 4 + 3]])
            } else {
                u32::from_le_bytes([row[x * 3], row[x * 3 + 1], row[x * 3 + 2], 0])
            };
            let o = (y * w + x) * 4;
            data[o] = channel(px, r_mask);
            data[o + 1] = channel(px, g_mask);
            data[o + 2] = channel(px, b_mask);
            let a = if bits == 32 && a_mask != 0 {
                channel(px, a_mask)
            } else {
                255
            };
            any_alpha |= a != 0;
            data[o + 3] = a;
        }
    }
    if !any_alpha {
        // Many programs leave the alpha byte at 0: an all-transparent paste means opaque.
        for px in data.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
    }
    let image = Image::from_rgba8(w as u32, h as u32, data)?;
    Ok(Pasted { image, dpi })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Image {
        // 2 × 2: red, green / blue, half-transparent white.
        Image::from_rgba8(
            2,
            2,
            vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 128],
        )
        .unwrap()
    }

    #[test]
    fn dibv5_round_trip() {
        let bytes = image_to_dibv5(&sample(), (300.0, 300.0)).unwrap();
        assert_eq!(bytes.len(), 124 + 16);
        // Bottom-up: the first stored row is the bottom one (blue, white).
        assert_eq!(&bytes[124..128], &[255, 0, 0, 255]);
        let p = dib_to_image(&bytes).unwrap();
        assert_eq!(p.image.data(), sample().data());
        assert_eq!(p.dpi, (300.0, 300.0));
        assert_eq!(dib_dpi(&bytes), (300.0, 300.0));
        assert_eq!(dib_dpi(&[0; 4]), (96.0, 96.0));
    }

    fn info_header(w: i32, h: i32, bits: u16, compression: u32) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&40u32.to_le_bytes());
        v.extend_from_slice(&w.to_le_bytes());
        v.extend_from_slice(&h.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&bits.to_le_bytes());
        v.extend_from_slice(&compression.to_le_bytes());
        v.extend_from_slice(&[0u8; 20]);
        v
    }

    #[test]
    fn plain_dib_24_bit_top_down_with_padding() {
        let mut b = info_header(1, -2, 24, BI_RGB);
        // Row 0: blue (BGR order), padded to 4 bytes; row 1: red.
        b.extend_from_slice(&[255, 0, 0, 0, 0, 0, 255, 0]);
        let p = dib_to_image(&b).unwrap();
        assert_eq!(p.image.data(), &[0, 0, 255, 255, 255, 0, 0, 255]);
        assert_eq!(p.dpi, (96.0, 96.0));
    }

    #[test]
    fn plain_dib_32_bit_without_alpha_is_opaque() {
        let mut b = info_header(1, 1, 32, BI_RGB);
        b.extend_from_slice(&[10, 20, 30, 0]);
        let p = dib_to_image(&b).unwrap();
        assert_eq!(p.image.data(), &[30, 20, 10, 255]);
        // Bit fields after the header.
        let mut b = info_header(1, 1, 32, BI_BITFIELDS);
        for m in [0x0000_00ffu32, 0x0000_ff00, 0x00ff_0000] {
            b.extend_from_slice(&m.to_le_bytes());
        }
        b.extend_from_slice(&[10, 20, 30, 0]);
        let p = dib_to_image(&b).unwrap();
        assert_eq!(p.image.data(), &[10, 20, 30, 255]);
    }

    #[test]
    fn rejects_broken_and_unsupported() {
        assert!(dib_to_image(&[1, 2, 3]).is_err());
        let b = info_header(4, 4, 32, BI_RGB);
        assert!(dib_to_image(&b).is_err(), "pixels missing");
        let mut b = info_header(1, 1, 8, BI_RGB);
        b.extend_from_slice(&[0; 8]);
        let e = dib_to_image(&b).unwrap_err();
        assert!(e.message.contains("8 bit"));
    }
}
