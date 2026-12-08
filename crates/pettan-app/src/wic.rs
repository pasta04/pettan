//! The OS-independent half of the WIC codec (spec 05 §9): format decisions, pixel packing,
//! orientation and the "codec missing" guidance. The COM calls are in `win/wic.rs`.

use pettan_core::codec::{EncodeBuffer, EncodePixel, FileFormat};
use pettan_core::image::PixelFormat;
use std::path::Path;

/// A Microsoft Store extension that adds a decoder (spec 05 §9.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodecHint {
    /// Product name(s) as shown in the message, quotes included.
    pub label: &'static str,
    pub store_id: &'static str,
}

const RAW: CodecHint = CodecHint {
    label: "\"Raw Image Extension\"",
    store_id: "9NCTDW2W1BH8",
};
const HEIF: CodecHint = CodecHint {
    label: "\"HEIF Image Extensions\"(および \"HEVC Video Extensions\")",
    store_id: "9PMMSR1CGPWG",
};
const AVIF: CodecHint = CodecHint {
    label: "\"AV1 Video Extension\"",
    store_id: "9MVZQVXJBQ9V",
};
const WEBP: CodecHint = CodecHint {
    label: "\"WebP Image Extensions\"",
    store_id: "9PG2DK419DRG",
};

/// Lower-case extension without the dot.
pub fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// The extension that would add a decoder for `path`, if its type is one of spec 05 §9.3.
pub fn codec_hint(path: &Path) -> Option<CodecHint> {
    if extension(path) == "avif" {
        return Some(AVIF);
    }
    match FileFormat::from_path(path) {
        FileFormat::Raw => Some(RAW),
        FileFormat::Heif => Some(HEIF),
        FileFormat::Webp => Some(WEBP),
        _ => None,
    }
}

pub fn store_url(hint: CodecHint) -> String {
    format!("ms-windows-store://pdp/?ProductId={}", hint.store_id)
}

pub fn codec_missing_message(hint: CodecHint) -> String {
    format!(
        "この形式を開くには Microsoft Store の {} が必要です。 {}",
        hint.label,
        store_url(hint)
    )
}

/// Whether a decoder's `GetFileExtensions` list (".jpg,.jpeg,…") includes `ext` (no dot).
pub fn extension_list_contains(list: &str, ext: &str) -> bool {
    list.split([',', ';'])
        .map(|e| e.trim().trim_start_matches('.'))
        .any(|e| !e.is_empty() && e.eq_ignore_ascii_case(ext))
}

/// The pattern of the open dialog's "画像ファイル" filter ("*.bmp;*.jpg;…") from the
/// decoders' extension lists, sorted and without duplicates (spec 05 §7.6).
pub fn image_filter_pattern(lists: &[String]) -> String {
    let mut exts: Vec<String> = lists
        .iter()
        .flat_map(|l| l.split([',', ';']))
        .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .collect();
    exts.sort();
    exts.dedup();
    exts.iter()
        .map(|e| format!("*.{e}"))
        .collect::<Vec<_>>()
        .join(";")
}

/// What a source pixel format holds, as far as the conversion target is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// Gray or black-and-white with this many bits per pixel.
    Gray { bits: u32 },
    /// Anything else, including palettes, with this many bits per channel.
    Color { bits_per_channel: u32 },
}

/// The conversion target of spec 05 §9.1 step 2.
pub fn decode_target(kind: SourceKind) -> PixelFormat {
    match kind {
        SourceKind::Gray { bits } if bits <= 8 => PixelFormat::Gray8,
        SourceKind::Gray { .. } => PixelFormat::Gray16,
        SourceKind::Color { bits_per_channel } if bits_per_channel > 8 => PixelFormat::Rgba16,
        SourceKind::Color { .. } => PixelFormat::Rgba8,
    }
}

/// EXIF orientation as WIC's flip-rotator applies it: rotate clockwise first, then mirror.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Orientation {
    /// 0, 90, 180 or 270 degrees clockwise.
    pub rotate: u32,
    pub flip_horizontal: bool,
}

impl Orientation {
    /// From the EXIF value 1..=8; anything else means "as stored".
    pub fn from_exif(v: u16) -> Orientation {
        let (rotate, flip_horizontal) = match v {
            2 => (0, true),
            3 => (180, false),
            4 => (180, true),
            5 => (90, true),
            6 => (90, false),
            7 => (270, true),
            8 => (270, false),
            _ => (0, false),
        };
        Orientation {
            rotate,
            flip_horizontal,
        }
    }

    pub fn is_identity(self) -> bool {
        self.rotate == 0 && !self.flip_horizontal
    }

    pub fn swaps_axes(self) -> bool {
        self.rotate % 180 == 90
    }

    /// Where stored pixel (x, y) of a `w`×`h` image ends up.
    pub fn map(self, x: u32, y: u32, w: u32, h: u32) -> (u32, u32) {
        let (x, y, w) = match self.rotate {
            90 => (h - 1 - y, x, h),
            180 => (w - 1 - x, h - 1 - y, w),
            270 => (y, w - 1 - x, h),
            _ => (x, y, w),
        };
        if self.flip_horizontal {
            (w - 1 - x, y)
        } else {
            (x, y)
        }
    }
}

/// Reduction factors of a scaled decode (`IWICBitmapSourceTransform`; WIC's JPEG decoder
/// scales by 1/2, 1/4 and 1/8 while decoding), largest first (spec 05 §9.4).
pub const PREVIEW_DENOMINATORS: [u32; 3] = [8, 4, 2];

/// Images with fewer pixels get no preview: their full decode takes about as long as the
/// preview would, and the second decode would only compete with it (spec 05 §9.4).
pub const PREVIEW_MIN_PIXELS: u64 = 4_000_000;

/// The size to ask a scaled decode for, in the file's stored orientation, or `None` when the
/// image gets no preview (spec 05 §9.4). The preview is the smallest reduction that still
/// has at least as many pixels as the new tab shows at its starting (fit) zoom, so that it
/// looks the same as the full render until that arrives. `fit` is the canvas viewport.
pub fn preview_request(stored: (u32, u32), orientation: Orientation, fit: (u32, u32)) -> Option<(u32, u32)> {
    let (w, h) = stored;
    if w == 0 || h == 0 || fit.0 == 0 || fit.1 == 0 || (w as u64 * h as u64) < PREVIEW_MIN_PIXELS {
        return None;
    }
    let (ow, oh) = if orientation.swaps_axes() { (h, w) } else { (w, h) };
    // The zoom of a new tab is at most this (spec 05 §5: fit, never above 100%).
    let zoom = (fit.0 as f64 / ow as f64).min(fit.1 as f64 / oh as f64).min(1.0);
    let d = PREVIEW_DENOMINATORS
        .into_iter()
        .find(|&d| d as f64 * zoom <= 1.0 + 1e-9)?;
    Some((w.div_ceil(d), h.div_ceil(d)))
}

/// DPI from the file, or 96 when missing or absurd (spec 05 §9.1 step 5).
pub fn sanitize_dpi(v: f64) -> f64 {
    if v.is_finite() && (1.0..=100_000.0).contains(&v) {
        v
    } else {
        96.0
    }
}

/// WIC pixel layouts the encoder is given (spec 05 §9.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WicLayout {
    BlackWhite,
    Gray8,
    Gray16,
    Bgr24,
    Rgb24,
    Rgb48,
    Bgra32,
    Rgba64,
}

pub fn encode_layout(pixel: EncodePixel, format: FileFormat) -> WicLayout {
    match pixel {
        EncodePixel::Bilevel => WicLayout::BlackWhite,
        EncodePixel::Gray8 => WicLayout::Gray8,
        EncodePixel::Gray16 => WicLayout::Gray16,
        EncodePixel::Rgb8 if format == FileFormat::Tiff => WicLayout::Rgb24,
        EncodePixel::Rgb8 => WicLayout::Bgr24,
        EncodePixel::Rgb16 => WicLayout::Rgb48,
        EncodePixel::Rgba8 => WicLayout::Bgra32,
        EncodePixel::Rgba16 => WicLayout::Rgba64,
    }
}

/// Repacks the core's buffer into `layout`. Returns the bytes and the row stride.
/// 16-bit samples stay native-endian, which is what WIC expects on Windows.
pub fn pack(buf: &EncodeBuffer, layout: WicLayout) -> (Vec<u8>, usize) {
    let (w, h) = (buf.width as usize, buf.height as usize);
    match layout {
        WicLayout::BlackWhite => {
            // 1 bit per pixel, most significant bit first, 1 = white; rows padded to bytes.
            let stride = w.div_ceil(8);
            let mut out = vec![0u8; stride * h];
            for (y, row) in buf.data.chunks_exact(w.max(1)).take(h).enumerate() {
                for (x, &v) in row.iter().enumerate() {
                    if v >= 128 {
                        out[y * stride + x / 8] |= 0x80 >> (x % 8);
                    }
                }
            }
            (out, stride)
        }
        WicLayout::Bgr24 | WicLayout::Bgra32 => {
            let n = if layout == WicLayout::Bgr24 { 3 } else { 4 };
            let mut out = buf.data.clone();
            for px in out.chunks_exact_mut(n) {
                px.swap(0, 2);
            }
            (out, w * n)
        }
        _ => (buf.data.clone(), w * buf.pixel.bytes_per_pixel()),
    }
}

/// TIFF compression of spec 02 §7 step 5 / 05 §9.2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TiffCompression {
    Ccitt4,
    Lzw,
}

pub fn tiff_compression(pixel: EncodePixel) -> TiffCompression {
    if pixel == EncodePixel::Bilevel {
        TiffCompression::Ccitt4
    } else {
        TiffCompression::Lzw
    }
}

/// EXIF is carried over only from a JPEG into a JPEG (spec 05 §9.2).
pub fn carries_exif(source: &Path, format: FileFormat) -> bool {
    format == FileFormat::Jpeg && FileFormat::from_path(source) == FileFormat::Jpeg
}

/// Inserts a minimal EXIF APP1 segment holding only `orientation` after the SOI marker (and
/// the JFIF APP0 segment, if any) of a JPEG. Lets the tests make files with any orientation
/// without an EXIF writer.
#[cfg(test)]
pub(crate) fn with_exif_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
    assert_eq!(&jpeg[..2], &[0xFF, 0xD8], "not a JPEG");
    // TIFF header (little-endian) + IFD0 with one entry: 0x0112 SHORT 1 = orientation.
    let mut tiff = vec![b'I', b'I', 42, 0, 8, 0, 0, 0];
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&0x0112u16.to_le_bytes());
    tiff.extend_from_slice(&3u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&orientation.to_le_bytes());
    tiff.extend_from_slice(&[0, 0]);
    tiff.extend_from_slice(&0u32.to_le_bytes()); // no next IFD
    let mut payload = b"Exif\0\0".to_vec();
    payload.extend_from_slice(&tiff);
    // JFIF wants its APP0 first; keep it there.
    let at = if jpeg[2..4] == [0xFF, 0xE0] {
        4 + u16::from_be_bytes([jpeg[4], jpeg[5]]) as usize
    } else {
        2
    };
    let mut out = jpeg[..at].to_vec();
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&payload);
    out.extend_from_slice(&jpeg[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_and_messages() {
        assert_eq!(codec_hint(Path::new("a.HEIC")).unwrap().store_id, "9PMMSR1CGPWG");
        assert_eq!(codec_hint(Path::new("a.arw")).unwrap().store_id, "9NCTDW2W1BH8");
        assert_eq!(codec_hint(Path::new("a.cr3")), Some(RAW));
        assert_eq!(codec_hint(Path::new("a.avif")), Some(AVIF));
        assert_eq!(codec_hint(Path::new("a.webp")), Some(WEBP));
        assert_eq!(codec_hint(Path::new("a.xyz")), None);
        assert_eq!(codec_hint(Path::new("a.jpg")), None);
        assert_eq!(
            codec_missing_message(RAW),
            "この形式を開くには Microsoft Store の \"Raw Image Extension\" が必要です。 \
             ms-windows-store://pdp/?ProductId=9NCTDW2W1BH8"
        );
        assert!(codec_missing_message(HEIF)
            .contains("\"HEIF Image Extensions\"(および \"HEVC Video Extensions\") が必要です"));
    }

    #[test]
    fn extension_lists() {
        assert!(extension_list_contains(".jpeg,.jpe,.jpg,.jfif,.exif", "jpg"));
        assert!(extension_list_contains(".HEIC, .heif", "heic"));
        assert!(!extension_list_contains(".jpeg,.jpg", "jp"));
        assert!(!extension_list_contains("", "heic"));
    }

    #[test]
    fn open_dialog_filter() {
        let lists = vec![
            ".jpeg,.jpe,.jpg".to_string(),
            ".PNG".into(),
            ".jpg; .tif,.tiff".into(),
            "".into(),
        ];
        assert_eq!(
            image_filter_pattern(&lists),
            "*.jpe;*.jpeg;*.jpg;*.png;*.tif;*.tiff"
        );
        assert_eq!(image_filter_pattern(&[]), "");
    }

    #[test]
    fn decode_targets() {
        assert_eq!(decode_target(SourceKind::Gray { bits: 1 }), PixelFormat::Gray8);
        assert_eq!(decode_target(SourceKind::Gray { bits: 8 }), PixelFormat::Gray8);
        assert_eq!(decode_target(SourceKind::Gray { bits: 16 }), PixelFormat::Gray16);
        assert_eq!(decode_target(SourceKind::Gray { bits: 32 }), PixelFormat::Gray16);
        let c = |b| SourceKind::Color { bits_per_channel: b };
        assert_eq!(decode_target(c(8)), PixelFormat::Rgba8);
        assert_eq!(decode_target(c(2)), PixelFormat::Rgba8);
        assert_eq!(decode_target(c(16)), PixelFormat::Rgba16);
        assert_eq!(decode_target(c(32)), PixelFormat::Rgba16);
    }

    /// Where the top-left stored pixel lands, per the EXIF definitions of 1..=8.
    #[test]
    fn orientation_moves_corners_as_exif_says() {
        let (w, h) = (4, 2);
        let expect = [
            (1, (0, 0), false),
            (2, (3, 0), false),
            (3, (3, 1), false),
            (4, (0, 1), false),
            (5, (0, 0), true),
            (6, (1, 0), true),
            (7, (1, 3), true),
            (8, (0, 3), true),
        ];
        for (v, corner, swap) in expect {
            let o = Orientation::from_exif(v);
            assert_eq!(o.map(0, 0, w, h), corner, "orientation {v}");
            assert_eq!(o.swaps_axes(), swap, "orientation {v}");
        }
        // Transpose (5) keeps the diagonal; transverse (7) keeps the anti-diagonal.
        assert_eq!(Orientation::from_exif(5).map(3, 1, w, h), (1, 3));
        assert_eq!(Orientation::from_exif(7).map(3, 1, w, h), (0, 0));
        assert!(Orientation::from_exif(0).is_identity());
        assert!(Orientation::from_exif(9).is_identity());
    }

    #[test]
    fn preview_sizes() {
        let up = Orientation::from_exif(1);
        // 24 MP on a 1068×842 viewport: fit zoom ≈ 0.178, so 1/4 (1500×1000) is the smallest
        // reduction that is still sharp; 1/8 (750 px wide) would be blurred.
        assert_eq!(preview_request((6000, 4000), up, (1068, 842)), Some((1500, 1000)));
        // A small screen allows 1/8; sizes round up like the decoder's.
        assert_eq!(preview_request((6001, 4001), up, (700, 500)), Some((751, 501)));
        // Portrait by EXIF: the oriented size decides the zoom, the stored size is returned.
        let rotated = Orientation::from_exif(6);
        assert_eq!(
            preview_request((6000, 4000), rotated, (1068, 842)),
            Some((1500, 1000))
        );
        assert_eq!(
            preview_request((6000, 4000), rotated, (2000, 6000)),
            Some((3000, 2000))
        );
        // Shown at more than 1/2: a preview would hardly be faster than the full decode.
        assert_eq!(preview_request((6000, 4000), up, (3500, 3000)), None);
        // Small images are decoded in full right away.
        assert_eq!(preview_request((2000, 1500), up, (100, 100)), None);
        assert_eq!(preview_request((6000, 4000), up, (0, 842)), None);
        assert_eq!(preview_request((0, 4000), up, (100, 100)), None);
        // Exactly 1/8 of the size is still sharp at zoom 1/8.
        assert_eq!(preview_request((8000, 4000), up, (1000, 1000)), Some((1000, 500)));
    }

    #[test]
    fn dpi_sanitising() {
        assert_eq!(sanitize_dpi(300.0), 300.0);
        assert_eq!(sanitize_dpi(0.0), 96.0);
        assert_eq!(sanitize_dpi(f64::NAN), 96.0);
        assert_eq!(sanitize_dpi(1e9), 96.0);
    }

    #[test]
    fn layouts_and_packing() {
        assert_eq!(
            encode_layout(EncodePixel::Rgb8, FileFormat::Jpeg),
            WicLayout::Bgr24
        );
        assert_eq!(
            encode_layout(EncodePixel::Rgb8, FileFormat::Tiff),
            WicLayout::Rgb24
        );
        assert_eq!(
            encode_layout(EncodePixel::Rgba16, FileFormat::Png),
            WicLayout::Rgba64
        );

        let bw = EncodeBuffer {
            width: 10,
            height: 2,
            pixel: EncodePixel::Bilevel,
            data: [vec![255, 0, 0, 0, 0, 0, 0, 255, 255, 0], vec![0; 10]].concat(),
        };
        let (out, stride) = pack(&bw, WicLayout::BlackWhite);
        assert_eq!(stride, 2);
        assert_eq!(out, vec![0b1000_0001, 0b1000_0000, 0, 0]);

        let rgba = EncodeBuffer {
            width: 2,
            height: 1,
            pixel: EncodePixel::Rgba8,
            data: vec![1, 2, 3, 4, 5, 6, 7, 8],
        };
        assert_eq!(pack(&rgba, WicLayout::Bgra32), (vec![3, 2, 1, 4, 7, 6, 5, 8], 8));
        let rgb = EncodeBuffer {
            width: 1,
            height: 1,
            pixel: EncodePixel::Rgb8,
            data: vec![1, 2, 3],
        };
        assert_eq!(pack(&rgb, WicLayout::Bgr24), (vec![3, 2, 1], 3));
        assert_eq!(pack(&rgb, WicLayout::Rgb24), (vec![1, 2, 3], 3));
        let g16 = EncodeBuffer {
            width: 3,
            height: 1,
            pixel: EncodePixel::Gray16,
            data: vec![0; 6],
        };
        assert_eq!(pack(&g16, WicLayout::Gray16).1, 6);
    }

    #[test]
    fn tiff_and_exif_rules() {
        assert_eq!(tiff_compression(EncodePixel::Bilevel), TiffCompression::Ccitt4);
        assert_eq!(tiff_compression(EncodePixel::Gray16), TiffCompression::Lzw);
        assert!(carries_exif(Path::new("a.JPG"), FileFormat::Jpeg));
        assert!(!carries_exif(Path::new("a.tif"), FileFormat::Jpeg));
        assert!(!carries_exif(Path::new("a.jpg"), FileFormat::Tiff));
    }

    /// The EXIF test helper is read by an independent decoder (the image crate) as intended.
    #[test]
    fn exif_helper_is_understood_by_the_image_crate() {
        use pettan_core::codec::{Codec, EncodeOptions, ImageCrateCodec};
        let (w, h) = (32u32, 16u32);
        // White 8×8 block in the top-left corner, black elsewhere.
        let mut data = vec![0u8; (w * h * 3) as usize];
        for y in 0..8 {
            for x in 0..8 {
                let i = ((y * w + x) * 3) as usize;
                data[i..i + 3].copy_from_slice(&[255, 255, 255]);
            }
        }
        let buf = EncodeBuffer {
            width: w,
            height: h,
            pixel: EncodePixel::Rgb8,
            data,
        };
        let opts = EncodeOptions {
            format: FileFormat::Jpeg,
            quality: 95,
            dpi: (96.0, 96.0),
            icc: None,
            metadata_from: None,
        };
        let jpeg = ImageCrateCodec.encode_memory(&buf, &opts).unwrap();
        let dir = std::env::temp_dir().join(format!("pettan-exif-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for v in 1..=8u16 {
            let path = dir.join(format!("o{v}.jpg"));
            std::fs::write(&path, with_exif_orientation(&jpeg, v)).unwrap();
            let d = ImageCrateCodec.decode_file(&path).unwrap();
            let o = Orientation::from_exif(v);
            let (ew, eh) = if o.swaps_axes() { (h, w) } else { (w, h) };
            assert_eq!((d.image.width, d.image.height), (ew, eh), "orientation {v}");
            // The centre of the white block lands where Orientation::map says.
            let (cx, cy) = o.map(4, 4, w, h);
            assert!(d.image.sample(cx, cy, 0) > 200, "orientation {v}");
            let (fx, fy) = o.map(w - 4, h - 4, w, h);
            assert!(d.image.sample(fx, fy, 0) < 50, "orientation {v}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
