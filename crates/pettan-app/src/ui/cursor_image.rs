//! Pixels of the cursors that have no stock Win32 cursor: rotate and grabbing hand
//! (spec 05 §7.10). Pure: shapes are described on a 32-unit grid and rasterised at the
//! system cursor size, white with a black outline like the stock cursors. The window turns
//! them into monochrome cursors (`CreateCursor`), so no resource file is needed.

/// One cursor pixel. Monochrome cursors have no partial transparency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Px {
    Clear,
    Black,
    White,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorImage {
    /// Width and height in pixels.
    pub size: usize,
    pub hotspot: (usize, usize),
    /// Row-major, top row first.
    pub px: Vec<Px>,
}

/// The shapes are designed on this grid.
const GRID: f64 = 32.0;

impl CursorImage {
    pub fn get(&self, x: usize, y: usize) -> Px {
        self.px[y * self.size + x]
    }

    /// Bytes per row of a plane: 1 bit per pixel, padded to 16 bits (`CreateCursor`).
    pub fn stride(&self) -> usize {
        self.size.div_ceil(16) * 2
    }

    /// The AND and XOR planes of `CreateCursor`, most significant bit first. Clear is
    /// AND 1 / XOR 0, black AND 0 / XOR 0, white AND 0 / XOR 1.
    pub fn planes(&self) -> (Vec<u8>, Vec<u8>) {
        let stride = self.stride();
        let mut and = vec![0xff; stride * self.size];
        let mut xor = vec![0u8; stride * self.size];
        for y in 0..self.size {
            for x in 0..self.size {
                let (byte, bit) = (y * stride + x / 8, 0x80 >> (x % 8));
                match self.get(x, y) {
                    Px::Clear => {}
                    Px::Black => and[byte] &= !bit,
                    Px::White => {
                        and[byte] &= !bit;
                        xor[byte] |= bit;
                    }
                }
            }
        }
        (and, xor)
    }

    /// Rasterises `body` (a test on grid coordinates) at `size` pixels: white inside, a
    /// black outline about one grid unit wide around it, and black where `crease` is true
    /// inside the body.
    fn draw(
        size: usize,
        hotspot: (f64, f64),
        body: impl Fn(f64, f64) -> bool,
        crease: impl Fn(f64, f64) -> bool,
    ) -> CursorImage {
        let k = size as f64 / GRID;
        let inside: Vec<bool> = (0..size * size)
            .map(|i| {
                let (x, y) = ((i % size) as f64 + 0.5, (i / size) as f64 + 0.5);
                body(x / k, y / k)
            })
            .collect();
        let reach = (k.round() as isize).max(1);
        let near_body = |x: usize, y: usize| {
            (-reach..=reach).any(|dy| {
                (-reach..=reach).any(|dx| {
                    let (nx, ny) = (x as isize + dx, y as isize + dy);
                    (0..size as isize).contains(&nx)
                        && (0..size as isize).contains(&ny)
                        && inside[ny as usize * size + nx as usize]
                })
            })
        };
        let px = (0..size * size)
            .map(|i| {
                let (x, y) = (i % size, i / size);
                if inside[i] {
                    let (gx, gy) = ((x as f64 + 0.5) / k, (y as f64 + 0.5) / k);
                    if crease(gx, gy) {
                        Px::Black
                    } else {
                        Px::White
                    }
                } else if near_body(x, y) {
                    Px::Black
                } else {
                    Px::Clear
                }
            })
            .collect();
        let hot = |v: f64| ((v * k) as usize).min(size - 1);
        CursorImage {
            size,
            hotspot: (hot(hotspot.0), hot(hotspot.1)),
            px,
        }
    }
}

/// Distance from `p` to the segment `a`–`b`.
fn seg_dist(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

/// `p` inside the triangle `a b c` (either winding).
fn in_triangle(p: (f64, f64), a: (f64, f64), b: (f64, f64), c: (f64, f64)) -> bool {
    let cross = |u: (f64, f64), v: (f64, f64)| (v.0 - u.0) * (p.1 - u.1) - (v.1 - u.1) * (p.0 - u.0);
    let (d1, d2, d3) = (cross(a, b), cross(b, c), cross(c, a));
    let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(neg && pos)
}

/// A circular arrow around the hotspot: three quarters of a ring and an arrow head.
pub fn rotate_cursor(size: usize) -> CursorImage {
    const C: (f64, f64) = (16.0, 16.0);
    const R_IN: f64 = 5.5;
    const R_OUT: f64 = 8.5;
    // The ring runs clockwise (on screen) from END for 270°; the head sits at END and
    // points into the gap.
    const END: f64 = -50.0;
    let (s, c) = END.to_radians().sin_cos();
    let mid = (R_IN + R_OUT) / 2.0;
    let m = (C.0 + mid * c, C.1 + mid * s);
    let tip = (m.0 + 6.0 * s, m.1 - 6.0 * c);
    let b1 = (m.0 + 5.5 * c, m.1 + 5.5 * s);
    let b2 = (m.0 - 5.5 * c, m.1 - 5.5 * s);
    let body = move |x: f64, y: f64| {
        let (dx, dy) = (x - C.0, y - C.1);
        let r = dx.hypot(dy);
        let a = (dy.atan2(dx).to_degrees() - END).rem_euclid(360.0);
        ((R_IN..=R_OUT).contains(&r) && a <= 270.0) || in_triangle((x, y), tip, b1, b2)
    };
    CursorImage::draw(size, C, body, |_, _| false)
}

/// A closed hand seen from the back: folded fingers on top, the thumb on the left.
pub fn grabbing_cursor(size: usize) -> CursorImage {
    // Rounded rectangle test: inside the rectangle shrunk by `r`, within `r`.
    let rounded = |x: f64, y: f64, (x0, y0, x1, y1): (f64, f64, f64, f64), r: f64| {
        let cx = x.clamp(x0 + r, x1 - r);
        let cy = y.clamp(y0 + r, y1 - r);
        (x - cx).hypot(y - cy) <= r
    };
    const FINGERS: [f64; 4] = [11.0, 14.5, 18.0, 21.5];
    let body = move |x: f64, y: f64| {
        rounded(x, y, (9.0, 12.0, 23.5, 25.0), 3.5)
            || FINGERS
                .iter()
                .any(|&f| rounded(x, y, (f - 1.75, 9.0, f + 1.75, 15.0), 1.75))
            || seg_dist((x, y), (6.5, 14.5), (10.0, 19.0)) <= 2.0
    };
    // Gaps between the folded fingers.
    let crease = |x: f64, y: f64| {
        FINGERS[..3]
            .iter()
            .any(|&f| seg_dist((x, y), (f + 1.75, 10.5), (f + 1.75, 13.0)) <= 0.5)
    };
    CursorImage::draw(size, (16.0, 16.0), body, crease)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(img: &CursorImage, p: Px) -> usize {
        img.px.iter().filter(|&&q| q == p).count()
    }

    /// Like the stock cursors: every white pixel is fenced off from the background, so the
    /// cursor shows on light and dark images alike.
    fn assert_outlined(img: &CursorImage) {
        let n = img.size;
        for y in 0..n {
            for x in 0..n {
                if img.get(x, y) != Px::White {
                    continue;
                }
                assert!(x > 0 && y > 0 && x + 1 < n && y + 1 < n, "white at the edge");
                for (nx, ny) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                    assert_ne!(img.get(nx, ny), Px::Clear, "({x}, {y}) of {n}");
                }
            }
        }
    }

    #[test]
    fn shapes_are_outlined_at_every_size() {
        for size in [32, 48, 64] {
            for img in [rotate_cursor(size), grabbing_cursor(size)] {
                assert_eq!(img.px.len(), size * size);
                assert!(count(&img, Px::White) > size * size / 20, "{size}");
                assert!(count(&img, Px::Black) > size, "{size}");
                assert_outlined(&img);
            }
        }
        // Twice the size, about four times the pixels.
        let (a, b) = (rotate_cursor(32), rotate_cursor(64));
        let ratio = count(&b, Px::White) as f64 / count(&a, Px::White) as f64;
        assert!((3.0..5.0).contains(&ratio), "{ratio}");
    }

    #[test]
    fn hotspots_are_at_the_centre() {
        let r = rotate_cursor(32);
        assert_eq!(r.hotspot, (16, 16));
        // The centre of the ring is open.
        assert_eq!(r.get(16, 16), Px::Clear);
        assert_eq!(grabbing_cursor(64).hotspot, (32, 32));
        assert_eq!(grabbing_cursor(32).get(16, 18), Px::White, "inside the palm");
    }

    #[test]
    fn planes_follow_the_monochrome_cursor_encoding() {
        let img = CursorImage {
            size: 16,
            hotspot: (0, 0),
            px: (0..256)
                .map(|i| match i {
                    0 => Px::Black,
                    1 => Px::White,
                    17 => Px::White,
                    _ => Px::Clear,
                })
                .collect(),
        };
        let (and, xor) = img.planes();
        assert_eq!((and.len(), xor.len()), (32, 32));
        assert_eq!(and[0], 0b0011_1111);
        assert_eq!(xor[0], 0b0100_0000);
        assert_eq!((and[2], xor[2]), (0b1011_1111, 0b0100_0000));
        assert!(and[4..].iter().all(|&b| b == 0xff) && and[1] == 0xff);
        // Rows are padded to 16 bits.
        let wide = CursorImage {
            size: 24,
            hotspot: (0, 0),
            px: vec![Px::Clear; 24 * 24],
        };
        assert_eq!(wide.stride(), 4);
        assert_eq!(wide.planes().0.len(), 4 * 24);
    }
}
