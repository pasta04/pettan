//! Choosing the stored pixel layout and packing rendered pixels for export (spec 02 §7).

use crate::codec::{EncodeBuffer, EncodePixel, FileFormat};
use crate::command::BitDepth;
use crate::error::{Error, Result};
use crate::image::{Image, PixelFormat};

/// Properties of a rendered straight-alpha RGBA image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Analysis {
    /// Every alpha is the maximum.
    pub opaque: bool,
    /// R = G = B everywhere.
    pub gray: bool,
    /// `gray` and every value is 0 or the maximum.
    pub bilevel: bool,
}

fn pixels(img: &Image) -> impl Iterator<Item = [u32; 4]> + '_ {
    let wide = img.format == PixelFormat::Rgba16;
    let step = if wide { 8 } else { 4 };
    img.data().chunks_exact(step).map(move |p| {
        if wide {
            std::array::from_fn(|c| u16::from_ne_bytes([p[2 * c], p[2 * c + 1]]) as u32)
        } else {
            std::array::from_fn(|c| p[c] as u32)
        }
    })
}

fn max_value(img: &Image) -> u32 {
    if img.format == PixelFormat::Rgba16 {
        65535
    } else {
        255
    }
}

pub fn analyze(img: &Image) -> Analysis {
    let max = max_value(img);
    let (mut opaque, mut gray, mut bilevel) = (true, true, true);
    for [r, g, b, a] in pixels(img) {
        opaque &= a == max;
        let is_gray = r == g && g == b;
        gray &= is_gray;
        bilevel &= is_gray && (r == 0 || r == max);
        if !opaque && !gray {
            break;
        }
    }
    Analysis {
        opaque,
        gray,
        bilevel: bilevel && gray,
    }
}

/// Parses `#rrggbb`.
pub fn parse_color(s: &str) -> Result<[u8; 3]> {
    let bad = || Error::invalid(format!("色は #rrggbb の形で指定してください: {s}"));
    let hex = s.strip_prefix('#').ok_or_else(bad)?;
    if hex.len() != 6 || !hex.is_ascii() {
        return Err(bad());
    }
    let mut out = [0u8; 3];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| bad())?;
    }
    Ok(out)
}

/// Whether the render should be 16-bit (spec 02 §7 step 1).
pub fn render_16bit(format: FileFormat, depth: BitDepth, has_16bit_layer: bool) -> bool {
    format != FileFormat::Jpeg
        && match depth {
            BitDepth::Sixteen => true,
            BitDepth::Auto => has_16bit_layer,
            BitDepth::One | BitDepth::Eight => false,
        }
}

/// The stored layout and whether to composite onto the background first (spec 02 §7 step 3).
pub fn choose(format: FileFormat, depth: BitDepth, a: &Analysis, wide: bool) -> Result<(EncodePixel, bool)> {
    let (gray, rgb, rgba) = if wide {
        (EncodePixel::Gray16, EncodePixel::Rgb16, EncodePixel::Rgba16)
    } else {
        (EncodePixel::Gray8, EncodePixel::Rgb8, EncodePixel::Rgba8)
    };
    if format == FileFormat::Jpeg {
        return match depth {
            // Gray is decided after compositing; see `pack_for_jpeg`.
            BitDepth::Auto | BitDepth::Eight => Ok((EncodePixel::Rgb8, true)),
            _ => Err(Error::invalid(
                "JPEG は 8 bit だけで保存できます(bit_depth は \"auto\" か 8)",
            )),
        };
    }
    Ok(match depth {
        BitDepth::One => (EncodePixel::Bilevel, !a.opaque),
        BitDepth::Auto if a.bilevel && a.opaque => (EncodePixel::Bilevel, false),
        _ if a.gray && a.opaque => (gray, false),
        _ if a.opaque => (rgb, false),
        _ => (rgba, false),
    })
}

/// Composites onto `bg` in place, making every pixel opaque.
pub fn composite(img: &Image, bg: [u8; 3]) -> Image {
    let max = max_value(img);
    let wide = max == 65535;
    let bgv: [u32; 3] = bg.map(|c| if wide { c as u32 * 257 } else { c as u32 });
    let mut out = Vec::with_capacity(img.data().len());
    for [r, g, b, a] in pixels(img) {
        let mut px = [r, g, b].map(|v| v as u64);
        for (c, v) in px.iter_mut().enumerate() {
            let num = *v * a as u64 + bgv[c] as u64 * (max - a) as u64;
            *v = (num + max as u64 / 2) / max as u64;
        }
        let vals = [px[0] as u32, px[1] as u32, px[2] as u32, max];
        for v in vals {
            if wide {
                out.extend_from_slice(&(v as u16).to_ne_bytes());
            } else {
                out.push(v as u8);
            }
        }
    }
    Image::new(img.width, img.height, img.format, out).expect("same size as the source")
}

/// Repacks straight RGBA into `pixel` (alpha dropped / gray taken from R / luma threshold for 1 bit).
pub fn pack(img: &Image, pixel: EncodePixel) -> EncodeBuffer {
    let max = max_value(img) as f32;
    let mut data = Vec::with_capacity(img.pixel_count() * pixel.bytes_per_pixel());
    let to8 = |v: u32| {
        if max > 255.0 {
            ((v + 128) / 257) as u8
        } else {
            v as u8
        }
    };
    let to16 = |v: u32| if max > 255.0 { v as u16 } else { (v * 257) as u16 };
    for [r, g, b, a] in pixels(img) {
        match pixel {
            EncodePixel::Bilevel => {
                let y = (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / max;
                data.push(if y >= 0.5 { 255 } else { 0 });
            }
            EncodePixel::Gray8 => data.push(to8(r)),
            EncodePixel::Gray16 => data.extend_from_slice(&to16(r).to_ne_bytes()),
            EncodePixel::Rgb8 => data.extend_from_slice(&[to8(r), to8(g), to8(b)]),
            EncodePixel::Rgba8 => data.extend_from_slice(&[to8(r), to8(g), to8(b), to8(a)]),
            EncodePixel::Rgb16 | EncodePixel::Rgba16 => {
                let n = if pixel == EncodePixel::Rgb16 { 3 } else { 4 };
                for v in &[r, g, b, a][..n] {
                    data.extend_from_slice(&to16(*v).to_ne_bytes());
                }
            }
        }
    }
    EncodeBuffer {
        width: img.width,
        height: img.height,
        pixel,
        data,
    }
}

/// Full conversion of a rendered image to an encode buffer (steps 2–4).
pub fn prepare(img: &Image, format: FileFormat, depth: BitDepth, bg: [u8; 3]) -> Result<EncodeBuffer> {
    let a = analyze(img);
    let (mut pixel, comp) = choose(format, depth, &a, img.format == PixelFormat::Rgba16)?;
    let owned;
    let img = if comp {
        owned = composite(img, bg);
        &owned
    } else {
        img
    };
    if format == FileFormat::Jpeg && analyze(img).gray {
        pixel = EncodePixel::Gray8;
    }
    Ok(pack(img, pixel))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba8(px: &[[u8; 4]]) -> Image {
        Image::from_rgba8(px.len() as u32, 1, px.concat()).unwrap()
    }

    #[test]
    fn analysis() {
        assert_eq!(
            analyze(&rgba8(&[[0, 0, 0, 255], [255, 255, 255, 255]])),
            Analysis {
                opaque: true,
                gray: true,
                bilevel: true
            }
        );
        assert_eq!(
            analyze(&rgba8(&[[3, 3, 3, 255]])),
            Analysis {
                opaque: true,
                gray: true,
                bilevel: false
            }
        );
        assert_eq!(
            analyze(&rgba8(&[[3, 4, 3, 255]])),
            Analysis {
                opaque: true,
                gray: false,
                bilevel: false
            }
        );
        assert!(!analyze(&rgba8(&[[0, 0, 0, 0]])).opaque);
    }

    #[test]
    fn layout_rules() {
        let bw = Analysis {
            opaque: true,
            gray: true,
            bilevel: true,
        };
        let gray = Analysis {
            opaque: true,
            gray: true,
            bilevel: false,
        };
        let color = Analysis {
            opaque: true,
            gray: false,
            bilevel: false,
        };
        let clear = Analysis {
            opaque: false,
            gray: false,
            bilevel: false,
        };
        use BitDepth::*;
        use EncodePixel as P;
        use FileFormat::*;
        assert_eq!(choose(Png, Auto, &bw, false).unwrap(), (P::Bilevel, false));
        assert_eq!(choose(Png, Eight, &bw, false).unwrap(), (P::Gray8, false));
        assert_eq!(choose(Tiff, Auto, &gray, true).unwrap(), (P::Gray16, false));
        assert_eq!(choose(Png, Auto, &color, false).unwrap(), (P::Rgb8, false));
        assert_eq!(choose(Png, Auto, &clear, false).unwrap(), (P::Rgba8, false));
        assert_eq!(choose(Png, One, &clear, false).unwrap(), (P::Bilevel, true));
        assert_eq!(choose(Jpeg, Auto, &clear, false).unwrap(), (P::Rgb8, true));
        assert!(choose(Jpeg, Sixteen, &color, false).is_err());
        assert!(choose(Jpeg, One, &color, false).is_err());
    }

    #[test]
    fn jpeg_of_gray_on_white_is_gray() {
        let img = rgba8(&[[10, 10, 10, 255], [0, 0, 0, 0]]);
        let buf = prepare(&img, FileFormat::Jpeg, BitDepth::Auto, [255, 255, 255]).unwrap();
        assert_eq!(buf.pixel, EncodePixel::Gray8);
        assert_eq!(buf.data, vec![10, 255]);
        let buf = prepare(&img, FileFormat::Jpeg, BitDepth::Auto, [255, 0, 0]).unwrap();
        assert_eq!(buf.pixel, EncodePixel::Rgb8);
        assert_eq!(buf.data, vec![10, 10, 10, 255, 0, 0]);
    }

    #[test]
    fn one_bit_thresholds_luma() {
        let img = rgba8(&[[200, 200, 200, 255], [100, 100, 100, 255], [0, 0, 0, 0]]);
        let buf = prepare(&img, FileFormat::Png, BitDepth::One, [255, 255, 255]).unwrap();
        assert_eq!((buf.pixel, buf.data), (EncodePixel::Bilevel, vec![255, 0, 255]));
    }

    #[test]
    fn sixteen_bit_packing() {
        let img = Image::from_u16(1, 1, PixelFormat::Rgba16, &[1000, 2000, 3000, 65535]).unwrap();
        let buf = prepare(&img, FileFormat::Png, BitDepth::Auto, [0, 0, 0]).unwrap();
        assert_eq!(buf.pixel, EncodePixel::Rgb16);
        let v: Vec<u16> = buf
            .data
            .chunks(2)
            .map(|c| u16::from_ne_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(v, vec![1000, 2000, 3000]);
        assert_eq!(parse_color("#ff8000").unwrap(), [255, 128, 0]);
        assert!(parse_color("ff8000").is_err());
        assert!(parse_color("#ff80zz").is_err());
    }
}
