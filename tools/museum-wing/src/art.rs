//! Every hand-made sprite in the museum, painted into canvases at start-up:
//! the catrin curator, the consoles on their ofrenda pedestals, frames, papel picado,
//! marigolds, candles, the floor and the walls. 32-bit era look: rich colours, dithered
//! light, one-pixel dark outlines.

use crate::consoles::Shape;
use crate::exhibits::StandIn;
use crate::machines::PartKind;
use crate::pixel::{Canvas, Rgba};

// ---------------------------------------------------------------- palette

pub const INK: Rgba = Rgba::rgb(26, 16, 30);
pub const BONE: Rgba = Rgba::rgb(242, 234, 216);
pub const BONE_SHADE: Rgba = Rgba::rgb(198, 184, 166);
pub const MARIGOLD: Rgba = Rgba::rgb(255, 150, 28);
pub const MARIGOLD_DARK: Rgba = Rgba::rgb(206, 88, 18);
pub const GOLD: Rgba = Rgba::rgb(242, 196, 64);
pub const GOLD_DARK: Rgba = Rgba::rgb(168, 116, 36);
pub const GOLD_LIGHT: Rgba = Rgba::rgb(255, 238, 150);
pub const MAGENTA: Rgba = Rgba::rgb(232, 64, 140);
pub const TEAL: Rgba = Rgba::rgb(52, 196, 186);
pub const PURPLE: Rgba = Rgba::rgb(120, 70, 190);
pub const LIME: Rgba = Rgba::rgb(150, 210, 60);
pub const CREAM: Rgba = Rgba::rgb(250, 240, 214);

// ---------------------------------------------------------------- consoles

fn bevel(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, body: Rgba) {
    c.rect(x, y, w, h, body);
    c.hline(x, y, w, body.shade(1.25));
    c.vline(x, y, h, body.shade(1.15));
    c.hline(x, y + h - 1, w, body.shade(0.65));
    c.vline(x + w - 1, y, h, body.shade(0.75));
}

fn dpad(c: &mut Canvas, x: i32, y: i32, col: Rgba) {
    c.rect(x + 2, y, 2, 6, col);
    c.rect(x, y + 2, 6, 2, col);
    c.set(x + 2, y, col.shade(1.6));
}

fn buttons(c: &mut Canvas, x: i32, y: i32, a: Rgba, b: Rgba) {
    c.disc(x + 5, y + 1, 1, a);
    c.disc(x + 1, y + 3, 1, b);
    c.set(x + 5, y, a.shade(1.5));
    c.set(x + 1, y + 2, b.shade(1.5));
}

fn screen(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, tint: Rgba, glow: Rgba) {
    c.rect(x - 1, y - 1, w + 2, h + 2, INK);
    c.vgradient(x, y, w, h, glow, tint, 4);
    // A reflection streak.
    for i in 0..(w.min(h) / 2) {
        c.set(x + 2 + i, y + h / 2 - i, Rgba(255, 255, 255, 70));
    }
}

/// The console standing on its pedestal, about 60 x 50 px.
pub fn console_sprite(shape: Shape) -> Canvas {
    let mut c = Canvas::new(64, 52);
    match shape {
        Shape::GameBoy => {
            let body = Rgba::rgb(196, 192, 182);
            bevel(&mut c, 18, 2, 28, 46, body);
            c.round_rect(21, 5, 22, 18, 2, Rgba::rgb(92, 90, 104));
            screen(&mut c, 24, 8, 16, 13, Rgba::rgb(110, 140, 40), Rgba::rgb(170, 196, 70));
            c.set(22, 9, Rgba::rgb(220, 30, 50));
            dpad(&mut c, 21, 28, INK);
            buttons(&mut c, 34, 28, Rgba::rgb(160, 30, 80), Rgba::rgb(160, 30, 80));
            for i in 0..4 {
                c.vline(37 + i * 2, 40, 5, body.shade(0.7));
            }
        }
        Shape::GameBoyColor => {
            let body = Rgba::rgb(130, 60, 190);
            bevel(&mut c, 19, 4, 26, 44, body);
            c.round_rect(21, 7, 22, 17, 2, Rgba::rgb(40, 34, 46));
            screen(&mut c, 24, 9, 16, 13, Rgba::rgb(60, 120, 170), Rgba::rgb(240, 160, 110));
            dpad(&mut c, 22, 29, INK);
            buttons(&mut c, 34, 29, INK, INK);
            c.rect(28, 42, 8, 2, body.shade(0.6));
        }
        Shape::GameBoyAdvance => {
            let body = Rgba::rgb(84, 70, 200);
            c.round_rect(4, 14, 56, 28, 8, body);
            c.round_rect(4, 14, 56, 4, 2, body.shade(1.25));
            c.rect(19, 17, 26, 20, Rgba::rgb(36, 34, 52));
            screen(&mut c, 22, 19, 20, 15, Rgba::rgb(60, 70, 160), Rgba::rgb(130, 200, 240));
            dpad(&mut c, 9, 23, INK);
            buttons(&mut c, 47, 23, Rgba::rgb(200, 200, 220), Rgba::rgb(200, 200, 220));
            c.rect(6, 12, 10, 3, body.shade(0.8));
            c.rect(48, 12, 10, 3, body.shade(0.8));
        }
        Shape::DualScreen => {
            let body = Rgba::rgb(190, 192, 204);
            bevel(&mut c, 10, 2, 44, 22, body);
            screen(&mut c, 20, 5, 24, 16, Rgba::rgb(40, 60, 140), Rgba::rgb(110, 170, 240));
            bevel(&mut c, 10, 25, 44, 23, body.shade(0.92));
            c.rect(10, 24, 44, 1, INK);
            screen(&mut c, 20, 28, 24, 16, Rgba::rgb(160, 60, 40), Rgba::rgb(250, 190, 90));
            dpad(&mut c, 12, 32, INK);
            buttons(&mut c, 46, 32, Rgba::rgb(60, 60, 70), Rgba::rgb(60, 60, 70));
            c.vline(50, 6, 14, Rgba::rgb(60, 60, 70));
        }
        Shape::ThreeDs => {
            let body = Rgba::rgb(170, 30, 48);
            bevel(&mut c, 10, 2, 44, 22, body);
            screen(&mut c, 15, 5, 34, 16, Rgba::rgb(40, 110, 60), Rgba::rgb(140, 230, 140));
            bevel(&mut c, 10, 25, 44, 23, body.shade(0.9));
            c.rect(10, 24, 44, 1, INK);
            screen(&mut c, 21, 28, 22, 16, Rgba::rgb(60, 60, 140), Rgba::rgb(160, 160, 240));
            c.disc(15, 31, 2, Rgba::rgb(90, 90, 96));
            dpad(&mut c, 12, 37, INK);
            buttons(&mut c, 46, 31, Rgba::rgb(240, 240, 240), Rgba::rgb(240, 240, 240));
        }
        Shape::PlayStation => {
            let body = Rgba::rgb(190, 188, 182);
            bevel(&mut c, 4, 22, 56, 22, body);
            c.disc(22, 30, 9, body.shade(0.9));
            c.disc(22, 30, 8, body.shade(1.05));
            c.disc(22, 30, 2, body.shade(0.7));
            c.rect(38, 26, 6, 3, Rgba::rgb(110, 110, 110));
            c.rect(46, 26, 6, 3, Rgba::rgb(110, 110, 110));
            c.rect(40, 36, 2, 2, Rgba::rgb(40, 200, 80));
            for (i, col) in [Rgba::rgb(230, 40, 50), Rgba::rgb(250, 200, 30), Rgba::rgb(40, 160, 90), Rgba::rgb(40, 90, 210)].iter().enumerate() {
                c.rect(8 + i as i32 * 2, 40, 2, 2, *col);
            }
            // The grey pad.
            c.round_rect(16, 45, 30, 7, 3, body.shade(0.85));
            dpad(&mut c, 19, 45, Rgba::rgb(70, 70, 70));
        }
        Shape::PlayStation2 => {
            let body = Rgba::rgb(30, 30, 36);
            bevel(&mut c, 22, 2, 20, 46, body);
            for y in (6..44).step_by(4) {
                c.hline(24, y, 16, body.shade(1.6));
            }
            c.rect(40, 8, 1, 32, Rgba::rgb(40, 90, 220));
            c.rect(26, 44, 2, 2, Rgba::rgb(40, 200, 80));
            c.rect(30, 44, 2, 2, Rgba::rgb(40, 110, 230));
        }
        Shape::PlayStation3 => {
            let body = Rgba::rgb(22, 22, 26);
            c.round_rect(6, 20, 52, 26, 4, body);
            c.round_rect(6, 20, 52, 4, 2, body.shade(2.4));
            c.hline(10, 24, 44, Rgba::rgb(200, 200, 210));
            c.rect(14, 34, 22, 1, body.shade(2.0));
            c.rect(46, 30, 4, 2, Rgba::rgb(40, 200, 80));
        }
        Shape::Switch => {
            c.round_rect(4, 14, 10, 30, 4, Rgba::rgb(20, 180, 220));
            c.round_rect(50, 14, 10, 30, 4, Rgba::rgb(250, 70, 60));
            c.rect(12, 14, 40, 30, Rgba::rgb(36, 36, 42));
            screen(&mut c, 15, 17, 34, 24, Rgba::rgb(220, 40, 40), Rgba::rgb(250, 160, 60));
            c.disc(9, 22, 2, INK);
            buttons(&mut c, 51, 20, INK, INK);
            c.disc(55, 34, 2, INK);
            dpad(&mut c, 6, 32, INK);
        }
        Shape::Phone => {
            let body = Rgba::rgb(40, 40, 48);
            c.round_rect(8, 16, 48, 28, 6, body);
            screen(&mut c, 18, 19, 28, 22, Rgba::rgb(40, 120, 70), Rgba::rgb(140, 230, 120));
            c.disc(13, 26, 3, Rgba::rgb(70, 70, 80));
            c.disc(51, 26, 3, Rgba::rgb(70, 70, 80));
            buttons(&mut c, 47, 33, Rgba::rgb(230, 70, 70), Rgba::rgb(60, 140, 230));
            dpad(&mut c, 10, 33, INK);
        }
        Shape::GamingPc => {
            let body = Rgba::rgb(28, 28, 36);
            bevel(&mut c, 34, 4, 22, 44, body);
            c.rect(37, 8, 16, 26, Rgba::rgb(14, 14, 20));
            for (i, col) in [MAGENTA, TEAL, PURPLE].iter().enumerate() {
                c.disc(45, 13 + i as i32 * 8, 3, *col);
                c.disc(45, 13 + i as i32 * 8, 1, INK);
            }
            c.rect(38, 40, 14, 2, Rgba::rgb(60, 220, 160));
            // Monitor and keyboard.
            bevel(&mut c, 2, 10, 30, 22, Rgba::rgb(40, 40, 50));
            screen(&mut c, 4, 12, 26, 17, Rgba::rgb(30, 60, 120), Rgba::rgb(80, 200, 220));
            c.rect(15, 32, 4, 6, Rgba::rgb(40, 40, 50));
            c.rect(8, 38, 18, 2, Rgba::rgb(40, 40, 50));
            c.rect(2, 44, 30, 4, Rgba::rgb(52, 52, 64));
            for x in (3..31).step_by(3) {
                c.set(x, 45, Rgba::rgb(110, 110, 130));
            }
        }
    }
    c.with_outline(INK).trim()
}

// ---------------------------------------------------------------- the ofrenda pedestal

/// A three-step ofrenda (altar) with a marigold garland, 96 x 48 px.
pub fn pedestal() -> Canvas {
    let mut c = Canvas::new(96, 48);
    let cloth = Rgba::rgb(120, 30, 70);
    let steps = [(4, 28, 88, 20), (12, 16, 72, 12), (22, 6, 52, 10)];
    for (i, (x, y, w, h)) in steps.iter().enumerate() {
        bevel(&mut c, *x, *y, *w, *h, cloth.shade(1.0 + i as f32 * 0.12));
        // Cut-paper fringe along the front edge.
        for xx in (*x..*x + *w).step_by(4) {
            c.set(xx + 1, y + 2, GOLD);
            c.set(xx + 2, y + 3, GOLD_DARK);
        }
    }
    // Marigold garland swags.
    for x in 4..92 {
        let y = 30 + ((x as f32 / 92.0 * std::f32::consts::PI * 3.0).sin().abs() * 5.0) as i32;
        let col = if x % 3 == 0 { MARIGOLD_DARK } else { MARIGOLD };
        c.set(x, y, col);
        c.set(x, y + 1, col.shade(0.85));
    }
    c.with_outline(INK)
}

/// A pillar candle with a flame; `flicker` 0..3 changes the flame.
pub fn candle(flicker: u32) -> Canvas {
    let mut c = Canvas::new(7, 16);
    c.rect(1, 7, 5, 9, CREAM);
    c.vline(5, 7, 9, BONE_SHADE);
    c.set(2, 7, Rgba::rgb(255, 255, 240));
    c.set(3, 6, INK);
    let h = [4, 5, 3, 5][(flicker % 4) as usize];
    for i in 0..h {
        let y = 5 - i;
        let col = if i == 0 { Rgba::rgb(255, 120, 30) } else if i < h - 1 { Rgba::rgb(255, 210, 80) } else { Rgba::rgb(255, 250, 200) };
        c.set(3, y, col);
        if i == 1 {
            c.set(2 + (flicker % 2) as i32 * 2, y, Rgba::rgb(255, 160, 40));
        }
    }
    c
}

/// Warm dithered halo for candlelight, radius `r`.
pub fn glow(r: i32) -> Canvas {
    let size = (r * 2 + 1) as usize;
    let mut c = Canvas::new(size, size);
    for y in 0..size as i32 {
        for x in 0..size as i32 {
            let d = (((x - r) * (x - r) + (y - r) * (y - r)) as f32).sqrt() / r as f32;
            if d > 1.0 {
                continue;
            }
            let strength = (1.0 - d) * 0.55;
            let thresh = (crate::pixel::BAYER4[(y & 3) as usize][(x & 3) as usize] as f32 + 0.5) / 16.0;
            if strength > thresh {
                c.set(x, y, Rgba(255, 190, 90, 70));
            }
        }
    }
    c
}

pub fn marigold() -> Canvas {
    let mut c = Canvas::new(7, 7);
    c.stamp(0, 0, &[".oOo...", "oOYOo..", "OYYYO..", "oOYOo..", ".oOo...", "..g....", "..g...."], &[('o', MARIGOLD_DARK), ('O', MARIGOLD), ('Y', Rgba::rgb(255, 214, 70)), ('g', Rgba::rgb(70, 130, 50))]);
    c
}

/// A sugar skull decoration for the arches.
pub fn sugar_skull() -> Canvas {
    let mut c = Canvas::new(12, 12);
    c.stamp(
        0,
        0,
        &["..WWWWWWW...", ".WWPWWWTWW..", "WWPTPWWWWWW.", "WEEEWWWEEEW.", "WEOEWWWEOEW.", "WEEEWPWEEEW.", "WWWWPEPWWWW.", ".WWWWWWWWW..", "..WKWKWKW...", "..WWWWWWW...", "............", "............"],
        &[('W', BONE), ('P', MAGENTA), ('T', TEAL), ('E', INK), ('O', MARIGOLD), ('K', INK)],
    );
    c.with_outline(INK)
}

// ---------------------------------------------------------------- frames, plaques, decor

/// Gold picture frame with an empty middle; the box art goes inside at (3,3).
pub fn picture_frame(w: usize, h: usize) -> Canvas {
    let mut c = Canvas::new(w, h);
    let (w, h) = (w as i32, h as i32);
    c.rect(0, 0, w, h, GOLD_DARK);
    c.rect(1, 1, w - 2, h - 2, GOLD);
    c.hline(1, 1, w - 2, GOLD_LIGHT);
    c.vline(1, 1, h - 2, GOLD_LIGHT);
    c.rect(2, 2, w - 4, h - 4, GOLD_DARK);
    c.clear_rect(3, 3, w - 6, h - 6);
    for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
        c.set(x, y, INK);
    }
    // Little ornaments at the corners.
    for (x, y) in [(1, 1), (w - 2, 1), (1, h - 2), (w - 2, h - 2)] {
        c.set(x, y, Rgba::rgb(255, 250, 210));
    }
    c
}

/// A string of papel picado (cut paper flags), `len` px wide, hanging from y=0.
pub fn papel_picado(len: usize, seed: u32) -> Canvas {
    let mut c = Canvas::new(len, 20);
    let colours = [MAGENTA, MARIGOLD, TEAL, PURPLE, LIME, Rgba::rgb(240, 60, 60)];
    let sag = |x: usize| -> i32 { ((x as f32 / len as f32 * std::f32::consts::PI).sin() * 5.0) as i32 };
    for x in 0..len {
        c.set(x as i32, sag(x), Rgba::rgb(230, 220, 200));
    }
    let mut i = seed as usize;
    let mut x = 6usize;
    while x + 12 < len {
        let col = colours[i % colours.len()];
        let y = sag(x + 6) + 1;
        let fx = x as i32;
        c.rect(fx, y, 12, 11, col);
        // Scalloped bottom edge.
        for dx in [1, 2, 4, 5, 7, 8, 10, 11] {
            c.set(fx + dx - 1, y + 11, col);
        }
        c.hline(fx, y, 12, col.shade(1.2));
        i += 1;
        x += 15;
    }
    // Cut-out pattern (a little flower). `set` skips clear pixels, so cut them directly.
    let mut x = 6usize;
    while x + 12 < len {
        let y = sag(x + 6) + 1;
        // Lace: a diagonal lattice of small cuts, like real papel picado (no spot can be
        // read as eyes and a mouth).
        let cuts: Vec<(i32, i32)> = (2i32..10).flat_map(|dx| (2i32..9).map(move |dy| (dx, dy))).filter(|(dx, dy)| (dx + dy) % 4 == 0 || (dx - dy).rem_euclid(4) == 0).collect();
        for (dx, dy) in cuts {
            let (px, py) = (x as i32 + dx, y + dy);
            if px >= 0 && py >= 0 && (px as usize) < c.w && (py as usize) < c.h {
                c.px[py as usize * c.w + px as usize] = Rgba::CLEAR;
            }
        }
        x += 15;
    }
    c
}

/// One floor tile row strip, 32 px wide and 48 tall: checkered marble in fake depth.
pub fn floor_tile() -> Canvas {
    let mut c = Canvas::new(32, 48);
    let a = Rgba::rgb(64, 44, 54);
    let b = Rgba::rgb(96, 70, 74);
    let rows = [(0, 8), (8, 10), (18, 13), (31, 17)];
    for (ri, (y, h)) in rows.iter().enumerate() {
        for half in 0..2 {
            let dark = (ri + half) % 2 == 0;
            let col = if dark { a } else { b };
            c.rect(half as i32 * 16, *y, 16, *h, col.shade(0.75 + ri as f32 * 0.1));
            c.hline(half as i32 * 16, *y, 16, col.shade(1.0 + ri as f32 * 0.12));
        }
    }
    // A thin reflective lip where wall meets floor.
    c.hline(0, 0, 32, Rgba::rgb(140, 100, 90));
    c
}

/// Wall panel 64 x 190 in a wing colour: dark top, wainscot, dado rail and a pilaster.
pub fn wall_panel(base: [u8; 3]) -> Canvas {
    let mut c = Canvas::new(64, 198);
    let wall = Rgba::rgb(base[0], base[1], base[2]);
    c.vgradient(0, 0, 64, 150, wall.shade(0.45), wall, 8);
    // Damask-ish pattern, very faint.
    for y in (8..146).step_by(16) {
        for x in (4..64).step_by(16) {
            let o = if (y / 16) % 2 == 0 { 0 } else { 8 };
            c.set(x + o, y, wall.shade(1.15));
            c.set(x + o - 1, y + 1, wall.shade(1.1));
            c.set(x + o + 1, y + 1, wall.shade(1.1));
            c.set(x + o, y + 2, wall.shade(1.15));
        }
    }
    // Dado rail and wainscot.
    c.rect(0, 150, 64, 3, GOLD_DARK);
    c.hline(0, 150, 64, GOLD);
    c.rect(0, 153, 64, 45, Rgba::rgb(58, 34, 34));
    for x in [4, 36] {
        c.outline(x, 159, 24, 32, Rgba::rgb(84, 52, 46));
        c.outline(x + 1, 160, 22, 30, Rgba::rgb(40, 22, 24));
    }
    c
}

/// Ceiling strip 64 x 24 with crown moulding.
pub fn ceiling() -> Canvas {
    let mut c = Canvas::new(64, 24);
    c.rect(0, 0, 64, 18, Rgba::rgb(20, 14, 24));
    c.rect(0, 18, 64, 3, Rgba::rgb(110, 76, 50));
    c.hline(0, 18, 64, Rgba::rgb(170, 120, 70));
    c.rect(0, 21, 64, 3, Rgba::rgb(60, 40, 34));
    for x in (2..64).step_by(6) {
        c.set(x, 22, Rgba::rgb(150, 104, 64));
    }
    c
}

/// A hanging lamp and its light cone (dithered, translucent), 72 x 140.
pub fn spotlight() -> Canvas {
    let mut c = Canvas::new(72, 150);
    c.vline(36, 0, 6, Rgba::rgb(80, 70, 60));
    c.rect(31, 6, 11, 5, GOLD_DARK);
    c.hline(31, 6, 11, GOLD);
    c.rect(33, 11, 7, 1, Rgba::rgb(255, 250, 210));
    for y in 12..150 {
        let t = (y - 12) as f32 / 138.0;
        let half = 4.0 + t * 30.0;
        for x in 0..72 {
            let d = (x as f32 - 36.0).abs();
            if d > half {
                continue;
            }
            let edge = 1.0 - d / half;
            let strength = (0.35 * (1.0 - t * 0.6) * (0.4 + edge)).min(0.5);
            let thresh = (crate::pixel::BAYER4[(y & 3) as usize][(x & 3) as usize] as f32 + 0.5) / 16.0;
            if strength > thresh {
                c.set(x, y, Rgba(255, 236, 170, 60));
            }
        }
    }
    c
}

/// Brass plaque with wrapped text, sized to fit.
pub fn plaque(title: &str, lines: &[String], footer: &str) -> Canvas {
    let w = 176;
    let h = 26 + lines.len() as i32 * 10 + 16;
    let mut c = Canvas::new(w as usize, h as usize);
    c.rect(0, 0, w, h, GOLD_DARK);
    c.rect(1, 1, w - 2, h - 2, Rgba::rgb(58, 40, 30));
    c.outline(3, 3, w - 6, h - 6, GOLD_DARK);
    for (x, y) in [(5, 5), (w - 6, 5), (5, h - 6), (w - 6, h - 6)] {
        c.set(x, y, GOLD_LIGHT);
    }
    let tx = (w - crate::font::text_width(title) as i32) / 2;
    c.text_shadow(tx.max(6), 9, title, GOLD_LIGHT, INK);
    c.hline(10, 20, w - 20, GOLD_DARK);
    for (i, l) in lines.iter().enumerate() {
        c.text(8, 25 + i as i32 * 10, l, CREAM);
    }
    let fx = w - 8 - crate::font::text_width(footer) as i32;
    c.text(fx.max(8), h - 13, footer, Rgba::rgb(170, 140, 100));
    c
}

/// Big arch sign text: each font pixel drawn as a 2x2 block with a drop shadow.
pub fn big_text(s: &str, col: Rgba) -> Canvas {
    let w = crate::font::text_width(s) * 2 + 2;
    let mut small = Canvas::new(w, 18);
    let mut cx = 0;
    for ch in s.chars() {
        let g = crate::font::glyph(ch);
        for (row, bits) in g.iter().enumerate() {
            for col_i in 0..crate::font::GLYPH_W {
                if bits & (1 << (crate::font::GLYPH_W - 1 - col_i)) != 0 {
                    let (x, y) = (cx + col_i as i32 * 2, row as i32 * 2);
                    small.rect(x + 1, y + 1, 2, 2, INK);
                    small.rect(x, y, 2, 2, col);
                    small.set(x, y, col.shade(1.25));
                }
            }
        }
        cx += crate::font::ADVANCE as i32 * 2;
    }
    small
}

/// Stand-in pictures for things with no scraped art: a disc in a case, a cartridge, a
/// clothbound book, a machine part, or a polaroid. The initials (or the full title when
/// there is room) go on the label.
pub fn stand_in(title: &str, short: Option<&str>, w: usize, h: usize, base: [u8; 3], kind: StandIn) -> Canvas {
    let mut c = Canvas::new(w, h);
    let (wi, hi) = (w as i32, h as i32);
    let col = Rgba::rgb(base[0], base[1], base[2]).shade(1.5);
    let initials: String = match short {
        Some(s) => s.to_string(),
        None => title.split_whitespace().filter_map(|w| w.chars().find(|c| c.is_ascii_alphanumeric())).take(2).collect::<String>().to_ascii_uppercase(),
    };
    let big = h >= 80;
    let label = |c: &mut Canvas, cx: i32, y: i32| {
        let tx = cx - crate::font::text_width(&initials) as i32 / 2;
        c.text_shadow(tx, y, &initials, CREAM, INK);
    };
    match kind {
        StandIn::Disc => {
            c.vgradient(0, 0, wi, hi, Rgba::rgb(40, 40, 52), Rgba::rgb(18, 18, 26), 4);
            c.rect(0, 0, (wi / 8).max(2), hi, Rgba::rgb(12, 12, 16));
            let r = (wi.min(hi) * 4 / 10).max(8);
            let (cx, cy) = (wi / 2 + wi / 16, if big { hi * 2 / 5 } else { hi / 2 });
            c.disc(cx, cy, r, Rgba::rgb(200, 204, 214));
            for (i, sheen) in [MAGENTA, GOLD, TEAL, PURPLE].iter().enumerate() {
                let a = 0.6 + i as f32 * 0.25;
                for k in 0..r {
                    c.set(cx + (a.cos() * k as f32) as i32, cy - (a.sin() * k as f32) as i32, Rgba(sheen.0, sheen.1, sheen.2, 150));
                }
            }
            c.disc(cx, cy, r / 3, col);
            c.disc(cx, cy, (r / 8).max(1), Rgba::rgb(18, 18, 26));
            label(&mut c, cx, cy - 4);
        }
        StandIn::Cart => {
            c.rect(0, 0, wi, hi, Rgba::rgb(14, 10, 18));
            let body = Rgba::rgb(150, 148, 158);
            c.round_rect(1, 1, wi - 2, hi - 2, 2, body);
            for y in (2..(hi / 6).max(3)).step_by(2) {
                c.hline(3, y, wi - 6, body.shade(0.8));
            }
            let (lx, ly, lw, lh) = (3, hi / 5, wi - 6, hi * 3 / 5);
            c.vgradient(lx, ly, lw, lh, col, col.shade(0.55), 4);
            c.outline(lx, ly, lw, lh, body.shade(0.6));
            label(&mut c, wi / 2, ly + lh / 2 - 4);
        }
        StandIn::Book => {
            // Clothbound cover: coloured by the title, gold rules and a title plate.
            let hue = title.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
            let covers = [Rgba::rgb(120, 34, 40), Rgba::rgb(34, 70, 110), Rgba::rgb(40, 96, 60), Rgba::rgb(96, 60, 120), Rgba::rgb(130, 86, 30)];
            let cover = covers[(hue % covers.len() as u32) as usize];
            c.vgradient(0, 0, wi, hi, cover.shade(1.2), cover.shade(0.7), 4);
            c.rect(0, 0, (wi / 7).max(2), hi, cover.shade(0.5));
            c.hline(2, 3, wi - 4, GOLD);
            c.hline(2, hi - 4, wi - 4, GOLD);
            let (py, ph) = (hi / 3, if big { hi / 3 } else { 12 });
            c.rect(4, py, wi - 8, ph, Rgba::rgb(240, 226, 190));
            c.outline(4, py, wi - 8, ph, GOLD_DARK);
            if big {
                for (i, l) in crate::font::wrap(title, w.saturating_sub(12)).iter().take(3).enumerate() {
                    let tx = (wi - crate::font::text_width(l) as i32) / 2;
                    c.text(tx.max(5), py + 3 + i as i32 * 10, l, INK);
                }
            } else {
                let tx = wi / 2 - crate::font::text_width(&initials) as i32 / 2;
                c.text(tx, py + 2, &initials, INK);
            }
        }
        StandIn::Part(kind) => {
            c.vgradient(0, 0, wi, hi, Rgba::rgb(30, 36, 46), Rgba::rgb(14, 16, 22), 4);
            let sprite = part_sprite(kind);
            let scale = if big { 2 } else { 1 };
            let (sw, sh) = (sprite.w as i32 * scale, sprite.h as i32 * scale);
            let (ox, oy) = ((wi - sw) / 2, (hi - sh) / 2 - if big { 10 } else { 0 });
            for y in 0..sh {
                for x in 0..sw {
                    c.set(ox + x, oy + y, sprite.get(x / scale, y / scale));
                }
            }
        }
        StandIn::Polaroid => {
            c.rect(0, 0, wi, hi, Rgba::rgb(244, 238, 226));
            c.vgradient(2, 2, wi - 4, hi * 7 / 10, col, col.shade(0.4), 4);
            label(&mut c, wi / 2, hi * 3 / 10);
        }
        StandIn::Plain => {
            c.vgradient(0, 0, wi, hi, col, col.shade(0.5), 4);
            label(&mut c, wi / 2, hi / 2 - 4);
        }
    }
    if big && !matches!(kind, StandIn::Book) {
        let lines = crate::font::wrap(title, w.saturating_sub(6));
        let n = lines.len().min(3) as i32;
        let y0 = hi - 4 - n * 10;
        c.rect(0, y0 - 3, wi, hi - y0 + 3, Rgba(14, 10, 18, 200));
        for (i, l) in lines.iter().take(3).enumerate() {
            let tx = (wi - crate::font::text_width(l) as i32) / 2;
            c.text(tx.max(2), y0 + i as i32 * 10, l, CREAM);
        }
    }
    c
}

/// Small (about 20 x 20) pictures of machine parts.
pub fn part_sprite(kind: PartKind) -> Canvas {
    let mut c = Canvas::new(22, 22);
    match kind {
        PartKind::Cpu => {
            c.rect(3, 3, 16, 16, Rgba::rgb(40, 110, 60));
            for i in (4..19).step_by(2) {
                c.set(i, 2, GOLD);
                c.set(i, 19, GOLD);
                c.set(2, i, GOLD);
                c.set(19, i, GOLD);
            }
            c.rect(6, 6, 10, 10, Rgba::rgb(190, 192, 200));
            c.hline(6, 6, 10, Rgba::rgb(230, 230, 236));
            c.set(7, 14, MARIGOLD);
        }
        PartKind::Gpu => {
            c.rect(1, 6, 20, 10, Rgba::rgb(30, 30, 36));
            c.disc(7, 11, 3, Rgba::rgb(70, 70, 80));
            c.disc(15, 11, 3, Rgba::rgb(70, 70, 80));
            c.disc(7, 11, 1, INK);
            c.disc(15, 11, 1, INK);
            c.hline(1, 6, 20, Rgba::rgb(220, 40, 50));
            for x in (3..19).step_by(2) {
                c.set(x, 17, GOLD);
            }
        }
        PartKind::Ram => {
            c.rect(1, 7, 20, 8, Rgba::rgb(30, 30, 40));
            c.hline(1, 7, 20, Rgba::rgb(230, 60, 120));
            for x in (3..19).step_by(4) {
                c.rect(x, 9, 3, 4, Rgba::rgb(60, 60, 74));
            }
            for x in (2..20).step_by(2) {
                c.set(x, 15, GOLD);
            }
        }
        PartKind::Board => {
            c.rect(2, 2, 18, 18, Rgba::rgb(36, 48, 40));
            c.rect(5, 5, 6, 6, Rgba::rgb(170, 170, 180));
            c.rect(13, 4, 2, 12, Rgba::rgb(60, 60, 70));
            c.rect(16, 4, 2, 12, Rgba::rgb(60, 60, 70));
            c.rect(4, 14, 8, 2, Rgba::rgb(30, 30, 36));
            c.set(18, 18, MARIGOLD);
        }
        PartKind::Nvme => {
            c.rect(1, 8, 20, 6, Rgba::rgb(30, 40, 60));
            c.rect(3, 9, 6, 4, INK);
            c.rect(11, 9, 6, 4, INK);
            c.hline(1, 8, 20, Rgba::rgb(70, 90, 130));
            c.rect(19, 9, 2, 4, GOLD);
        }
        PartKind::Ssd => {
            c.rect(3, 2, 16, 18, Rgba::rgb(60, 62, 74));
            c.rect(5, 5, 12, 8, Rgba::rgb(30, 30, 36));
            c.hline(5, 7, 12, Rgba::rgb(220, 220, 230));
            c.rect(6, 16, 10, 2, Rgba::rgb(40, 40, 48));
        }
        PartKind::Hdd => {
            c.rect(2, 2, 18, 18, Rgba::rgb(150, 154, 164));
            c.disc(10, 10, 6, Rgba::rgb(200, 204, 214));
            c.disc(10, 10, 1, Rgba::rgb(90, 90, 100));
            for i in 0..6 {
                c.set(15 - i, 15 - i / 2, Rgba::rgb(60, 60, 70));
            }
        }
        PartKind::Usb => {
            c.rect(4, 6, 12, 10, Rgba::rgb(200, 40, 50));
            c.rect(16, 8, 4, 6, Rgba::rgb(200, 200, 210));
            c.set(17, 10, INK);
            c.set(17, 12, INK);
        }
    }
    c.with_outline(INK)
}

// ---------------------------------------------------------------- centerpieces

/// A tall bookcase full of spines, for La Biblioteca.
pub fn bookcase() -> Canvas {
    let mut c = Canvas::new(56, 60);
    let wood = Rgba::rgb(110, 66, 36);
    c.rect(0, 0, 56, 60, wood.shade(0.7));
    c.rect(2, 2, 52, 56, Rgba::rgb(40, 24, 18));
    let spines = [Rgba::rgb(150, 40, 50), Rgba::rgb(40, 80, 130), Rgba::rgb(50, 110, 70), Rgba::rgb(130, 90, 30), Rgba::rgb(100, 60, 130), CREAM];
    for (row, y) in [4, 22, 40].iter().enumerate() {
        let mut x = 3;
        let mut k = row * 2;
        while x < 52 {
            let w = 3 + (k * 7 % 3) as i32;
            let h = 13 + (k * 5 % 4) as i32;
            let col = spines[k % spines.len()];
            c.rect(x, y + 16 - h, w, h, col);
            c.hline(x, y + 16 - h + 2, w, GOLD);
            x += w + 1;
            k += 1;
        }
        c.rect(2, y + 16, 52, 2, wood);
    }
    c.with_outline(INK)
}

/// An open PC case with glowing parts, for the Machine Room.
pub fn machine() -> Canvas {
    let mut c = Canvas::new(40, 56);
    c.rect(0, 0, 40, 56, Rgba::rgb(26, 26, 34));
    c.rect(3, 3, 34, 50, Rgba::rgb(12, 14, 20));
    c.rect(6, 6, 22, 28, Rgba::rgb(36, 48, 40));
    c.blit(&part_sprite(PartKind::Cpu), 8, 6);
    c.rect(6, 34, 28, 8, Rgba::rgb(30, 30, 36));
    c.hline(6, 34, 28, Rgba::rgb(220, 40, 50));
    c.rect(30, 8, 3, 22, Rgba::rgb(30, 30, 40));
    c.vline(30, 8, 22, Rgba::rgb(230, 60, 120));
    for (i, col) in [MAGENTA, TEAL, PURPLE].iter().enumerate() {
        c.disc(12 + i as i32 * 9, 48, 3, *col);
        c.disc(12 + i as i32 * 9, 48, 1, INK);
    }
    c.with_outline(INK)
}

/// A couch with two controllers and a TV, for Nuestras Noches.
pub fn couch() -> Canvas {
    let mut c = Canvas::new(64, 50);
    // TV.
    c.rect(18, 0, 28, 20, Rgba::rgb(20, 20, 26));
    c.vgradient(20, 2, 24, 15, Rgba::rgb(250, 160, 60), Rgba::rgb(200, 40, 90), 4);
    c.rect(30, 20, 4, 3, Rgba::rgb(20, 20, 26));
    // Couch.
    let cloth = Rgba::rgb(170, 60, 90);
    c.round_rect(2, 26, 60, 16, 3, cloth.shade(0.8));
    c.round_rect(6, 32, 52, 12, 2, cloth);
    c.round_rect(0, 30, 8, 14, 2, cloth.shade(0.9));
    c.round_rect(56, 30, 8, 14, 2, cloth.shade(0.9));
    c.rect(6, 44, 3, 4, Rgba::rgb(60, 36, 24));
    c.rect(55, 44, 3, 4, Rgba::rgb(60, 36, 24));
    // Two controllers on the cushions.
    for x in [18, 38] {
        c.round_rect(x, 34, 9, 5, 2, Rgba::rgb(40, 40, 50));
        c.set(x + 2, 36, TEAL);
        c.set(x + 6, 36, MAGENTA);
    }
    c.with_outline(INK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stand_ins_draw_for_every_kind() {
        let kinds = [StandIn::Disc, StandIn::Cart, StandIn::Plain, StandIn::Book, StandIn::Polaroid, StandIn::Part(PartKind::Cpu), StandIn::Part(PartKind::Hdd)];
        for k in kinds {
            for (w, h) in [(24, 34), (84, 118)] {
                let c = stand_in("Some Game Title", None, w, h, [80, 40, 60], k);
                assert_eq!((c.w, c.h), (w, h));
                assert!(c.px.iter().filter(|p| p.3 > 0).count() > w * h / 2, "{k:?} mostly empty");
            }
        }
    }

    #[test]
    fn centerpieces_and_parts_draw() {
        for c in [bookcase(), machine(), couch()] {
            assert!(c.px.iter().filter(|p| p.3 > 0).count() > 600);
        }
        for k in [PartKind::Cpu, PartKind::Gpu, PartKind::Ram, PartKind::Board, PartKind::Nvme, PartKind::Ssd, PartKind::Hdd, PartKind::Usb] {
            assert!(part_sprite(k).px.iter().filter(|p| p.3 > 0).count() > 60, "{k:?}");
        }
    }

    #[test]
    fn every_console_draws_something() {
        use crate::consoles::CONSOLES;
        for con in CONSOLES {
            let s = console_sprite(con.shape);
            let filled = s.px.iter().filter(|p| p.3 > 0).count();
            assert!(filled > 300, "{} sprite nearly empty ({filled})", con.id);
        }
    }

    #[test]
    fn papel_picado_has_holes() {
        let p = papel_picado(200, 0);
        let filled = p.px.iter().filter(|p| p.3 > 0).count();
        assert!(filled > 200 && filled < p.w * p.h / 2);
    }

    #[test]
    fn frame_has_an_open_middle() {
        let f = picture_frame(30, 40);
        assert_eq!(f.get(15, 20).3, 0);
        assert_eq!(f.get(0, 20).3, 255);
    }
}
