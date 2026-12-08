//! Resampling a layer image into a band (spec 02 §3.1).

use super::Quality;
use crate::geom::{Affine, Point};
use crate::image::Image;

/// Premultiplied texel; outside the image is transparent.
#[inline]
fn fetch(img: &Image, x: i64, y: i64) -> [f32; 4] {
    if x < 0 || y < 0 || x >= img.width as i64 || y >= img.height as i64 {
        return [0.0; 4];
    }
    let p = img.rgba_f32(x as u32, y as u32);
    [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]]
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
    let src = img.mip(level);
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
                *o = fetch(src, bx as i64 + ox, by as i64 + oy);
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
                Quality::Preview => bilinear(src, u, v),
                Quality::Final => bicubic(src, u, v),
            };
        }
    }
}

#[inline]
fn bilinear(img: &Image, u: f64, v: f64) -> [f32; 4] {
    let x0 = u.floor();
    let y0 = v.floor();
    let fx = (u - x0) as f32;
    let fy = (v - y0) as f32;
    let (x0, y0) = (x0 as i64, y0 as i64);
    let a = fetch(img, x0, y0);
    let b = fetch(img, x0 + 1, y0);
    let c = fetch(img, x0, y0 + 1);
    let d = fetch(img, x0 + 1, y0 + 1);
    let mut o = [0.0; 4];
    for i in 0..4 {
        let top = a[i] + (b[i] - a[i]) * fx;
        let bot = c[i] + (d[i] - c[i]) * fx;
        o[i] = top + (bot - top) * fy;
    }
    o
}

#[inline]
fn bicubic(img: &Image, u: f64, v: f64) -> [f32; 4] {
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
            let t = fetch(img, x0 + i as i64 - 1, y0 + j as i64 - 1);
            for c in 0..4 {
                o[c] += w * t[c];
            }
        }
    }
    // Catmull-Rom overshoots: keep alpha in 0..1 and premultiplied colour in 0..alpha.
    let a = o[3].clamp(0.0, 1.0);
    [o[0].clamp(0.0, a), o[1].clamp(0.0, a), o[2].clamp(0.0, a), a]
}
