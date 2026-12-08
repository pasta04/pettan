//! Round trips through the real WIC codecs (spec 08 T4-2). Windows only; run by
//! `cargo test -p pettan-app` on the Windows CI.

use super::*;
use crate::wic::with_exif_orientation;
use pettan_core::codec::EncodePixel;
use pettan_core::command::Command;
use pettan_core::history::Origin;
use pettan_core::session::Session;
use std::path::PathBuf;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        let p = std::env::temp_dir().join(format!("pettan-wic-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn opts(format: FileFormat) -> EncodeOptions {
    EncodeOptions {
        format,
        quality: 95,
        dpi: (96.0, 96.0),
        icc: None,
        metadata_from: None,
    }
}

/// A deterministic gradient in the given layout (16-bit samples use the full range).
fn buffer(pixel: EncodePixel, w: u32, h: u32) -> EncodeBuffer {
    let mut data = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let v = (x * 255 / (w - 1).max(1)) as u8;
            let u = (y * 255 / (h - 1).max(1)) as u8;
            let v16 = (x * 65535 / (w - 1).max(1)) as u16;
            let u16_ = (y * 65535 / (h - 1).max(1)) as u16;
            match pixel {
                EncodePixel::Bilevel => data.push(if (x / 3 + y / 2) % 2 == 0 { 0 } else { 255 }),
                EncodePixel::Gray8 => data.push(v),
                EncodePixel::Gray16 => data.extend_from_slice(&v16.to_ne_bytes()),
                EncodePixel::Rgb8 => data.extend_from_slice(&[v, u, 128]),
                EncodePixel::Rgba8 => data.extend_from_slice(&[v, u, 128, 200]),
                EncodePixel::Rgb16 => {
                    for s in [v16, u16_, 40000] {
                        data.extend_from_slice(&s.to_ne_bytes());
                    }
                }
                EncodePixel::Rgba16 => {
                    for s in [v16, u16_, 40000, 50000] {
                        data.extend_from_slice(&s.to_ne_bytes());
                    }
                }
            }
        }
    }
    EncodeBuffer {
        width: w,
        height: h,
        pixel,
        data,
    }
}

/// Sample `c` of pixel (x, y) of the encode buffer, widened to 16 bits.
fn expected(buf: &EncodeBuffer, x: u32, y: u32, c: usize) -> u16 {
    let i = (y * buf.width + x) as usize;
    let b8 = |k: usize| buf.data[k] as u16 * 257;
    let b16 = |k: usize| u16::from_ne_bytes([buf.data[k], buf.data[k + 1]]);
    match buf.pixel {
        EncodePixel::Bilevel | EncodePixel::Gray8 => b8(i),
        EncodePixel::Gray16 => b16(i * 2),
        EncodePixel::Rgb8 if c == 3 => 65535,
        EncodePixel::Rgb8 => b8(i * 3 + c),
        EncodePixel::Rgba8 => b8(i * 4 + c),
        EncodePixel::Rgb16 if c == 3 => 65535,
        EncodePixel::Rgb16 => b16((i * 3 + c) * 2),
        EncodePixel::Rgba16 => b16((i * 4 + c) * 2),
    }
}

fn decoded_sample16(img: &Image, x: u32, y: u32, c: usize) -> u16 {
    let s = img.sample(x, y, c.min(img.format.channels() - 1));
    if img.format.is_16bit() {
        s
    } else {
        s * 257
    }
}

/// The pixel format actually stored in the file, as WIC reports it.
fn stored_format(path: &Path) -> GUID {
    let f = factory().unwrap();
    let d = open_decoder(&f, path).unwrap();
    unsafe { d.GetFrame(0).unwrap().GetPixelFormat().unwrap() }
}

fn roundtrip(dir: &TempDir, format: FileFormat, pixel: EncodePixel) -> (EncodeBuffer, Decoded, PathBuf) {
    let buf = buffer(pixel, 37, 23);
    let path = dir.path(&format!("{pixel:?}.{}", format.extension()));
    let n = WicCodec.encode_file(&buf, &opts(format), &path).unwrap();
    assert_eq!(n, std::fs::metadata(&path).unwrap().len());
    let d = WicCodec.decode_file(&path).unwrap();
    assert_eq!((d.image.width, d.image.height), (37, 23), "{format:?} {pixel:?}");
    assert_eq!(d.format, format);
    (buf, d, path)
}

fn assert_lossless(buf: &EncodeBuffer, d: &Decoded, what: &str) {
    let channels = d.image.format.channels();
    for y in 0..buf.height {
        for x in 0..buf.width {
            for c in 0..channels {
                assert_eq!(
                    decoded_sample16(&d.image, x, y, c),
                    expected(buf, x, y, c),
                    "{what} at ({x}, {y}) channel {c}"
                );
            }
        }
    }
}

#[test]
fn png_and_tiff_round_trips_are_lossless() {
    let dir = TempDir::new("lossless");
    let cases = [
        (
            EncodePixel::Bilevel,
            PixelFormat::Gray8,
            GUID_WICPixelFormatBlackWhite,
        ),
        (
            EncodePixel::Gray8,
            PixelFormat::Gray8,
            GUID_WICPixelFormat8bppGray,
        ),
        (
            EncodePixel::Gray16,
            PixelFormat::Gray16,
            GUID_WICPixelFormat16bppGray,
        ),
        (EncodePixel::Rgb8, PixelFormat::Rgba8, GUID_NULL_MARKER),
        (EncodePixel::Rgba8, PixelFormat::Rgba8, GUID_NULL_MARKER),
        (
            EncodePixel::Rgb16,
            PixelFormat::Rgba16,
            GUID_WICPixelFormat48bppRGB,
        ),
        (
            EncodePixel::Rgba16,
            PixelFormat::Rgba16,
            GUID_WICPixelFormat64bppRGBA,
        ),
    ];
    for format in [FileFormat::Png, FileFormat::Tiff] {
        for (pixel, decoded_as, stored) in cases {
            let (buf, d, path) = roundtrip(&dir, format, pixel);
            let what = format!("{format:?} {pixel:?}");
            assert_eq!(d.image.format, decoded_as, "{what}");
            assert_lossless(&buf, &d, &what);
            if stored != GUID_NULL_MARKER {
                assert_eq!(stored_format(&path), stored, "{what}: stored pixel format");
            }
            assert_eq!(WicCodec.stored_bit_depth(pixel, format), pixel.bit_depth());
        }
    }
}

/// Formats whose stored GUID the test does not pin down (encoders may pick BGR or RGB).
const GUID_NULL_MARKER: GUID = GUID::zeroed();

#[test]
fn jpeg_round_trips_are_close() {
    let dir = TempDir::new("jpeg");
    for (pixel, decoded_as) in [
        (EncodePixel::Gray8, PixelFormat::Gray8),
        (EncodePixel::Rgb8, PixelFormat::Rgba8),
    ] {
        let (buf, d, _) = roundtrip(&dir, FileFormat::Jpeg, pixel);
        assert_eq!(d.image.format, decoded_as);
        let mut worst = 0i32;
        for y in 0..buf.height {
            for x in 0..buf.width {
                for c in 0..d.image.format.channels().min(3) {
                    let a = decoded_sample16(&d.image, x, y, c) as i32 / 257;
                    let b = expected(&buf, x, y, c) as i32 / 257;
                    worst = worst.max((a - b).abs());
                }
            }
        }
        assert!(worst <= 24, "{pixel:?}: max error {worst}");
    }
    let bytes = WicCodec
        .encode_memory(&buffer(EncodePixel::Rgb8, 8, 8), &opts(FileFormat::Jpeg))
        .unwrap();
    assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
}

#[test]
fn dpi_is_written_and_read() {
    let dir = TempDir::new("dpi");
    for format in [FileFormat::Png, FileFormat::Tiff, FileFormat::Jpeg] {
        let path = dir.path(&format!("dpi.{}", format.extension()));
        let mut o = opts(format);
        o.dpi = (300.0, 150.0);
        WicCodec
            .encode_file(&buffer(EncodePixel::Gray8, 8, 8), &o, &path)
            .unwrap();
        let d = WicCodec.decode_file(&path).unwrap();
        assert!((d.dpi.0 - 300.0).abs() < 0.5, "{format:?} {:?}", d.dpi);
        assert!((d.dpi.1 - 150.0).abs() < 0.5, "{format:?} {:?}", d.dpi);
    }
}

/// A 32×16 JPEG, white 8×8 block in the top-left corner, black elsewhere.
fn corner_jpeg() -> (Vec<u8>, u32, u32) {
    let (w, h) = (32u32, 16u32);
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
    (
        WicCodec.encode_memory(&buf, &opts(FileFormat::Jpeg)).unwrap(),
        w,
        h,
    )
}

#[test]
fn exif_orientation_is_applied() {
    let dir = TempDir::new("orientation");
    let (jpeg, w, h) = corner_jpeg();
    for v in 1..=8u16 {
        let path = dir.path(&format!("o{v}.jpg"));
        std::fs::write(&path, with_exif_orientation(&jpeg, v)).unwrap();
        let d = WicCodec.decode_file(&path).unwrap();
        let o = Orientation::from_exif(v);
        let (ew, eh) = if o.swaps_axes() { (h, w) } else { (w, h) };
        assert_eq!((d.image.width, d.image.height), (ew, eh), "orientation {v}");
        let (cx, cy) = o.map(4, 4, w, h);
        assert!(
            d.image.sample(cx, cy, 0) > 200,
            "orientation {v}: block not at ({cx}, {cy})"
        );
        let (fx, fy) = o.map(w - 4, h - 4, w, h);
        assert!(d.image.sample(fx, fy, 0) < 50, "orientation {v}");
    }
}

/// A 2400×1800 RGB image (4.3 MP, enough for a preview): white 400×400 block in the
/// top-left corner, dark grey elsewhere.
fn big_corner_buffer() -> EncodeBuffer {
    let (w, h) = (2400u32, 1800u32);
    let mut data = vec![40u8; (w * h * 3) as usize];
    for y in 0..400 {
        let row = (y * w * 3) as usize;
        data[row..row + 400 * 3].fill(255);
    }
    EncodeBuffer {
        width: w,
        height: h,
        pixel: EncodePixel::Rgb8,
        data,
    }
}

/// Spec 05 §9.4: the scaled decode of a JPEG, oriented like the full decode.
#[test]
fn jpeg_preview_is_a_scaled_oriented_decode() {
    let dir = TempDir::new("preview");
    let buf = big_corner_buffer();
    let (w, h) = (buf.width, buf.height);
    let jpeg = WicCodec.encode_memory(&buf, &opts(FileFormat::Jpeg)).unwrap();
    for v in [1u16, 3, 6, 8] {
        let path = dir.path(&format!("p{v}.jpg"));
        std::fs::write(&path, with_exif_orientation(&jpeg, v)).unwrap();
        let o = Orientation::from_exif(v);
        let (fw, fh) = if o.swaps_axes() { (h, w) } else { (w, h) };
        // A viewport that shows the image at 1/8 (300 px for 2400).
        let fit = (fw / 8, fh / 8);
        let p = WicCodec
            .decode_preview(&path, fit)
            .unwrap_or_else(|| panic!("orientation {v}: no preview"));
        assert!(p.is_valid(), "orientation {v}");
        assert_eq!((p.full_width, p.full_height), (fw, fh), "orientation {v}");
        assert_eq!((p.width, p.height), (fw / 8, fh / 8), "orientation {v}");
        let px = |x: u32, y: u32| p.pixels[((y * p.width + x) * 4) as usize];
        let (cx, cy) = o.map(200, 200, w, h);
        assert!(
            px(cx / 8, cy / 8) > 200,
            "orientation {v}: block not at ({cx}, {cy})"
        );
        let (dx, dy) = o.map(w - 200, h - 200, w, h);
        assert!(px(dx / 8, dy / 8) < 80, "orientation {v}");
        // Opaque: premultiplied alpha is full.
        assert_eq!(p.pixels[3], 255);
    }
    // Shown larger than 1/2: the full decode is just as quick, so no preview.
    let path = dir.path("p1.jpg");
    assert!(WicCodec.decode_preview(&path, (2000, 1500)).is_none());
    // No reduced decode for PNG; small images and missing files give none either.
    let png = dir.path("p.png");
    WicCodec.encode_file(&buf, &opts(FileFormat::Png), &png).unwrap();
    assert!(WicCodec.decode_preview(&png, (300, 225)).is_none());
    let small = dir.path("small.jpg");
    let (corner, _, _) = corner_jpeg();
    std::fs::write(&small, corner).unwrap();
    assert!(WicCodec.decode_preview(&small, (4, 2)).is_none());
    assert!(WicCodec
        .decode_preview(&dir.path("missing.jpg"), (300, 225))
        .is_none());
}

#[test]
fn exif_is_carried_over_into_jpeg_with_orientation_reset() {
    let dir = TempDir::new("carry");
    let (jpeg, w, h) = corner_jpeg();
    let src = dir.path("src.jpg");
    std::fs::write(&src, with_exif_orientation(&jpeg, 6)).unwrap();
    let d = WicCodec.decode_file(&src).unwrap();
    assert_eq!((d.image.width, d.image.height), (h, w));

    // Export the upright pixels with metadata from the source.
    let upright = buffer(EncodePixel::Rgb8, h, w);
    let out = dir.path("out.jpg");
    let mut o = opts(FileFormat::Jpeg);
    o.metadata_from = Some(src.clone());
    WicCodec.encode_file(&upright, &o, &out).unwrap();
    let f = factory().unwrap();
    let frame = unsafe { open_decoder(&f, &out).unwrap().GetFrame(0).unwrap() };
    assert_eq!(read_orientation(&frame), 1);
    let back = WicCodec.decode_file(&out).unwrap();
    assert_eq!((back.image.width, back.image.height), (h, w), "not rotated twice");

    // TIFF output never takes the source's EXIF.
    let tif = dir.path("out.tif");
    let mut o = opts(FileFormat::Tiff);
    o.metadata_from = Some(src);
    WicCodec.encode_file(&upright, &o, &tif).unwrap();
    assert_eq!(WicCodec.decode_file(&tif).unwrap().image.width, h);
}

#[test]
fn unknown_and_broken_files() {
    let dir = TempDir::new("broken");
    let garbage = b"this is not an image at all, just some bytes".repeat(20);

    let xyz = dir.path("a.xyz");
    std::fs::write(&xyz, &garbage).unwrap();
    assert_eq!(
        WicCodec.decode_file(&xyz).unwrap_err().code,
        ErrorCode::UnsupportedFormat
    );

    // Which one depends on whether the runner has the HEIF extension (spec 08 T4-2).
    let heic = dir.path("a.heic");
    std::fs::write(&heic, &garbage).unwrap();
    let e = WicCodec.decode_file(&heic).unwrap_err();
    assert!(
        matches!(e.code, ErrorCode::CodecMissing | ErrorCode::UnsupportedFormat),
        "{e}"
    );
    if e.code == ErrorCode::CodecMissing {
        assert!(
            e.message
                .contains("ms-windows-store://pdp/?ProductId=9PMMSR1CGPWG"),
            "{e}"
        );
    }

    let truncated = dir.path("t.png");
    let mut png = Vec::new();
    {
        let (buf, _, path) = roundtrip(&dir, FileFormat::Png, EncodePixel::Rgb8);
        drop(buf);
        png.extend_from_slice(&std::fs::read(path).unwrap()[..40]);
    }
    std::fs::write(&truncated, &png).unwrap();
    assert_eq!(
        WicCodec.decode_file(&truncated).unwrap_err().code,
        ErrorCode::UnsupportedFormat
    );

    let missing = dir.path("missing.png");
    assert_eq!(
        WicCodec.decode_file(&missing).unwrap_err().code,
        ErrorCode::NotFound
    );
}

/// `open_image` and `export` through the session, as `App::dispatch` runs them.
#[test]
fn session_open_and_export_with_wic() {
    let dir = TempDir::new("session");
    let src = dir.path("in.png");
    WicCodec
        .encode_file(&buffer(EncodePixel::Rgb16, 40, 30), &opts(FileFormat::Png), &src)
        .unwrap();
    let mut s = Session::new();
    let run = |s: &mut Session, v: serde_json::Value| {
        s.execute_blocking(Command::from_json(v).unwrap(), Origin::Ui, &WicCodec)
    };
    let out = run(&mut s, serde_json::json!({"type": "open_image", "path": src})).unwrap();
    assert_eq!(out.json["document"]["layers"][0]["bit_depth"], 16);

    let tif = dir.path("o16.tif");
    let out = run(&mut s, serde_json::json!({"type": "export", "path": tif})).unwrap();
    assert_eq!(out.json["bit_depth"], 16);
    assert_eq!(stored_format(&tif), GUID_WICPixelFormat48bppRGB);

    run(
        &mut s,
        serde_json::json!({"type": "set_adjustments", "values": {"binarize": {"enabled": true}}}),
    )
    .unwrap();
    let png = dir.path("o1.png");
    let out = run(
        &mut s,
        serde_json::json!({"type": "export", "path": png, "bit_depth": 1}),
    )
    .unwrap();
    assert_eq!(out.json["bit_depth"], 1);
    assert_eq!(stored_format(&png), GUID_WICPixelFormatBlackWhite);

    let jpg = dir.path("o.jpg");
    let out = run(
        &mut s,
        serde_json::json!({"type": "export", "path": jpg, "quality": 80}),
    )
    .unwrap();
    assert_eq!(out.json["format"], "jpeg");
    assert_eq!(WicCodec.decode_file(&jpg).unwrap().format, FileFormat::Jpeg);
}
