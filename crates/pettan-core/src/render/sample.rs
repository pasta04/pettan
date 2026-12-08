//! Resampling a layer image into a band (spec 02 §3.1).

use super::Quality;
use crate::geom::{Affine, Point};
use crate::image::{Image, PixelFormat};

/// Fast texel access to one mip level.
struct Src<'a> {
    data: &'a [u8],
    w: i64,
    h: i64,
    fmt: PixelFormat,
}

const INV255: f32 = 1.0 / 255.0;
const INV65535: f32 = 1.0 / 65535.0;

impl<'a> Src<'a> {
    fn new(img: &'a Image) -> Self {
        Src {
            data: img.data(),
            w: img.width as i64,
            h: img.height as i64,
            fmt: img.format,
        }
    }

    /// Premultiplied texel; outside the image is transparent.
    #[inline(always)]
    fn fetch(&self, x: i64, y: i64) -> [f32; 4] {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return [0.0; 4];
        }
        let p = (y * self.w + x) as usize;
        match self.fmt {
            PixelFormat::Rgba8 => {
                let d = &self.data[p * 4..p * 4 + 4];
                let a = d[3] as f32 * INV255;
                let k = a * INV255;
                [d[0] as f32 * k, d[1] as f32 * k, d[2] as f32 * k, a]
            }
            PixelFormat::Gray8 => {
                let v = self.data[p] as f32 * INV255;
                [v, v, v, 1.0]
            }
            PixelFormat::Rgba16 => {
                let d = &self.data[p * 8..p * 8 + 8];
                let s = |c: usize| u16::from_ne_bytes([d[2 * c], d[2 * c + 1]]) as f32;
                let a = s(3) * INV65535;
                let k = a * INV65535;
                [s(0) * k, s(1) * k, s(2) * k, a]
            }
            PixelFormat::Gray16 => {
                let v = u16::from_ne_bytes([self.data[p * 2], self.data[p * 2 + 1]]) as f32 * INV65535;
                [v, v, v, 1.0]
            }
        }
    }
}

#[inline]
fn catmull_rom(t: f64) -> [f32; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        (0.5 * (-t3 + 2.0 * t2 - t)) as f32,
        (0.5 * (3.0 * t3 - 5.0 * t2 + 2.0)) as f32,
        (0.5 * (-3.0 * t3 + 4.0 * t2 + t)) as f32,
        (0.5 * (t3 - t2)) as f32,
    ]
}

/// Fills `out` (`bw × bh`) by sampling `img`. `m` maps band pixel coordinates to layer pixel
/// coordinates of level 0; band pixel centres are at +0.5.
pub(super) fn resample(
    img: &Image,
    m: &Affine,
    quality: Quality,
    out: &mut [[f32; 4]],
    bw: usize,
    bh: usize,
) {
    let footprint = m.det().abs().sqrt();
    let level = if footprint > 1.0 {
        footprint.log2().floor() as usize
    } else {
        0
    };
    // Only touch the pyramid when minifying, so 1:1 renders never build mips.
    let level = if level > 0 {
        level.min(img.mip_levels() - 1)
    } else {
        0
    };
    let src = Src::new(img.mip(level));
    let k = (1u64 << level) as f64;
    // Level-L coordinates: divide by 2^L.
    let m = m.then(&Affine::scale(1.0 / k, 1.0 / k));

    // Exact 1:1 copy when band pixels land on texel centres (spec 02 §3.1).
    if m.xx == 1.0 && m.yy == 1.0 && m.xy == 0.0 && m.yx == 0.0 && m.tx.fract() == 0.0 && m.ty.fract() == 0.0
    {
        let (ox, oy) = (m.tx as i64, m.ty as i64);
        for by in 0..bh {
            let row = &mut out[by * bw..(by + 1) * bw];
            for (bx, o) in row.iter_mut().enumerate() {
                *o = src.fetch(bx as i64 + ox, by as i64 + oy);
            }
        }
        return;
    }

    let dx = m.apply_vec(Point::new(1.0, 0.0));
    for by in 0..bh {
        let p0 = m.apply(Point::new(0.5, by as f64 + 0.5));
        let row = &mut out[by * bw..(by + 1) * bw];
        for (bx, o) in row.iter_mut().enumerate() {
            // Texel centres are at +0.5, so shift to texel-index space.
            let u = p0.x + dx.x * bx as f64 - 0.5;
            let v = p0.y + dx.y * bx as f64 - 0.5;
            *o = match quality {
                Quality::Preview => bilinear(&src, u, v),
                Quality::Final => bicubic(&src, u, v),
            };
        }
    }
}

#[inline]
fn bilinear(img: &Src, u: f64, v: f64) -> [f32; 4] {
    let x0 = u.floor();
    let y0 = v.floor();
    let fx = (u - x0) as f32;
    let fy = (v - y0) as f32;
    let (x0, y0) = (x0 as i64, y0 as i64);
    let a = img.fetch(x0, y0);
    let b = img.fetch(x0 + 1, y0);
    let c = img.fetch(x0, y0 + 1);
    let d = img.fetch(x0 + 1, y0 + 1);
    let mut o = [0.0; 4];
    for i in 0..4 {
        let top = a[i] + (b[i] - a[i]) * fx;
        let bot = c[i] + (d[i] - c[i]) * fx;
        o[i] = top + (bot - top) * fy;
    }
    o
}

#[inline]
fn bicubic(img: &Src, u: f64, v: f64) -> [f32; 4] {
    let x0 = u.floor();
    let y0 = v.floor();
    let wx = catmull_rom(u - x0);
    let wy = catmull_rom(v - y0);
    let (x0, y0) = (x0 as i64, y0 as i64);
    let mut o = [0.0f32; 4];
    for (j, wyj) in wy.iter().enumerate() {
        if *wyj == 0.0 {
            continue;
        }
        for (i, wxi) in wx.iter().enumerate() {
            let w = wxi * wyj;
            if w == 0.0 {
                continue;
            }
            let t = img.fetch(x0 + i as i64 - 1, y0 + j as i64 - 1);
            for c in 0..4 {
                o[c] += w * t[c];
            }
        }
    }
    // Catmull-Rom overshoots: keep alpha in 0..1 and premultiplied colour in 0..alpha.
    let a = o[3].clamp(0.0, 1.0);
    [o[0].clamp(0.0, a), o[1].clamp(0.0, a), o[2].clamp(0.0, a), a]
}
