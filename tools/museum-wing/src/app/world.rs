//! Drawing the hall: ceiling, walls, papel picado, the lobby, every wing's banner, arch,
//! ofrenda and frames, the floor, the curator and the marigold petals.

use super::gfx::{col, draw_at, draw_flipped, Art, Font, LOBBY_WALL};
use super::{Museum, Overlay};
use macroquad::prelude::*;
use museum_wing::art;
use museum_wing::exhibits::{Item, WingKind};
use museum_wing::layout::{self, Spot, FLOOR_Y, FRAME_H, FRAME_W, ROWS, SCREEN_W};
use museum_wing::pixel::Rgba;

fn wall_colour_at(m: &Museum, x: f32) -> [u8; 3] {
    match layout::wing_index(&m.lay, x) {
        Some(i) => m.wings[i].wall,
        None => LOBBY_WALL,
    }
}

pub fn draw_world(m: &Museum, a: &mut Art, f: &Font, cam: f32, t: f64) {
    let mut x = (cam / 64.0).floor() * 64.0;
    while x < cam + SCREEN_W + 64.0 {
        if let Some(tx) = a.walls.get(&wall_colour_at(m, x + 32.0)) {
            draw_at(tx, x - cam, 24.0);
        }
        draw_at(&a.ceiling, x - cam, 0.0);
        x += 64.0;
    }
    if cam < layout::LOBBY_W + 40.0 {
        draw_lobby(m, a, f, cam, t);
    }
    for wi in 0..m.lay.len() {
        let w = &m.lay[wi];
        if w.end < cam - 20.0 || w.start > cam + SCREEN_W + 20.0 {
            continue;
        }
        draw_wing(m, a, f, wi, cam, t);
    }
    // Papel picado hangs in front of the banners, a little slower than the walls.
    let pcam = cam * 0.92;
    let mut px = (pcam / 240.0).floor() * 240.0;
    let mut k = (pcam / 240.0).floor() as i64;
    while px < pcam + SCREEN_W + 240.0 {
        draw_at(&a.papel[k.rem_euclid(3) as usize], px - pcam, 24.0);
        px += 240.0;
        k += 1;
    }
    let mut fx = (cam / 32.0).floor() * 32.0;
    while fx < cam + SCREEN_W + 32.0 {
        draw_at(&a.floor, fx - cam, FLOOR_Y);
        fx += 32.0;
    }
}

fn draw_lobby(m: &Museum, a: &Art, f: &Font, cam: f32, t: f64) {
    let lx = -cam;
    draw_at(&a.lobby_title, lx + 34.0, 52.0);
    f.shadow("A pixel museum of your games and books.", lx + 34.0, 76.0, col(art::CREAM));
    // What is inside, counted by kind (kept short so it fits before the first arch).
    let mut parts = Vec::new();
    for (kind, noun) in [(WingKind::Games, "games"), (WingKind::Library, "books"), (WingKind::Machines, "machines")] {
        let n: usize = m.wings.iter().filter(|w| w.kind == kind).map(|w| w.items.len()).sum();
        if n > 0 {
            parts.push(format!("{n} {noun}"));
        }
    }
    f.shadow(&format!("{}.", parts.join(", ")), lx + 34.0, 88.0, Color::from_rgba(255, 200, 120, 255));
    f.shadow("Walk right to enter. Start for the map.", lx + 34.0, 100.0, Color::from_rgba(190, 170, 210, 255));
    draw_at(&a.spotlight, lx + 200.0, 24.0);
    draw_at(&a.pedestal, lx + 188.0, FLOOR_Y - 48.0);
    draw_texture_ex(&a.skull, (lx + 222.0).round(), FLOOR_Y - 48.0 - 26.0, WHITE, DrawTextureParams { dest_size: Some(vec2(28.0, 28.0)), ..Default::default() });
    let fl = ((t * 7.0) as usize) % 4;
    draw_at(&a.glow, lx + 191.0, FLOOR_Y - 52.0);
    draw_at(&a.glow, lx + 251.0, FLOOR_Y - 52.0);
    draw_at(&a.candles[fl], lx + 202.0, FLOOR_Y - 46.0);
    draw_at(&a.candles[(fl + 2) % 4], lx + 262.0, FLOOR_Y - 46.0);
    draw_board(m, f, lx + super::BOARD_X);
}

/// The Tonight board: a chalkboard on an easel with whose pick it is and the first entries.
fn draw_board(m: &Museum, f: &Font, bx: f32) {
    let (bw, bh, by) = (132.0, 96.0, 86.0);
    // Easel legs.
    draw_rectangle(bx + 18.0, by + bh, 4.0, FLOOR_Y - by - bh, Color::from_rgba(96, 60, 36, 255));
    draw_rectangle(bx + bw - 22.0, by + bh, 4.0, FLOOR_Y - by - bh, Color::from_rgba(96, 60, 36, 255));
    // Frame and slate.
    draw_rectangle(bx - 3.0, by - 3.0, bw + 6.0, bh + 6.0, Color::from_rgba(120, 76, 44, 255));
    draw_rectangle(bx - 3.0, by - 3.0, bw + 6.0, 1.0, Color::from_rgba(170, 120, 70, 255));
    draw_rectangle(bx, by, bw, bh, Color::from_rgba(30, 44, 38, 255));
    for (dx, dy) in [(9.0, 14.0), (60.0, 30.0), (100.0, 70.0), (30.0, 80.0)] {
        draw_rectangle(bx + dx, by + dy, 3.0, 1.0, Color::from_rgba(52, 68, 60, 255));
    }
    f.center("TONIGHT", bx + bw / 2.0, by + 5.0, col(art::GOLD_LIGHT));
    let mut ly = by + 17.0;
    if let Some(p) = &m.tonight.picker {
        f.center(&museum_wing::font::ellipsize(p, (bw - 8.0) as usize), bx + bw / 2.0, ly, col(art::MARIGOLD));
        ly += 13.0;
    }
    for e in m.tonight.entries.iter().take(6) {
        f.draw(&museum_wing::font::ellipsize(&e.title, (bw - 10.0) as usize), bx + 5.0, ly, Color::from_rgba(230, 236, 226, 255));
        ly += 10.0;
    }
    if m.tonight.entries.is_empty() {
        f.draw("Nothing yet.", bx + 5.0, ly, Color::from_rgba(150, 170, 160, 255));
    }
}

fn draw_wing(m: &Museum, a: &mut Art, f: &Font, wi: usize, cam: f32, t: f64) {
    let w = m.lay[wi].clone();
    let wing = &m.wings[wi];
    // Banner over the arch and the ofrenda, hung below the papel picado string.
    let banner = &a.banners[wi];
    let bw = banner.width();
    let bx = w.arch_x + (layout::ARCH_W + layout::PEDESTAL_W - bw) / 2.0 - cam;
    draw_rectangle((bx - 8.0).round(), 46.0, bw + 16.0, 34.0, Color::from_rgba(26, 16, 30, 210));
    draw_rectangle_lines((bx - 8.0).round(), 46.0, bw + 16.0, 34.0, 1.0, col(art::GOLD_DARK));
    draw_at(banner, bx, 50.0);
    let sub = format!("{}  {}", wing.maker, wing.year_label);
    f.center(&sub, bx + bw / 2.0, 69.0, col(art::MARIGOLD));
    // Arch columns crowned with sugar skulls.
    for cx in [w.arch_x + 8.0, w.arch_x + layout::ARCH_W - 20.0] {
        let x = (cx - cam).round();
        draw_rectangle(x, 96.0, 12.0, FLOOR_Y - 96.0, Color::from_rgba(70, 44, 40, 255));
        draw_rectangle(x, 96.0, 2.0, FLOOR_Y - 96.0, Color::from_rgba(120, 80, 60, 255));
        draw_rectangle(x + 10.0, 96.0, 2.0, FLOOR_Y - 96.0, Color::from_rgba(40, 24, 24, 255));
        draw_at(&a.skull, cx - cam - 1.0, 83.0);
    }
    // The ofrenda with the wing's centerpiece on the top step.
    let pcx = w.pedestal_x + layout::PEDESTAL_W / 2.0;
    draw_at(&a.spotlight, pcx - 36.0 - cam, 24.0);
    draw_at(&a.pedestal, pcx - 48.0 - cam, FLOOR_Y - 48.0);
    let ct = &a.centerpieces[wi];
    draw_at(ct, pcx - ct.width() / 2.0 - cam, FLOOR_Y - 48.0 + 8.0 - ct.height());
    let fl = ((t * 7.0) as usize + wi) % 4;
    for (gx, gy) in [(pcx - 37.0, FLOOR_Y - 36.0), (pcx + 36.0, FLOOR_Y - 36.0), (pcx - 27.0, FLOOR_Y - 24.0)] {
        draw_at(&a.glow, gx - 14.0 - cam, gy - 14.0);
    }
    draw_at(&a.candles[fl], pcx - 40.0 - cam, FLOOR_Y - 34.0);
    draw_at(&a.candles[(fl + 1) % 4], pcx + 33.0 - cam, FLOOR_Y - 34.0);
    draw_at(&a.candles[(fl + 3) % 4], pcx - 30.0 - cam, FLOOR_Y - 22.0);
    for (dx, dy) in [(-52.0, -6.0), (46.0, -5.0), (-44.0, -3.0), (52.0, -3.0)] {
        draw_at(&a.marigold, pcx + dx - cam, FLOOR_Y + dy);
    }
    // Plaque.
    let pl = &a.plaques[wi];
    draw_at(pl, w.plaque_x + (layout::PLAQUE_W - pl.width()) / 2.0 - cam, 70.0);
    // A wing with nothing to hang says why on the wall.
    if wing.items.is_empty() {
        if let Some(note) = &wing.empty_note {
            let x = w.frames_x - cam + 10.0;
            draw_rectangle(x - 4.0, 96.0, museum_wing::font::text_width(note) as f32 + 8.0, 14.0, Color::from_rgba(20, 10, 24, 220));
            f.draw(note, x, 99.0, col(art::MARIGOLD));
        }
        return;
    }
    // Frames.
    let c0 = (((cam - 40.0 - w.frames_x) / layout::COL_STEP).floor().max(0.0)) as usize;
    let c1 = (((cam + SCREEN_W + 40.0 - w.frames_x) / layout::COL_STEP).ceil().max(0.0) as usize).min(w.columns);
    for c in c0..c1 {
        for r in 0..ROWS {
            let Some(g) = w.game_at(c, r) else { continue };
            let (fx, fy) = w.frame_pos(g);
            let sx = fx - cam;
            let item = &wing.items[g];
            draw_rectangle(sx.round() + 2.0, fy + 2.0, FRAME_W, FRAME_H, Color::from_rgba(10, 6, 12, 110));
            if let Some((small, _)) = m.covers.get(&(wi, g)) {
                draw_at(small, sx + 3.0, fy + 3.0);
            } else if m.failed.contains(&(wi, g)) {
                let tx = a.stand_in((wi, g), false, item.title(), item.short().as_deref(), wing.wall, item.stand_in());
                draw_at(tx, sx + 3.0, fy + 3.0);
            } else {
                draw_rectangle(sx.round() + 3.0, fy + 3.0, 24.0, 34.0, Color::from_rgba(30, 20, 34, 255));
            }
            draw_at(&a.frame, sx, fy);
            // The front row (favourites and recently played) wears a gold star.
            if g < wing.front {
                // A 7 px marigold star with a dark outline, on the frame's top corner.
                let (stx, sty) = ((sx + FRAME_W - 8.0).round(), fy - 3.0);
                draw_rectangle(stx + 2.0, sty - 1.0, 3.0, 9.0, col(art::INK));
                draw_rectangle(stx - 1.0, sty + 2.0, 9.0, 3.0, col(art::INK));
                draw_rectangle(stx + 3.0, sty, 1.0, 7.0, col(art::MARIGOLD));
                draw_rectangle(stx, sty + 3.0, 7.0, 1.0, col(art::MARIGOLD));
                draw_rectangle(stx + 2.0, sty + 2.0, 3.0, 3.0, col(art::GOLD_LIGHT));
            }
            // The fallen get a black ribbon and marigolds.
            if let Item::Part(p) = item
                && p.fallen
            {
                // A black mourning bow at the top of the frame.
                let bx = (sx + FRAME_W / 2.0).round();
                draw_rectangle(bx - 5.0, fy - 2.0, 4.0, 3.0, BLACK);
                draw_rectangle(bx + 1.0, fy - 2.0, 4.0, 3.0, BLACK);
                draw_rectangle(bx - 1.0, fy - 1.0, 2.0, 2.0, Color::from_rgba(60, 50, 60, 255));
                draw_rectangle(bx - 2.0, fy + 1.0, 1.0, 4.0, BLACK);
                draw_rectangle(bx + 1.0, fy + 1.0, 1.0, 4.0, BLACK);
                draw_at(&a.marigold, sx + 22.0, fy + FRAME_H - 4.0);
                draw_at(&a.marigold, sx - 2.0, fy + FRAME_H - 4.0);
            }
        }
    }
    // Ofrenda for the fallen at the end of the Machine Room.
    if wing.kind == WingKind::Machines && wing.items.iter().any(|i| matches!(i, Item::Part(p) if p.fallen)) {
        let ox = w.frames_x + w.columns as f32 * layout::COL_STEP - cam;
        draw_at(&a.glow, ox - 4.0, FLOOR_Y - 30.0);
        draw_at(&a.candles[fl], ox + 4.0, FLOOR_Y - 18.0);
        draw_at(&a.candles[(fl + 2) % 4], ox + 14.0, FLOOR_Y - 18.0);
        draw_at(&a.marigold, ox, FLOOR_Y - 4.0);
        draw_at(&a.marigold, ox + 18.0, FLOOR_Y - 4.0);
    }
}

pub fn draw_selection(m: &Museum, cam: f32, t: f64) {
    if !matches!(m.overlay, Overlay::None) {
        return;
    }
    if let Spot::Column(w, c) = m.spot()
        && let Some(g) = m.lay[w].game_at(c, m.row)
    {
        let (fx, fy) = m.lay[w].frame_pos(g);
        let pulse = if (t * 3.0).sin() > 0.0 { art::GOLD_LIGHT } else { art::MARIGOLD };
        let x = (fx - cam - 3.0).round();
        draw_rectangle_lines(x - 1.0, fy - 4.0, FRAME_W + 8.0, FRAME_H + 8.0, 1.0, col(art::INK));
        draw_rectangle_lines(x, fy - 3.0, FRAME_W + 6.0, FRAME_H + 6.0, 3.0, col(pulse));
        // A marigold marker above the selected frame.
        let mx = (fx - cam + FRAME_W / 2.0 - 1.0).round();
        draw_rectangle(mx - 1.0, fy - 8.0, 4.0, 3.0, col(art::MARIGOLD));
        draw_rectangle(mx, fy - 9.0, 2.0, 5.0, col(art::MARIGOLD_DARK));
    }
}

pub fn draw_curator(m: &Museum, a: &Art, cam: f32, t: f64) {
    let greeting = m.spot() == Spot::Lobby && matches!(m.overlay, Overlay::None) && !m.walking && (t % 3.0) < 1.0;
    let frame = if m.walking {
        2 + ((m.walk_t * 7.0) as usize % 4)
    } else if greeting {
        6
    } else if (t % 4.0) > 3.85 {
        1
    } else {
        0
    };
    let tx = &a.curator[frame];
    draw_rectangle((m.x - cam - 11.0).round(), FLOOR_Y + 1.0, 22.0, 2.0, Color::from_rgba(10, 4, 10, 120));
    draw_flipped(tx, m.x - cam - tx.width() / 2.0, FLOOR_Y - tx.height() + 1.0, !m.facing_right);
}

pub fn draw_greeting(m: &Museum, f: &Font, cam: f32, t: f64) {
    if m.spot() != Spot::Lobby || !matches!(m.overlay, Overlay::None) {
        return;
    }
    let lines = ["Bienvenidos!", "Welcome to the museum."];
    let line = lines[((t / 3.0) as usize) % lines.len()];
    let w = museum_wing::font::text_width(line) as f32 + 10.0;
    let x = (m.x - cam - w / 2.0 + 8.0).clamp(2.0, SCREEN_W - w - 2.0);
    let y = FLOOR_Y - 84.0;
    draw_rectangle(x, y, w, 14.0, col(art::CREAM));
    draw_rectangle_lines(x, y, w, 14.0, 1.0, col(art::INK));
    let tx = (m.x - cam + 4.0).round();
    draw_rectangle(tx, y + 14.0, 3.0, 2.0, col(art::CREAM));
    draw_rectangle(tx + 1.0, y + 16.0, 1.0, 2.0, col(art::CREAM));
    f.draw(line, x + 5.0, y + 3.0, col(art::INK));
}

pub fn draw_petals(m: &mut Museum, dt: f32, t: f64) {
    for p in m.petals.iter_mut() {
        p.y += p.vy * dt;
        p.x += (p.vx + ((t as f32 + p.phase) * 1.3).sin() * 6.0) * dt;
        if p.y > FLOOR_Y + 30.0 {
            p.y = 20.0;
        }
        if p.x < -4.0 {
            p.x += SCREEN_W + 8.0;
        }
        if p.x > SCREEN_W + 4.0 {
            p.x -= SCREEN_W + 8.0;
        }
        let c: Rgba = if (p.phase * 10.0) as i32 % 3 == 0 { art::MARIGOLD_DARK } else { art::MARIGOLD };
        draw_rectangle(p.x.round(), p.y.round(), 2.0, 1.0, col(c));
        draw_rectangle(p.x.round() + 1.0, p.y.round() + 1.0, 1.0, 1.0, col(c.shade(0.8)));
    }
}
