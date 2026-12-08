//! Synthetic scans for tests, the headless `--make-asset` command and e2e tests (spec 03 §6).
//! Deterministic for a given seed.

use crate::geom::{sin_cos_deg, Point, RotRect};
use crate::image::Image;
use rayon::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bg {
    /// Luminance ≈ 0.93 (white scanner lid).
    Light,
    /// Luminance ≈ 0.06 (black lid).
    Dark,
}

impl Bg {
    pub fn level(self) -> f32 {
        match self {
            Bg::Light => 0.93,
            Bg::Dark => 0.06,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// Smooth value-noise texture, luminance 0.25..0.65.
    Photo,
    /// White paper with dark horizontal text-like bars.
    Text,
    /// White paper with a thin inset frame (hard case on a light background).
    White,
    /// A trading card: a light outer margin (`CARD_MARGIN` px), a dark printed frame
    /// (`CARD_FRAME` px) and a photo inside. The step from a light background to the margin is
    /// much weaker than the one from the margin to the frame (issue #12).
    Card,
}

/// Width of the light outer margin of `ItemKind::Card`.
pub const CARD_MARGIN: f64 = 8.0;
/// Width of the dark printed frame of `ItemKind::Card`, inside the margin.
pub const CARD_FRAME: f64 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthItem {
    pub rect: RotRect,
    pub kind: ItemKind,
}

const LATTICE: f64 = 16.0;

fn splitmix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn hash01(seed: u64, a: i64, b: i64, c: u64) -> f64 {
    let h = splitmix(
        seed ^ (a as u64).wrapping_mul(0x9E37_79B1)
            ^ (b as u64).wrapping_mul(0x85EB_CA77_C2B2_AE63)
            ^ c.wrapping_mul(0x27D4_EB2F),
    );
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// Seed of item `index` derived from the scan seed.
pub fn item_seed(seed: u64, index: usize) -> u64 {
    splitmix(seed ^ (index as u64 + 1).wrapping_mul(0xD6E8_FEB8_6659_FD93))
}

fn catmull_rom(t: f64) -> [f64; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        0.5 * (-t3 + 2.0 * t2 - t),
        0.5 * (3.0 * t3 - 5.0 * t2 + 2.0),
        0.5 * (-3.0 * t3 + 4.0 * t2 + t),
        0.5 * (t3 - t2),
    ]
}

/// Smooth value noise in 0.25..0.65 per channel, lattice spacing 16 px.
pub fn photo_color(seed: u64, u: f64, v: f64) -> [f32; 3] {
    let gx = u / LATTICE;
    let gy = v / LATTICE;
    let ix = gx.floor();
    let iy = gy.floor();
    let wx = catmull_rom(gx - ix);
    let wy = catmull_rom(gy - iy);
    let mut out = [0f32; 3];
    for (c, o) in out.iter_mut().enumerate() {
        let mut acc = 0.0;
        for (j, wyj) in wy.iter().enumerate() {
            for (i, wxi) in wx.iter().enumerate() {
                acc += wxi * wyj * hash01(seed, ix as i64 + i as i64 - 1, iy as i64 + j as i64 - 1, c as u64);
            }
        }
        *o = (0.25 + 0.4 * acc.clamp(0.0, 1.0)) as f32;
    }
    out
}

/// Colour of an item at local coordinates `(u, v)` measured from its unrotated top-left.
pub fn item_color(kind: ItemKind, seed: u64, u: f64, v: f64, w: f64, h: f64) -> [f32; 3] {
    match kind {
        ItemKind::Photo => photo_color(seed, u, v),
        ItemKind::Text => {
            const MARGIN: f64 = 10.0;
            if v >= MARGIN && v < h - MARGIN && u >= MARGIN {
                let k = ((v - MARGIN) / 14.0).floor();
                let top = MARGIN + 14.0 * k;
                if v < top + 6.0 && top + 6.0 <= h - MARGIN {
                    let len = (w - 2.0 * MARGIN) * (0.5 + 0.5 * hash01(seed, k as i64, 0, 7));
                    if u < MARGIN + len {
                        return [0.15; 3];
                    }
                }
            }
            [0.9; 3]
        }
        ItemKind::White => {
            let d = u.min(w - u).min(v).min(h - v);
            if (4.0..5.0).contains(&d) {
                [0.8; 3]
            } else {
                [0.97, 0.97, 0.96]
            }
        }
        ItemKind::Card => {
            let d = u.min(w - u).min(v).min(h - v);
            if d < CARD_MARGIN {
                [0.88, 0.86, 0.80]
            } else if d < CARD_MARGIN + CARD_FRAME {
                [0.16, 0.14, 0.18]
            } else {
                photo_color(seed, u, v)
            }
        }
    }
}

/// The item's texture without rotation, `round(width) × round(height)`, sampled at pixel centres.
pub fn item_texture(item: &SynthItem, seed: u64) -> Image {
    let w = item.rect.width.round().max(1.0) as u32;
    let h = item.rect.height.round().max(1.0) as u32;
    let (fw, fh) = (item.rect.width, item.rect.height);
    let mut data = vec![0u8; w as usize * h as usize * 4];
    data.par_chunks_mut(w as usize * 4)
        .enumerate()
        .for_each(|(y, row)| {
            for x in 0..w as usize {
                let c = item_color(item.kind, seed, x as f64 + 0.5, y as f64 + 0.5, fw, fh);
                row[x * 4..x * 4 + 4].copy_from_slice(&[to8(c[0]), to8(c[1]), to8(c[2]), 255]);
            }
        });
    Image::from_rgba8(w, h, data).expect("valid size")
}

/// A `w × h` smooth photo-like texture (e.g. for the 24 MP startup asset).
pub fn smooth_texture(w: u32, h: u32, seed: u64) -> Image {
    // Precompute the lattice so large images stay fast.
    let gw = (w as f64 / LATTICE).ceil() as usize + 4;
    let gh = (h as f64 / LATTICE).ceil() as usize + 4;
    let lattice: Vec<[f64; 3]> = (0..gw * gh)
        .map(|k| {
            let (i, j) = ((k % gw) as i64 - 1, (k / gw) as i64 - 1);
            [0, 1, 2].map(|c| hash01(seed, i, j, c))
        })
        .collect();
    let mut data = vec![0u8; w as usize * h as usize * 4];
    data.par_chunks_mut(w as usize * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let gy = (y as f64 + 0.5) / LATTICE;
            let iy = gy.floor() as usize;
            let wy = catmull_rom(gy - iy as f64);
            for x in 0..w as usize {
                let gx = (x as f64 + 0.5) / LATTICE;
                let ix = gx.floor() as usize;
                let wx = catmull_rom(gx - ix as f64);
                let mut acc = [0f64; 3];
                for (j, wyj) in wy.iter().enumerate() {
                    let base = (iy + j) * gw + ix;
                    for (i, wxi) in wx.iter().enumerate() {
                        let l = &lattice[base + i];
                        let wgt = wxi * wyj;
                        for c in 0..3 {
                            acc[c] += wgt * l[c];
                        }
                    }
                }
                let px = acc.map(|a| to8((0.25 + 0.4 * a.clamp(0.0, 1.0)) as f32));
                row[x * 4..x * 4 + 4].copy_from_slice(&[px[0], px[1], px[2], 255]);
            }
        });
    Image::from_rgba8(w, h, data).expect("valid size")
}

fn to8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Local coordinates of canvas point `p` in `r` (origin at the unrotated top-left).
fn local(r: &RotRect, s: f64, c: f64, p: Point) -> (f64, f64) {
    let dx = p.x - r.cx;
    let dy = p.y - r.cy;
    (c * dx + s * dy + r.width / 2.0, -s * dx + c * dy + r.height / 2.0)
}

/// A synthetic scan: `items` (drawn in order) on a flat background, optional drop shadows and
/// Gaussian noise of standard deviation `noise`. Returns an opaque 8-bit RGBA image.
pub fn synth_scan(w: u32, h: u32, bg: Bg, items: &[SynthItem], noise: f32, shadow: bool, seed: u64) -> Image {
    let mut buf = vec![bg.level(); w as usize * h as usize * 3];
    for (idx, item) in items.iter().enumerate() {
        let iseed = item_seed(seed, idx);
        let r = item.rect;
        let (s, c) = sin_cos_deg(r.angle);
        let bb = crate::geom::Rect::bounding(&r.corners());
        let x0 = (bb.x - 8.0).floor().max(0.0) as usize;
        let y0 = (bb.y - 8.0).floor().max(0.0) as usize;
        let x1 = ((bb.right() + 8.0).ceil() as usize).min(w as usize);
        let y1 = ((bb.bottom() + 8.0).ceil() as usize).min(h as usize);
        if x0 >= x1 || y0 >= y1 {
            continue;
        }
        let rows = &mut buf[y0 * w as usize * 3..y1 * w as usize * 3];
        rows.par_chunks_mut(w as usize * 3)
            .enumerate()
            .for_each(|(dy, row)| {
                let py = (y0 + dy) as f64 + 0.5;
                for px_i in x0..x1 {
                    let p = Point::new(px_i as f64 + 0.5, py);
                    let px = &mut row[px_i * 3..px_i * 3 + 3];
                    if shadow {
                        let (su, sv) = local(&r, s, c, Point::new(p.x - 2.0, p.y - 2.0));
                        let inside = su.min(r.width - su).min(sv).min(r.height - sv);
                        let a = 0.35 * (1.0 - smoothstep(0.0, 3.0, (-inside).max(0.0)));
                        for ch in px.iter_mut() {
                            *ch *= (1.0 - a) as f32;
                        }
                    }
                    let (u, v) = local(&r, s, c, p);
                    let inside = u.min(r.width - u).min(v).min(r.height - v);
                    if inside < -1.0 {
                        continue;
                    }
                    let (cov, col) = if inside >= 1.0 {
                        (1.0, item_color(item.kind, iseed, u, v, r.width, r.height))
                    } else {
                        let mut n = 0;
                        let mut acc = [0f32; 3];
                        for sy in 0..4 {
                            for sx in 0..4 {
                                let q = Point::new(
                                    p.x + (sx as f64 + 0.5) / 4.0 - 0.5,
                                    p.y + (sy as f64 + 0.5) / 4.0 - 0.5,
                                );
                                let (qu, qv) = local(&r, s, c, q);
                                if qu >= 0.0 && qu < r.width && qv >= 0.0 && qv < r.height {
                                    let k = item_color(item.kind, iseed, qu, qv, r.width, r.height);
                                    for ch in 0..3 {
                                        acc[ch] += k[ch];
                                    }
                                    n += 1;
                                }
                            }
                        }
                        if n == 0 {
                            continue;
                        }
                        (n as f32 / 16.0, acc.map(|a| a / n as f32))
                    };
                    for ch in 0..3 {
                        px[ch] = px[ch] * (1.0 - cov) + col[ch] * cov;
                    }
                }
            });
    }
    let mut data = vec![0u8; w as usize * h as usize * 4];
    data.par_chunks_mut(w as usize * 4)
        .zip(buf.par_chunks(w as usize * 3))
        .enumerate()
        .for_each(|(y, (out, src))| {
            let mut state = splitmix(seed ^ 0xA5A5_5A5A ^ (y as u64).wrapping_mul(0x1000_0000_01B3));
            let mut gauss = || {
                // Box–Muller with a per-row generator, so rows can run in parallel deterministically.
                state = splitmix(state);
                let u1 = ((state >> 11) as f64 + 1.0) / ((1u64 << 53) as f64 + 1.0);
                state = splitmix(state);
                let u2 = (state >> 11) as f64 / (1u64 << 53) as f64;
                ((-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()) as f32
            };
            for x in 0..w as usize {
                for ch in 0..3 {
                    let n = if noise > 0.0 { gauss() * noise } else { 0.0 };
                    out[x * 4 + ch] = to8(src[x * 3 + ch] + n);
                }
                out[x * 4 + 3] = 255;
            }
        });
    Image::from_rgba8(w, h, data).expect("valid size")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_drawn() {
        let items = [SynthItem {
            rect: RotRect {
                cx: 100.0,
                cy: 80.0,
                width: 120.0,
                height: 90.0,
                angle: 7.0,
            },
            kind: ItemKind::Photo,
        }];
        let a = synth_scan(200, 160, Bg::Light, &items, 0.02, true, 42);
        let b = synth_scan(200, 160, Bg::Light, &items, 0.02, true, 42);
        assert_eq!(a.data(), b.data());
        // Centre is photo (darker than the 0.93 background), corner is background.
        assert!(a.sample(100, 80, 0) < 180);
        let corner = a.sample(2, 2, 1) as i32;
        assert!((corner - 237).abs() < 15, "{corner}");
    }

    #[test]
    fn photo_range() {
        for i in 0..200 {
            let c = photo_color(9, i as f64 * 3.7, i as f64 * 1.3);
            assert!(c.iter().all(|&v| (0.25..=0.65).contains(&v)));
        }
    }

    #[test]
    fn texture_matches_axis_aligned_scan() {
        let item = SynthItem {
            rect: RotRect {
                cx: 50.0,
                cy: 40.0,
                width: 60.0,
                height: 40.0,
                angle: 0.0,
            },
            kind: ItemKind::Text,
        };
        let scan = synth_scan(100, 80, Bg::Dark, &[item], 0.0, false, 5);
        let tex = item_texture(&item, item_seed(5, 0));
        // Interior pixels agree exactly (the rect is pixel-aligned at 20..80 × 20..60).
        for (x, y) in [(10, 10), (30, 5), (45, 25)] {
            assert_eq!(scan.sample(20 + x, 20 + y, 0), tex.sample(x, y, 0));
        }
    }

    #[test]
    fn smooth_texture_size() {
        let t = smooth_texture(37, 21, 1);
        assert_eq!((t.width, t.height), (37, 21));
    }
}
