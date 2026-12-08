//! Grid and region overlays drawn into preview images (spec 02 §9.1–§9.2).

use crate::geom::{Point, Rect};
use crate::model::Region;

/// An opaque 8-bit RGB image being prepared for JPEG encoding.
pub struct RgbCanvas {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl RgbCanvas {
    /// Blends `color` with coverage `a` (0..1) into pixel `(x, y)`; ignores pixels outside.
    pub fn blend(&mut self, x: i64, y: i64, color: [u8; 3], a: f32) {
        if a <= 0.0 || x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
            return;
        }
        let a = a.min(1.0);
        let i = (y as usize * self.width as usize + x as usize) * 3;
        for (dst, &src) in self.data[i..i + 3].iter_mut().zip(&color) {
            let d = *dst as f32;
            *dst = (d + (src as f32 - d) * a).round() as u8;
        }
    }

    fn fill_rect(&mut self, x0: i64, y0: i64, w: i64, h: i64, color: [u8; 3], a: f32) {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                self.blend(x, y, color, a);
            }
        }
    }

    /// Anti-aliased line segment of width `w` (coverage from the distance to the segment).
    pub fn segment(&mut self, p: Point, q: Point, w: f64, color: [u8; 3]) {
        let r = w / 2.0 + 1.0;
        let x0 = (p.x.min(q.x) - r).floor() as i64;
        let x1 = (p.x.max(q.x) + r).ceil() as i64;
        let y0 = (p.y.min(q.y) - r).floor() as i64;
        let y1 = (p.y.max(q.y) + r).ceil() as i64;
        let d = q - p;
        let len2 = d.x * d.x + d.y * d.y;
        for y in y0.max(0)..=y1.min(self.height as i64 - 1) {
            for x in x0.max(0)..=x1.min(self.width as i64 - 1) {
                let c = Point::new(x as f64 + 0.5, y as f64 + 0.5);
                let t = if len2 > 0.0 {
                    (((c - p).x * d.x + (c - p).y * d.y) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let dist = c.dist(p + d * t);
                let cov = (w / 2.0 + 0.5 - dist).clamp(0.0, 1.0);
                self.blend(x, y, color, cov as f32);
            }
        }
    }
}

const WHITE: [u8; 3] = [255, 255, 255];
const BLACK: [u8; 3] = [0, 0, 0];
const GRID: [u8; 3] = [0x00, 0xc8, 0xff];
const REGION: [u8; 3] = [0xff, 0x30, 0x60];

/// 5×7 bitmap digits and '-'; each row's low 5 bits, MSB on the left.
const FONT: [(char, [u8; 7]); 11] = [
    (
        '0',
        [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
    ),
    (
        '1',
        [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
    ),
    (
        '2',
        [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
    ),
    (
        '3',
        [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
    ),
    (
        '4',
        [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
    ),
    (
        '5',
        [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
    ),
    (
        '6',
        [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
    ),
    (
        '7',
        [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
    ),
    (
        '8',
        [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
    ),
    (
        '9',
        [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
    ),
    (
        '-',
        [0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000],
    ),
];

fn glyph(c: char) -> Option<&'static [u8; 7]> {
    FONT.iter().find(|(g, _)| *g == c).map(|(_, b)| b)
}

/// Size of `text` drawn at `scale` (1 px gap between glyphs).
pub fn text_size(text: &str, scale: i64) -> (i64, i64) {
    let n = text.chars().count() as i64;
    ((n * 6 - 1).max(0) * scale, 7 * scale)
}

/// White text with a 1 px black outline, top-left at `(x, y)`.
pub fn draw_text(c: &mut RgbCanvas, text: &str, x: i64, y: i64, scale: i64) {
    for pass in 0..2 {
        let mut gx = x;
        for ch in text.chars() {
            if let Some(rows) = glyph(ch) {
                for (ry, bits) in rows.iter().enumerate() {
                    for rx in 0..5 {
                        if bits >> (4 - rx) & 1 == 0 {
                            continue;
                        }
                        let px = gx + rx * scale;
                        let py = y + ry as i64 * scale;
                        if pass == 0 {
                            c.fill_rect(px - 1, py - 1, scale + 2, scale + 2, BLACK, 1.0);
                        } else {
                            c.fill_rect(px, py, scale, scale, WHITE, 1.0);
                        }
                    }
                }
            }
            gx += 6 * scale;
        }
    }
}

/// Smallest interval in the series 1, 2, 5 × 10ⁿ with `long / interval <= 16`.
pub fn grid_interval(long: f64) -> f64 {
    let mut base = 1.0;
    loop {
        for m in [1.0, 2.0, 5.0] {
            let v = m * base;
            if long / v <= 16.0 {
                return v;
            }
        }
        base *= 10.0;
    }
}

/// Maps canvas coordinates to preview pixels.
#[derive(Debug, Clone, Copy)]
pub struct View {
    pub region: Rect,
    /// Preview px per canvas px.
    pub scale: f64,
}

impl View {
    pub fn to_preview(&self, p: Point) -> Point {
        Point::new(
            (p.x - self.region.x) * self.scale,
            (p.y - self.region.y) * self.scale,
        )
    }
}

pub fn draw_grid(c: &mut RgbCanvas, v: &View) {
    let r = v.region;
    let step = grid_interval(r.width.max(r.height));
    let first = |lo: f64| (lo / step).ceil() as i64;
    let last = |hi: f64| (hi / step).floor() as i64;
    let xs: Vec<i64> = (first(r.x)..=last(r.right())).collect();
    let ys: Vec<i64> = (first(r.y)..=last(r.bottom())).collect();
    let col = |k: i64| ((k as f64 * step - r.x) * v.scale).floor() as i64;
    let row = |k: i64| ((k as f64 * step - r.y) * v.scale).floor() as i64;
    let (w, h) = (c.width as i64, c.height as i64);
    // Dark edges first, so crossing lines are not broken by another line's edge.
    for &k in &xs {
        let x = col(k);
        for y in 0..h {
            c.blend(x - 1, y, BLACK, 0.3);
            c.blend(x + 1, y, BLACK, 0.3);
        }
    }
    for &k in &ys {
        let y = row(k);
        for x in 0..w {
            c.blend(x, y - 1, BLACK, 0.3);
            c.blend(x, y + 1, BLACK, 0.3);
        }
    }
    for &k in &xs {
        let x = col(k);
        for y in 0..h {
            c.blend(x, y, GRID, 0.7);
        }
    }
    for &k in &ys {
        let y = row(k);
        for x in 0..w {
            c.blend(x, y, GRID, 0.7);
        }
    }
    // A label that would touch the previous one is skipped, so dense grids stay readable.
    let mut next_free = i64::MIN;
    for &k in &xs {
        let label = format!("{}", (k as f64 * step).round() as i64);
        let x = col(k) + 3;
        if x >= next_free {
            draw_text(c, &label, x, 3, 2);
            next_free = x + text_size(&label, 2).0 + 6;
        }
    }
    let mut next_free = i64::MIN;
    for &k in &ys {
        let label = format!("{}", (k as f64 * step).round() as i64);
        let y = row(k) + 3;
        if y >= next_free {
            draw_text(c, &label, 3, y, 2);
            next_free = y + text_size(&label, 2).1 + 6;
        }
    }
}

pub fn draw_regions(c: &mut RgbCanvas, v: &View, regions: &[Region]) {
    for reg in regions {
        let pts = reg.rect.corners().map(|p| v.to_preview(p));
        for pass in 0..2 {
            let (w, color) = if pass == 0 { (5.0, WHITE) } else { (3.0, REGION) };
            for i in 0..4 {
                c.segment(pts[i], pts[(i + 1) % 4], w, color);
            }
        }
    }
    for reg in regions {
        let label = reg.index.to_string();
        let (tw, th) = text_size(&label, 4);
        let ctr = v.to_preview(reg.rect.center());
        let x = (ctr.x - tw as f64 / 2.0).round() as i64;
        let y = (ctr.y - th as f64 / 2.0).round() as i64;
        c.fill_rect(x - 6, y - 6, tw + 12, th + 12, REGION, 1.0);
        draw_text(c, &label, x, y, 4);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::RotRect;

    fn canvas(w: u32, h: u32, v: u8) -> RgbCanvas {
        RgbCanvas {
            width: w,
            height: h,
            data: vec![v; (w * h * 3) as usize],
        }
    }

    fn px(c: &RgbCanvas, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * c.width + x) * 3) as usize;
        [c.data[i], c.data[i + 1], c.data[i + 2]]
    }

    #[test]
    fn interval_series() {
        assert_eq!(grid_interval(16.0), 1.0);
        assert_eq!(grid_interval(17.0), 2.0);
        assert_eq!(grid_interval(33.0), 5.0);
        assert_eq!(grid_interval(1000.0), 100.0);
        assert_eq!(grid_interval(3000.0), 200.0);
        assert_eq!(grid_interval(6000.0), 500.0);
    }

    #[test]
    fn grid_lines_land_on_multiples() {
        // 1000 px canvas shown at 0.5: interval 100 → lines every 50 preview px.
        let mut c = canvas(500, 300, 255);
        draw_grid(
            &mut c,
            &View {
                region: Rect::new(0.0, 0.0, 1000.0, 600.0),
                scale: 0.5,
            },
        );
        let line = px(&c, 250, 150);
        assert!(line[2] > line[0], "line pixel is cyan-ish: {line:?}");
        let between = px(&c, 275, 175);
        assert_eq!(between, [255, 255, 255]);
        let edge = px(&c, 249, 160);
        assert!(edge[0] < 255, "dark edge beside the line");
    }

    #[test]
    fn region_outline_and_label() {
        let mut c = canvas(200, 200, 128);
        let reg = Region {
            index: 7,
            rect: RotRect {
                cx: 100.0,
                cy: 100.0,
                width: 120.0,
                height: 80.0,
                angle: 0.0,
            },
            confidence: 1.0,
        };
        draw_regions(
            &mut c,
            &View {
                region: Rect::new(0.0, 0.0, 200.0, 200.0),
                scale: 1.0,
            },
            &[reg],
        );
        // Top edge at y = 60: red core.
        let e = px(&c, 100, 60);
        assert!(e[0] > 200 && e[1] < 100, "{e:?}");
        // Centre has the label background or text.
        let ctr = px(&c, 100, 100);
        assert_ne!(ctr, [128, 128, 128]);
        // Far inside the rectangle stays untouched.
        assert_eq!(px(&c, 50, 75), [128, 128, 128]);
    }

    #[test]
    fn text_draws_digits() {
        let mut c = canvas(40, 20, 128);
        draw_text(&mut c, "-1", 2, 2, 2);
        assert_eq!(text_size("-1", 2), (22, 14));
        assert!(c.data.contains(&255) && c.data.contains(&0));
    }
}
