//! File formats and the codec interface (spec 02 §8).

use crate::error::{Error, Result};
use crate::image::Image;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileFormat {
    Jpeg,
    Png,
    Tiff,
    Bmp,
    Webp,
    Heif,
    Raw,
    Other,
}

impl FileFormat {
    /// Format implied by a file extension (case-insensitive).
    pub fn from_path(path: &Path) -> FileFormat {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "jpg" | "jpeg" | "jpe" | "jfif" => FileFormat::Jpeg,
            "png" => FileFormat::Png,
            "tif" | "tiff" => FileFormat::Tiff,
            "bmp" | "dib" => FileFormat::Bmp,
            "webp" => FileFormat::Webp,
            "heic" | "heif" | "hif" => FileFormat::Heif,
            "arw" | "dng" | "cr2" | "cr3" | "nef" | "nrw" | "raf" | "orf" | "rw2" | "pef" | "srw" | "sr2" => {
                FileFormat::Raw
            }
            _ => FileFormat::Other,
        }
    }

    /// Formats `export` can write, by the name used in commands.
    pub fn from_export_name(name: &str) -> Option<FileFormat> {
        match name {
            "jpeg" => Some(FileFormat::Jpeg),
            "png" => Some(FileFormat::Png),
            "tiff" => Some(FileFormat::Tiff),
            _ => None,
        }
    }

    pub fn export_name(self) -> &'static str {
        match self {
            FileFormat::Jpeg => "jpeg",
            FileFormat::Png => "png",
            FileFormat::Tiff => "tiff",
            FileFormat::Bmp => "bmp",
            FileFormat::Webp => "webp",
            FileFormat::Heif => "heif",
            FileFormat::Raw => "raw",
            FileFormat::Other => "other",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            FileFormat::Jpeg => "jpg",
            FileFormat::Png => "png",
            FileFormat::Tiff => "tif",
            _ => "bin",
        }
    }

    pub fn is_exportable(self) -> bool {
        matches!(self, FileFormat::Jpeg | FileFormat::Png | FileFormat::Tiff)
    }
}

/// A decoded file, with EXIF orientation already applied.
#[derive(Debug)]
pub struct Decoded {
    pub image: Image,
    pub dpi: (f64, f64),
    pub icc: Option<Vec<u8>>,
    pub format: FileFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodePixel {
    Bilevel,
    Gray8,
    Gray16,
    Rgb8,
    Rgb16,
    Rgba8,
    Rgba16,
}

impl EncodePixel {
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            EncodePixel::Bilevel | EncodePixel::Gray8 => 1,
            EncodePixel::Gray16 => 2,
            EncodePixel::Rgb8 => 3,
            EncodePixel::Rgb16 => 6,
            EncodePixel::Rgba8 => 4,
            EncodePixel::Rgba16 => 8,
        }
    }

    pub fn bit_depth(self) -> u32 {
        match self {
            EncodePixel::Bilevel => 1,
            EncodePixel::Gray8 | EncodePixel::Rgb8 | EncodePixel::Rgba8 => 8,
            _ => 16,
        }
    }
}

/// Pixels already converted to the stored layout by the core (spec 02 §7). Rows are packed;
/// 16-bit samples are native-endian; `Bilevel` uses one byte per pixel (0 or 255).
#[derive(Debug, Clone)]
pub struct EncodeBuffer {
    pub width: u32,
    pub height: u32,
    pub pixel: EncodePixel,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct EncodeOptions {
    /// Jpeg, Png or Tiff.
    pub format: FileFormat,
    /// JPEG quality 1..=100.
    pub quality: u8,
    pub dpi: (f64, f64),
    pub icc: Option<Arc<[u8]>>,
    /// File whose EXIF should be carried over (implementations may ignore it).
    pub metadata_from: Option<PathBuf>,
}

pub trait Codec: Send + Sync {
    fn decode_file(&self, path: &Path) -> Result<Decoded>;
    /// Writes `path` and returns the number of bytes written. Returns the bit depth actually
    /// stored via [`Codec::stored_bit_depth`].
    fn encode_file(&self, buf: &EncodeBuffer, opts: &EncodeOptions, path: &Path) -> Result<u64>;
    fn encode_memory(&self, buf: &EncodeBuffer, opts: &EncodeOptions) -> Result<Vec<u8>>;
    /// Bit depth this codec really writes for `pixel` (e.g. 8 when 1-bit is unsupported).
    fn stored_bit_depth(&self, pixel: EncodePixel, _format: FileFormat) -> u32 {
        pixel.bit_depth()
    }
}

/// Maps an I/O error on `path` to a pettan error with a Japanese message.
pub fn io_error(path: &Path, e: &std::io::Error) -> Error {
    match e.kind() {
        std::io::ErrorKind::NotFound => {
            Error::not_found(format!("ファイルが見つかりません: {}", path.display()))
        }
        std::io::ErrorKind::PermissionDenied => Error::io(format!(
            "ファイルにアクセスできません(権限がありません): {}",
            path.display()
        )),
        _ => Error::io(format!(
            "ファイルの読み書きに失敗しました: {}: {e}",
            path.display()
        )),
    }
}

#[cfg(feature = "image-codec")]
pub use image_codec::ImageCrateCodec;

#[cfg(feature = "image-codec")]
mod image_codec {
    use super::*;
    use crate::image::PixelFormat;
    use image::{DynamicImage, ImageDecoder, ImageError, ImageReader};
    use std::io::{BufWriter, Cursor, Write};

    /// Codec based on the `image` crate, for tests and the headless server (spec 02 §8).
    /// Ignores ICC and EXIF; writes 1-bit as 8-bit gray.
    #[derive(Debug, Default, Clone, Copy)]
    pub struct ImageCrateCodec;

    fn map_err(path: &Path, e: ImageError) -> Error {
        match e {
            ImageError::IoError(io) => io_error(path, &io),
            ImageError::Unsupported(u) => {
                Error::unsupported_format(format!("この形式は開けません: {}: {u}", path.display()))
            }
            other => Error::unsupported_format(format!("画像を読み込めません: {}: {other}", path.display())),
        }
    }

    fn to_image(img: DynamicImage) -> Result<Image> {
        let (w, h) = (img.width(), img.height());
        match img {
            DynamicImage::ImageLuma8(b) => Image::new(w, h, PixelFormat::Gray8, b.into_raw()),
            DynamicImage::ImageLuma16(b) => Image::from_u16(w, h, PixelFormat::Gray16, b.as_raw()),
            DynamicImage::ImageRgba8(b) => Image::new(w, h, PixelFormat::Rgba8, b.into_raw()),
            DynamicImage::ImageRgba16(b) => Image::from_u16(w, h, PixelFormat::Rgba16, b.as_raw()),
            DynamicImage::ImageRgb16(_)
            | DynamicImage::ImageLumaA16(_)
            | DynamicImage::ImageRgb32F(_)
            | DynamicImage::ImageRgba32F(_) => {
                Image::from_u16(w, h, PixelFormat::Rgba16, img.to_rgba16().as_raw())
            }
            other => Image::new(w, h, PixelFormat::Rgba8, other.to_rgba8().into_raw()),
        }
    }

    fn to_dynamic(buf: &EncodeBuffer, format: FileFormat) -> Result<DynamicImage> {
        let (w, h) = (buf.width, buf.height);
        let bad = || Error::internal("エンコード用のバッファの大きさが合いません");
        let u16s = || -> Vec<u16> {
            buf.data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&c| u16::from_ne_bytes(c))
                .collect()
        };
        let img = match buf.pixel {
            EncodePixel::Bilevel | EncodePixel::Gray8 => {
                DynamicImage::ImageLuma8(image::GrayImage::from_raw(w, h, buf.data.clone()).ok_or_else(bad)?)
            }
            EncodePixel::Gray16 => {
                DynamicImage::ImageLuma16(image::ImageBuffer::from_raw(w, h, u16s()).ok_or_else(bad)?)
            }
            EncodePixel::Rgb8 => {
                DynamicImage::ImageRgb8(image::RgbImage::from_raw(w, h, buf.data.clone()).ok_or_else(bad)?)
            }
            EncodePixel::Rgb16 => {
                DynamicImage::ImageRgb16(image::ImageBuffer::from_raw(w, h, u16s()).ok_or_else(bad)?)
            }
            EncodePixel::Rgba8 => {
                DynamicImage::ImageRgba8(image::RgbaImage::from_raw(w, h, buf.data.clone()).ok_or_else(bad)?)
            }
            EncodePixel::Rgba16 => {
                DynamicImage::ImageRgba16(image::ImageBuffer::from_raw(w, h, u16s()).ok_or_else(bad)?)
            }
        };
        if format == FileFormat::Jpeg
            && !matches!(
                buf.pixel,
                EncodePixel::Gray8 | EncodePixel::Bilevel | EncodePixel::Rgb8
            )
        {
            return Err(Error::invalid("JPEG はグレーか RGB の 8 bit だけを書き出せます"));
        }
        Ok(img)
    }

    fn write_to<W: Write + std::io::Seek>(
        img: &DynamicImage,
        opts: &EncodeOptions,
        w: &mut W,
    ) -> std::result::Result<(), ImageError> {
        match opts.format {
            FileFormat::Jpeg => {
                let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(w, opts.quality.clamp(1, 100));
                img.write_with_encoder(enc)
            }
            FileFormat::Png => img.write_to(w, image::ImageFormat::Png),
            FileFormat::Tiff => img.write_to(w, image::ImageFormat::Tiff),
            _ => Err(ImageError::Unsupported(
                image::error::UnsupportedError::from_format_and_kind(
                    image::error::ImageFormatHint::Unknown,
                    image::error::UnsupportedErrorKind::Format(image::error::ImageFormatHint::Unknown),
                ),
            )),
        }
    }

    impl Codec for ImageCrateCodec {
        fn decode_file(&self, path: &Path) -> Result<Decoded> {
            let reader = ImageReader::open(path).map_err(|e| io_error(path, &e))?;
            let reader = reader.with_guessed_format().map_err(|e| io_error(path, &e))?;
            let mut decoder = reader.into_decoder().map_err(|e| map_err(path, e))?;
            let orientation = decoder.orientation().ok();
            let mut img = DynamicImage::from_decoder(decoder).map_err(|e| map_err(path, e))?;
            if let Some(o) = orientation {
                img.apply_orientation(o);
            }
            Ok(Decoded {
                image: to_image(img)?,
                dpi: (96.0, 96.0),
                icc: None,
                format: FileFormat::from_path(path),
            })
        }

        fn encode_file(&self, buf: &EncodeBuffer, opts: &EncodeOptions, path: &Path) -> Result<u64> {
            let img = to_dynamic(buf, opts.format)?;
            let file = std::fs::File::create(path).map_err(|e| io_error(path, &e))?;
            let mut w = BufWriter::new(file);
            write_to(&img, opts, &mut w).map_err(|e| map_err(path, e))?;
            w.flush().map_err(|e| io_error(path, &e))?;
            drop(w);
            Ok(std::fs::metadata(path).map_err(|e| io_error(path, &e))?.len())
        }

        fn encode_memory(&self, buf: &EncodeBuffer, opts: &EncodeOptions) -> Result<Vec<u8>> {
            let img = to_dynamic(buf, opts.format)?;
            let mut cur = Cursor::new(Vec::new());
            write_to(&img, opts, &mut cur).map_err(|e| map_err(Path::new("<memory>"), e))?;
            Ok(cur.into_inner())
        }

        fn stored_bit_depth(&self, pixel: EncodePixel, _format: FileFormat) -> u32 {
            match pixel {
                EncodePixel::Bilevel => 8,
                p => p.bit_depth(),
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn opts(format: FileFormat) -> EncodeOptions {
            EncodeOptions {
                format,
                quality: 92,
                dpi: (96.0, 96.0),
                icc: None,
                metadata_from: None,
            }
        }

        #[test]
        fn png_roundtrip_16bit_gray() {
            let dir = std::env::temp_dir().join(format!("pettan-codec-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("g16.png");
            let samples: Vec<u16> = (0..12).map(|i| i * 5000).collect();
            let data: Vec<u8> = samples.iter().flat_map(|v| v.to_ne_bytes()).collect();
            let buf = EncodeBuffer {
                width: 4,
                height: 3,
                pixel: EncodePixel::Gray16,
                data,
            };
            let n = ImageCrateCodec
                .encode_file(&buf, &opts(FileFormat::Png), &path)
                .unwrap();
            assert!(n > 0);
            let d = ImageCrateCodec.decode_file(&path).unwrap();
            assert_eq!(d.image.format, PixelFormat::Gray16);
            assert_eq!(d.image.sample(3, 2, 0), 55000);
            std::fs::remove_dir_all(&dir).ok();
        }

        #[test]
        fn jpeg_rejects_alpha_and_memory_encode_works() {
            let buf = EncodeBuffer {
                width: 1,
                height: 1,
                pixel: EncodePixel::Rgba8,
                data: vec![1, 2, 3, 4],
            };
            assert!(ImageCrateCodec
                .encode_memory(&buf, &opts(FileFormat::Jpeg))
                .is_err());
            let buf = EncodeBuffer {
                width: 2,
                height: 1,
                pixel: EncodePixel::Rgb8,
                data: vec![9; 6],
            };
            let bytes = ImageCrateCodec
                .encode_memory(&buf, &opts(FileFormat::Jpeg))
                .unwrap();
            assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
        }

        #[test]
        fn missing_file_is_not_found() {
            let e = ImageCrateCodec
                .decode_file(Path::new("/nonexistent/x.png"))
                .unwrap_err();
            assert_eq!(e.code, crate::ErrorCode::NotFound);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions() {
        assert_eq!(FileFormat::from_path(Path::new("a/B.JPG")), FileFormat::Jpeg);
        assert_eq!(FileFormat::from_path(Path::new("x.arw")), FileFormat::Raw);
        assert_eq!(FileFormat::from_path(Path::new("x")), FileFormat::Other);
    }
}
