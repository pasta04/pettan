//! Immutable raster images with lazily or eagerly built mip pyramids (spec 01 §3).

use crate::error::{Error, Result};
use rayon::prelude::*;
use std::fmt;
use std::sync::OnceLock;

/// Largest width or height accepted for an image or canvas.
pub const MAX_SIDE: u32 = 65_535;
/// Largest pixel count accepted for an image or canvas.
pub const MAX_PIXELS: u64 = 400_000_000;
/// Mip levels stop once the long side is at most this.
const MIP_MIN_SIDE: u32 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PixelFormat {
    Gray8,
    Gray16,
    Rgba8,
    Rgba16,
}

impl PixelFormat {
    pub fn channels(self) -> usize {
        match self {
            PixelFormat::Gray8 | PixelFormat::Gray16 => 1,
            PixelFormat::Rgba8 | PixelFormat::Rgba16 => 4,
        }
    }
    pub fn bytes_per_sample(self) -> usize {
        match self {
            PixelFormat::Gray8 | PixelFormat::Rgba8 => 1,
            PixelFormat::Gray16 | PixelFormat::Rgba16 => 2,
        }
    }
    pub fn bytes_per_pixel(self) -> usize {
        self.channels() * self.bytes_per_sample()
    }
    pub fn is_16bit(self) -> bool {
        self.bytes_per_sample() == 2
    }
    pub fn has_alpha(self) -> bool {
        self.channels() == 4
    }
    pub fn bit_depth(self) -> u32 {
        8 * self.bytes_per_sample() as u32
    }
}

/// Checks a width/height against the image and canvas limits.
pub fn check_dimensions(width: u64, height: u64) -> Result<()> {
    if width == 0 || height == 0 {
        return Err(Error::invalid("幅と高さは 1 以上にしてください"));
    }
    if width > MAX_SIDE as u64 || height > MAX_SIDE as u64 || width * height > MAX_PIXELS {
        return Err(Error::invalid(format!(
            "{width} × {height} px は大きすぎます(各辺 {MAX_SIDE} px、合計 4 億画素まで)"
        )));
    }
    Ok(())
}

/// Row-major pixels without padding. 16-bit samples are native-endian. Alpha is straight.
/// Never mutated after construction; share it with `Arc<Image>`.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    data: Vec<u8>,
    mips: OnceLock<Vec<Image>>,
}

impl Clone for Image {
    fn clone(&self) -> Self {
        let mips = OnceLock::new();
        if let Some(m) = self.mips.get() {
            let _ = mips.set(m.clone());
        }
        Image {
            width: self.width,
            height: self.height,
            format: self.format,
            data: self.data.clone(),
            mips,
        }
    }
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Image({}×{} {:?})", self.width, self.height, self.format)
    }
}

impl Image {
    pub fn new(width: u32, height: u32, format: PixelFormat, data: Vec<u8>) -> Result<Image> {
        check_dimensions(width as u64, height as u64).map_err(|e| Error::unsupported_format(e.message))?;
        let expected = width as usize * height as usize * format.bytes_per_pixel();
        if data.len() != expected {
            return Err(Error::internal(format!(
                "画像データの大きさが合いません({} バイト、期待値 {expected} バイト)",
                data.len()
            )));
        }
        Ok(Image {
            width,
            height,
            format,
            data,
            mips: OnceLock::new(),
        })
    }

    /// Builds an 8-bit RGBA image from straight-alpha samples.
    pub fn from_rgba8(width: u32, height: u32, data: Vec<u8>) -> Result<Image> {
        Image::new(width, height, PixelFormat::Rgba8, data)
    }

    /// Builds a 16-bit image from samples (one `u16` per channel).
    pub fn from_u16(width: u32, height: u32, format: PixelFormat, samples: &[u16]) -> Result<Image> {
        debug_assert!(format.is_16bit());
        let mut data = Vec::with_capacity(samples.len() * 2);
        for s in samples {
            data.extend_from_slice(&s.to_ne_bytes());
        }
        Image::new(width, height, format, data)
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn into_data(self) -> Vec<u8> {
        self.data
    }

    pub fn pixel_count(&self) -> usize {
        self.width as usize * self.height as usize
    }

    pub fn row_bytes(&self) -> usize {
        self.width as usize * self.format.bytes_per_pixel()
    }

    /// Reads sample `c` of pixel `(x, y)` as an integer in the format's range.
    #[inline]
    pub fn sample(&self, x: u32, y: u32, c: usize) -> u16 {
        let bpp = self.format.bytes_per_pixel();
        let i = y as usize * self.row_bytes() + x as usize * bpp + c * self.format.bytes_per_sample();
        if self.format.is_16bit() {
            u16::from_ne_bytes([self.data[i], self.data[i + 1]])
        } else {
            self.data[i] as u16
        }
    }

    /// Straight-alpha RGBA in 0..1. Gray formats return r = g = b and alpha 1.
    #[inline]
    pub fn rgba_f32(&self, x: u32, y: u32) -> [f32; 4] {
        let max = if self.format.is_16bit() { 65535.0 } else { 255.0 };
        match self.format.channels() {
            1 => {
                let v = self.sample(x, y, 0) as f32 / max;
                [v, v, v, 1.0]
            }
            _ => [0, 1, 2, 3].map(|c| self.sample(x, y, c) as f32 / max),
        }
    }

    /// Builds the mip pyramid now (call from a worker thread right after decoding).
    pub fn ensure_mips(&self) {
        let _ = self.mips();
    }

    pub fn mips_ready(&self) -> bool {
        self.mips.get().is_some()
    }

    fn mips(&self) -> &Vec<Image> {
        self.mips.get_or_init(|| {
            let mut levels: Vec<Image> = Vec::new();
            loop {
                let prev = levels.last().unwrap_or(self);
                if prev.width.max(prev.height) <= MIP_MIN_SIDE {
                    break;
                }
                let next = downsample(prev);
                levels.push(next);
            }
            levels
        })
    }

    /// Number of levels including level 0.
    pub fn mip_levels(&self) -> usize {
        1 + self.mips().len()
    }

    /// Level 0 is the image itself; levels past the last are clamped.
    pub fn mip(&self, level: usize) -> &Image {
        if level == 0 {
            return self;
        }
        let m = self.mips();
        if m.is_empty() {
            self
        } else {
            &m[(level - 1).min(m.len() - 1)]
        }
    }
}

/// 2×2 box filter; odd edges replicate the last pixel. Colour is averaged with alpha weights.
fn downsample(src: &Image) -> Image {
    let w = src.width.div_ceil(2);
    let h = src.height.div_ceil(2);
    let fmt = src.format;
    let bpp = fmt.bytes_per_pixel();
    let ch = fmt.channels();
    let row = w as usize * bpp;
    let mut data = vec![0u8; row * h as usize];
    data.par_chunks_mut(row).enumerate().for_each(|(j, out)| {
        let y0 = (2 * j as u32).min(src.height - 1);
        let y1 = (2 * j as u32 + 1).min(src.height - 1);
        for i in 0..w {
            let x0 = (2 * i).min(src.width - 1);
            let x1 = (2 * i + 1).min(src.width - 1);
            let px = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)];
            let mut res = [0u32; 4];
            if ch == 1 {
                let s: u32 = px.iter().map(|&(x, y)| src.sample(x, y, 0) as u32).sum();
                res[0] = (s + 2) / 4;
            } else {
                let a: [u32; 4] = px.map(|(x, y)| src.sample(x, y, 3) as u32);
                let asum: u64 = a.iter().map(|&v| v as u64).sum();
                for (c, r) in res.iter_mut().take(3).enumerate() {
                    let s: u64 = px
                        .iter()
                        .zip(a.iter())
                        .map(|(&(x, y), &av)| src.sample(x, y, c) as u64 * av as u64)
                        .sum();
                    *r = (s + asum / 2).checked_div(asum).unwrap_or(0) as u32;
                }
                res[3] = ((asum + 2) / 4) as u32;
            }
            let o = i as usize * bpp;
            for (c, &v) in res.iter().enumerate().take(ch) {
                if fmt.is_16bit() {
                    out[o + 2 * c..o + 2 * c + 2].copy_from_slice(&(v as u16).to_ne_bytes());
                } else {
                    out[o + c] = v as u8;
                }
            }
        }
    });
    Image {
        width: w,
        height: h,
        format: fmt,
        data,
        mips: OnceLock::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_sizes() {
        assert!(Image::new(0, 1, PixelFormat::Gray8, vec![]).is_err());
        assert!(Image::new(2, 2, PixelFormat::Gray8, vec![0; 3]).is_err());
        assert!(check_dimensions(65_536, 1).is_err());
        assert!(check_dimensions(30_000, 30_000).is_err());
        assert!(check_dimensions(20_000, 20_000).is_ok());
    }

    #[test]
    fn samples_and_floats() {
        let img = Image::from_u16(1, 1, PixelFormat::Rgba16, &[65535, 0, 32768, 65535]).unwrap();
        assert_eq!(img.sample(0, 0, 2), 32768);
        let p = img.rgba_f32(0, 0);
        assert_eq!(p[0], 1.0);
        assert!((p[2] - 0.5).abs() < 1e-4);
    }

    #[test]
    fn mip_chain_sizes() {
        let img = Image::new(1001, 300, PixelFormat::Gray8, vec![7; 300_300]).unwrap();
        assert_eq!(img.mip_levels(), 3); // 1001 → 501 → 251
        assert_eq!((img.mip(1).width, img.mip(1).height), (501, 150));
        assert_eq!((img.mip(2).width, img.mip(2).height), (251, 75));
        assert_eq!(img.mip(9).width, 251);
        assert!(img.mip(2).data().iter().all(|&v| v == 7));
    }

    #[test]
    fn small_image_has_no_mips() {
        let img = Image::new(100, 100, PixelFormat::Gray8, vec![0; 10_000]).unwrap();
        assert_eq!(img.mip_levels(), 1);
        assert_eq!(img.mip(3).width, 100);
    }

    #[test]
    fn mip_weights_colour_by_alpha() {
        // A transparent red pixel must not tint its opaque blue neighbours.
        let mut d = Vec::new();
        for y in 0..600u32 {
            for x in 0..600u32 {
                if (x + y) % 2 == 0 {
                    d.extend_from_slice(&[255, 0, 0, 0]);
                } else {
                    d.extend_from_slice(&[0, 0, 255, 255]);
                }
            }
        }
        let img = Image::from_rgba8(600, 600, d).unwrap();
        let m = img.mip(1);
        assert_eq!([0, 1, 2, 3].map(|c| m.sample(10, 10, c)), [0, 0, 255, 128]);
    }

    #[test]
    fn mip_odd_edge_replicates() {
        // 513 wide: last output column averages column 512 with itself.
        let mut d = vec![0u8; 513 * 2];
        d[512] = 200;
        d[513 + 512] = 100;
        let img = Image::new(513, 2, PixelFormat::Gray8, d).unwrap();
        assert_eq!(img.mip(1).sample(256, 0, 0), 150);
    }
}
