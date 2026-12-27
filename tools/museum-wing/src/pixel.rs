//! A small RGBA canvas for painting sprites by hand, plus the "pixel-art" treatment for
//! box art: area-average downscale, then a posterise with ordered (Bayer) dithering so
//! scraped covers sit next to hand-drawn sprites without looking pasted in.

use crate::font;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba(pub u8, pub u8, pub u8, pub u8);

impl Rgba {
    pub const CLEAR: Rgba = Rgba(0, 0, 0, 0);
    pub const fn rgb(r: u8, g: u8, b: u8) -> Rgba {
        Rgba(r, g, b, 255)
    }
    pub fn hex(v: u32) -> Rgba {
        Rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, 255)
    }
    /// Multiply brightness (0.0 black .. 1.0 same .. >1 brighter, clamped).
    pub fn shade(self, k: f32) -> Rgba {
        let f = |c: u8| ((c as f32) * k).round().clamp(0.0, 255.0) as u8;
        Rgba(f(self.0), f(self.1), f(self.2), self.3)
    }
    pub fn mix(self, o: Rgba, t: f32) -> Rgba {
        let f = |a: u8, b: u8| ((a as f32) + (b as f32 - a as f32) * t).round().clamp(0.0, 255.0) as u8;
        Rgba(f(self.0, o.0), f(self.1, o.1), f(self.2, o.2), f(self.3, o.3))
    }
}

#[derive(Clone, Debug)]
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub px: Vec<Rgba>,
}

/// 4x4 Bayer matrix, values 0..15.
pub const BAYER4: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

impl Canvas {
    pub fn new(w: usize, h: usize) -> Canvas {
        Canvas { w, h, px: vec![Rgba::CLEAR; w * h] }
    }

    pub fn get(&self, x: i32, y: i32) -> Rgba {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h {
            return Rgba::CLEAR;
        }
        self.px[y as usize * self.w + x as usize]
    }

    pub fn set(&mut self, x: i32, y: i32, c: Rgba) {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h || c.3 == 0 {
            return;
        }
        let i = y as usize * self.w + x as usize;
        if c.3 == 255 {
            self.px[i] = c;
        } else {
            let a = c.3 as f32 / 255.0;
            let d = self.px[i];
            let out = Rgba(c.0, c.1, c.2, 255).mix(d, 1.0 - a);
            self.px[i] = Rgba(out.0, out.1, out.2, d.3.max(c.3));
        }
    }

    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: Rgba) {
        for yy in y..y + h {
            for xx in x..x + w {
                self.set(xx, yy, c);
            }
        }
    }

    /// Makes a rectangle fully transparent (`rect` with a clear colour would draw nothing).
    pub fn clear_rect(&mut self, x: i32, y: i32, w: i32, h: i32) {
        for yy in y.max(0)..(y + h).min(self.h as i32) {
            for xx in x.max(0)..(x + w).min(self.w as i32) {
                self.px[yy as usize * self.w + xx as usize] = Rgba::CLEAR;
            }
        }
    }

    pub fn outline(&mut self, x: i32, y: i32, w: i32, h: i32, c: Rgba) {
        self.hline(x, y, w, c);
        self.hline(x, y + h - 1, w, c);
        self.vline(x, y, h, c);
        self.vline(x + w - 1, y, h, c);
    }

    pub fn hline(&mut self, x: i32, y: i32, w: i32, c: Rgba) {
        self.rect(x, y, w, 1, c);
    }

    pub fn vline(&mut self, x: i32, y: i32, h: i32, c: Rgba) {
        self.rect(x, y, 1, h, c);
    }

    /// Rectangle with the four corner pixels cut, the classic rounded pixel box.
    pub fn round_rect(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, c: Rgba) {
        for yy in 0..h {
            for xx in 0..w {
                let dx = if xx < r { r - xx } else if xx >= w - r { xx - (w - r - 1) } else { 0 };
                let dy = if yy < r { r - yy } else if yy >= h - r { yy - (h - r - 1) } else { 0 };
                if dx * dx + dy * dy <= r * r {
                    self.set(x + xx, y + yy, c);
                }
            }
        }
    }

    pub fn disc(&mut self, cx: i32, cy: i32, r: i32, c: Rgba) {
        for y in -r..=r {
            for x in -r..=r {
                if x * x + y * y <= r * r + r / 2 {
                    self.set(cx + x, cy + y, c);
                }
            }
        }
    }

    /// Vertical gradient between two colours, dithered so it has no banding.
    #[allow(clippy::too_many_arguments)]
    pub fn vgradient(&mut self, x: i32, y: i32, w: i32, h: i32, top: Rgba, bottom: Rgba, steps: u32) {
        for yy in 0..h {
            let t = yy as f32 / (h.max(2) - 1) as f32;
            for xx in 0..w {
                let b = BAYER4[(yy & 3) as usize][(xx & 3) as usize] as f32 / 16.0;
                let q = ((t * steps as f32 + b - 0.5).round().clamp(0.0, steps as f32)) / steps as f32;
                self.set(x + xx, y + yy, top.mix(bottom, q));
            }
        }
    }

    /// Paints a sprite written as text rows, one character per pixel; '.' or ' ' is clear.
    pub fn stamp(&mut self, x: i32, y: i32, rows: &[&str], palette: &[(char, Rgba)]) {
        for (j, row) in rows.iter().enumerate() {
            for (i, ch) in row.chars().enumerate() {
                if ch == '.' || ch == ' ' {
                    continue;
                }
                if let Some((_, c)) = palette.iter().find(|(k, _)| *k == ch) {
                    self.set(x + i as i32, y + j as i32, *c);
                }
            }
        }
    }

    pub fn blit(&mut self, src: &Canvas, x: i32, y: i32) {
        for j in 0..src.h as i32 {
            for i in 0..src.w as i32 {
                self.set(x + i, y + j, src.get(i, j));
            }
        }
    }

    /// Crops away fully transparent rows and columns around the picture.
    pub fn trim(&self) -> Canvas {
        let opaque = |x: usize, y: usize| self.px[y * self.w + x].3 > 0;
        let rows: Vec<usize> = (0..self.h).filter(|&y| (0..self.w).any(|x| opaque(x, y))).collect();
        let cols: Vec<usize> = (0..self.w).filter(|&x| (0..self.h).any(|y| opaque(x, y))).collect();
        let (Some(&y0), Some(&y1), Some(&x0), Some(&x1)) = (rows.first(), rows.last(), cols.first(), cols.last()) else {
            return Canvas::new(0, 0);
        };
        let mut out = Canvas::new(x1 - x0 + 1, y1 - y0 + 1);
        for y in y0..=y1 {
            for x in x0..=x1 {
                out.px[(y - y0) * out.w + (x - x0)] = self.px[y * self.w + x];
            }
        }
        out
    }

    pub fn flip_x(&self) -> Canvas {
        let mut out = Canvas::new(self.w, self.h);
        for y in 0..self.h {
            for x in 0..self.w {
                out.px[y * self.w + x] = self.px[y * self.w + (self.w - 1 - x)];
            }
        }
        out
    }

    /// One-pixel dark outline around every opaque shape (sprites read better on busy walls).
    pub fn with_outline(&self, c: Rgba) -> Canvas {
        let mut out = Canvas::new(self.w + 2, self.h + 2);
        for y in 0..out.h as i32 {
            for x in 0..out.w as i32 {
                if self.get(x - 1, y - 1).3 > 0 {
                    continue;
                }
                let near = [(-1, 0), (1, 0), (0, -1), (0, 1)].iter().any(|(dx, dy)| self.get(x - 1 + dx, y - 1 + dy).3 > 0);
                if near {
                    out.set(x, y, c);
                }
            }
        }
        out.blit(self, 1, 1);
        out
    }

    /// Draws ASCII text with the pixel font. Returns the width drawn.
    pub fn text(&mut self, x: i32, y: i32, s: &str, c: Rgba) -> i32 {
        let mut cx = x;
        for ch in s.chars() {
            let g = font::glyph(ch);
            for (row, bits) in g.iter().enumerate() {
                for col in 0..font::GLYPH_W {
                    if bits & (1 << (font::GLYPH_W - 1 - col)) != 0 {
                        self.set(cx + col as i32, y + row as i32, c);
                    }
                }
            }
            cx += font::ADVANCE as i32;
        }
        cx - x
    }

    /// Text with a one-pixel drop shadow.
    pub fn text_shadow(&mut self, x: i32, y: i32, s: &str, c: Rgba, shadow: Rgba) -> i32 {
        self.text(x + 1, y + 1, s, shadow);
        self.text(x, y, s, c)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.px.iter().flat_map(|p| [p.0, p.1, p.2, p.3]).collect()
    }

    pub fn from_rgba(w: usize, h: usize, bytes: &[u8]) -> Canvas {
        let px = bytes.as_chunks::<4>().0.iter().map(|c| Rgba(c[0], c[1], c[2], c[3])).collect();
        Canvas { w, h, px }
    }
}

/// Box-filter downscale (each output pixel averages the source pixels it covers).
pub fn downscale(src: &Canvas, w: usize, h: usize) -> Canvas {
    let mut out = Canvas::new(w, h);
    if src.w == 0 || src.h == 0 || w == 0 || h == 0 {
        return out;
    }
    for oy in 0..h {
        let y0 = oy * src.h / h;
        let y1 = ((oy + 1) * src.h / h).max(y0 + 1).min(src.h);
        for ox in 0..w {
            let x0 = ox * src.w / w;
            let x1 = ((ox + 1) * src.w / w).max(x0 + 1).min(src.w);
            let (mut r, mut g, mut b, mut a, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = src.px[y * src.w + x];
                    r += p.0 as u32;
                    g += p.1 as u32;
                    b += p.2 as u32;
                    a += p.3 as u32;
                    n += 1;
                }
            }
            out.px[oy * w + ox] = Rgba((r / n) as u8, (g / n) as u8, (b / n) as u8, (a / n) as u8);
        }
    }
    out
}

/// Posterises to `levels` steps per channel with 4x4 ordered dithering, after a little
/// contrast and saturation lift so small covers stay readable. Alpha becomes opaque.
pub fn pixelize(src: &Canvas, levels: u32) -> Canvas {
    let levels = levels.max(2);
    let step = 255.0 / (levels - 1) as f32;
    let mut out = src.clone();
    for y in 0..src.h {
        for x in 0..src.w {
            let p = src.px[y * src.w + x];
            let (r, g, b) = (p.0 as f32, p.1 as f32, p.2 as f32);
            let l = 0.299 * r + 0.587 * g + 0.114 * b;
            let sat = |c: f32| (l + (c - l) * 1.25 - 128.0) * 1.08 + 128.0;
            let d = (BAYER4[y & 3][x & 3] as f32 + 0.5) / 16.0 - 0.5;
            let q = |c: f32| ((sat(c) / step + d).round() * step).clamp(0.0, 255.0) as u8;
            out.px[y * src.w + x] = Rgba(q(r), q(g), q(b), 255);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_ignores_out_of_bounds_and_clear() {
        let mut c = Canvas::new(4, 4);
        c.set(-1, 0, Rgba::rgb(1, 2, 3));
        c.set(4, 4, Rgba::rgb(1, 2, 3));
        c.set(1, 1, Rgba::CLEAR);
        assert!(c.px.iter().all(|p| *p == Rgba::CLEAR));
        c.rect(1, 1, 2, 2, Rgba::rgb(9, 9, 9));
        assert_eq!(c.px.iter().filter(|p| p.3 == 255).count(), 4);
    }

    #[test]
    fn downscale_averages() {
        let mut c = Canvas::new(2, 2);
        c.px = vec![Rgba::rgb(0, 0, 0), Rgba::rgb(255, 255, 255), Rgba::rgb(0, 0, 0), Rgba::rgb(255, 255, 255)];
        let d = downscale(&c, 1, 1);
        assert_eq!(d.px[0], Rgba(127, 127, 127, 255));
        let up = downscale(&c, 4, 4);
        assert_eq!(up.w * up.h, 16, "upscaling still fills every pixel");
        assert!(up.px.iter().all(|p| p.3 == 255));
    }

    #[test]
    fn pixelize_uses_only_the_allowed_levels() {
        let mut c = Canvas::new(8, 8);
        for (i, p) in c.px.iter_mut().enumerate() {
            *p = Rgba((i * 4) as u8, (255 - i * 3) as u8, (i * 2) as u8, 255);
        }
        let out = pixelize(&c, 6);
        let allowed: Vec<u8> = (0..6).map(|i| (i as f32 * 51.0) as u8).collect();
        for p in &out.px {
            for ch in [p.0, p.1, p.2] {
                assert!(allowed.contains(&ch), "{ch} not on the 6-level grid");
            }
        }
    }

    #[test]
    fn stamp_and_outline() {
        let mut c = Canvas::new(3, 3);
        c.stamp(0, 0, &[".#.", "###", ".#."], &[('#', Rgba::rgb(255, 0, 0))]);
        assert_eq!(c.px.iter().filter(|p| p.3 > 0).count(), 5);
        let o = c.with_outline(Rgba::rgb(0, 0, 0));
        assert_eq!((o.w, o.h), (5, 5));
        assert_eq!(o.get(2, 0), Rgba::rgb(0, 0, 0), "outline above the top pixel");
        assert_eq!(o.get(2, 2), Rgba::rgb(255, 0, 0));
        assert_eq!(o.get(0, 0), Rgba::CLEAR, "outline is 4-connected, corners stay clear");
    }

    #[test]
    fn text_draws_pixels_and_reports_width() {
        let mut c = Canvas::new(40, 10);
        let w = c.text(0, 0, "Hi", Rgba::rgb(255, 255, 255));
        assert_eq!(w, 12);
        assert!(c.px.iter().any(|p| p.3 > 0));
    }
}
