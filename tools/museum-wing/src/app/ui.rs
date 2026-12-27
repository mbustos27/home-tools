//! Everything drawn on top of the hall: the status bars, cards, the map and the reader.

use super::gfx::{col, draw_at, draw_scaled, Art, Font};
use super::{Focus, Museum, Overlay, KEYS, READER_LINES};
use macroquad::prelude::*;
use museum_wing::art;
use museum_wing::covers;
use museum_wing::exhibits::{Item, WingKind};
use museum_wing::font;
use museum_wing::launch::Plan;
use museum_wing::layout::{self, Spot, SCREEN_H, SCREEN_W};
use museum_wing::reader::LineKind;

pub const CARD_TEXT_W: usize = 300;
pub const CARD_LINES: usize = 11;

const BAR: Color = Color { r: 0.08, g: 0.04, b: 0.1, a: 0.88 };
const DIM: Color = Color { r: 0.59, g: 0.51, b: 0.47, a: 1.0 };
const LILAC: Color = Color { r: 0.75, g: 0.67, b: 0.82, a: 1.0 };
const MINT: Color = Color { r: 0.47, g: 0.86, b: 0.75, a: 1.0 };

pub fn draw_hud(m: &Museum, f: &Font) {
    let here = layout::wing_index(&m.lay, m.x);
    let title = match here {
        Some(i) => format!("{}  -  {}", m.wings[i].name, count_label(&m.wings[i])),
        None => "Lobby".to_string(),
    };
    draw_rectangle(0.0, 0.0, font::text_width(&title) as f32 + 12.0, 13.0, BAR);
    f.draw(&title, 6.0, 3.0, col(art::GOLD_LIGHT));
    if !matches!(m.overlay, Overlay::None) {
        return;
    }
    // Bottom bar: the selected item on the left, what the buttons do on the right.
    let (name, hint): (Option<String>, Vec<(&str, &str)>) = match m.spot() {
        Spot::Column(w, c) => {
            let name = m.lay[w].game_at(c, m.row).map(|g| {
                let it = &m.wings[w].items[g];
                let tag = it.tag();
                let n = font::ellipsize(it.title(), 230);
                if tag.is_empty() { n } else { format!("{n}  {tag}") }
            });
            (name, vec![("A", "look"), ("Up/Dn", "row"), ("Y", "search")])
        }
        Spot::Console(_) | Spot::Plaque(_) | Spot::Arch(_) => (None, vec![("A", "about this wing"), ("LB/RB", "wing"), ("Start", "map")]),
        Spot::Lobby if m.at_board() => (None, vec![("A", "tonight"), ("Y", "search"), ("Start", "map")]),
        Spot::Lobby => (None, vec![("Y", "search"), ("Right", "walk"), ("Start", "map")]),
        Spot::Hall => (None, vec![("LB/RB", "wing"), ("Y", "search"), ("Start", "map")]),
    };
    draw_rectangle(0.0, SCREEN_H - 13.0, SCREEN_W, 13.0, BAR);
    if let Some(n) = name {
        f.draw(&n, 6.0, SCREEN_H - 10.0, col(art::CREAM));
    }
    let hw: f32 = hint.iter().map(|(k, w)| (font::text_width(k) + font::text_width(w)) as f32 + 4.0 + 10.0).sum::<f32>() - 10.0;
    button_bar(f, SCREEN_W - hw - 6.0, SCREEN_H - 10.0, &hint, false, 0.0);
    if let Some((msg, _)) = &m.toast {
        let w = font::text_width(msg) as f32 + 12.0;
        draw_rectangle((SCREEN_W - w) / 2.0, 16.0, w, 13.0, BAR);
        f.draw(msg, (SCREEN_W - w) / 2.0 + 6.0, 19.0, col(art::MARIGOLD));
    }
}

fn count_label(w: &museum_wing::exhibits::Wing) -> String {
    let n = w.items.len();
    let noun = match w.kind {
        WingKind::Games => "games",
        WingKind::Library => "books",
        WingKind::Machines => "machines",
    };
    let noun = if n == 1 { noun.trim_end_matches('s') } else { noun };
    format!("{n} {noun}")
}

fn panel(x: f32, y: f32, w: f32, h: f32) {
    draw_rectangle(0.0, 0.0, SCREEN_W, SCREEN_H, Color::from_rgba(8, 4, 10, 150));
    draw_rectangle(x + 3.0, y + 3.0, w, h, Color::from_rgba(0, 0, 0, 140));
    draw_rectangle(x, y, w, h, Color::from_rgba(34, 20, 38, 250));
    draw_rectangle_lines(x, y, w, h, 2.0, col(art::GOLD_DARK));
    draw_rectangle_lines(x + 3.0, y + 3.0, w - 6.0, h - 6.0, 1.0, col(art::GOLD));
}

fn button_bar(f: &Font, x: f32, y: f32, parts: &[(&str, &str)], highlight: bool, t: f64) {
    let mut cx = x;
    for (key, what) in parts {
        let kc = if highlight && (t * 4.0).sin() > 0.0 { art::GOLD_LIGHT } else { art::MARIGOLD };
        cx += f.draw(key, cx, y, col(kc)) + 4.0;
        cx += f.draw(what, cx, y, col(art::CREAM)) + 12.0;
    }
}

pub fn draw_overlay(m: &mut Museum, a: &mut Art, f: &Font, t: f64) {
    match m.overlay.clone() {
        Overlay::None => {}
        Overlay::Map { sel, letter } => draw_map(m, f, sel, letter),
        Overlay::WingCard { wing } => draw_wing_card(m, a, f, wing),
        Overlay::Card { wing, item, scroll, confirm, msg } => draw_card(m, a, f, wing, item, scroll, confirm, msg, t),
        Overlay::Reader(_) => draw_reader(m, f, t),
        Overlay::Find(view) => draw_find(m, f, &view, t),
        Overlay::Tonight { sel } => draw_tonight(m, f, sel),
    }
}

fn draw_map(m: &Museum, f: &Font, sel: usize, letter: Option<char>) {
    let rows = m.wings.len() + 1;
    let h = 44.0 + rows as f32 * 13.0;
    let (x, y, w) = (100.0, ((SCREEN_H - h) / 2.0).max(6.0), 280.0);
    panel(x, y, w, h);
    f.center("THE WINGS", x + w / 2.0, y + 8.0, col(art::GOLD_LIGHT));
    for i in 0..rows {
        let ly = y + 24.0 + i as f32 * 13.0;
        if i == sel {
            draw_rectangle(x + 8.0, ly - 3.0, w - 16.0, 12.0, Color::from_rgba(120, 50, 90, 255));
        }
        if i == m.wings.len() {
            f.draw("Leave the museum", x + 14.0, ly, col(art::CREAM));
            continue;
        }
        let wing = &m.wings[i];
        // Only console wings have a year; the others leave the column blank.
        let tag = if wing.kind == WingKind::Games { font::ellipsize(&wing.year_label, 42) } else { String::new() };
        f.draw(&tag, x + 14.0, ly, col(art::MARIGOLD));
        f.draw(&font::ellipsize(&wing.name, 150), x + 62.0, ly, col(art::CREAM));
        let right = if i == sel { format!("< {} >", letter.map(|c| c.to_string()).unwrap_or_else(|| "start".into())) } else { wing.items.len().to_string() };
        f.draw(&right, x + w - 14.0 - font::text_width(&right) as f32, ly, if i == sel { col(art::GOLD_LIGHT) } else { LILAC });
    }
    let foot = if sel < m.wings.len() { "Left/Right: jump to a letter" } else { "A: close the museum" };
    f.draw(foot, x + 14.0, y + h - 14.0, DIM);
}

fn draw_wing_card(m: &Museum, a: &Art, f: &Font, wing: usize) {
    let wg = &m.wings[wing];
    let (x, y, w, h) = (36.0, 22.0, 408.0, 226.0);
    panel(x, y, w, h);
    let ct = &a.centerpieces[wing];
    let k = 2.0;
    draw_scaled(ct, x + 14.0 + (130.0 - ct.width() * k).max(0.0) / 2.0, y + 40.0, k);
    let tx = x + 160.0;
    f.shadow(&wg.name, tx, y + 12.0, col(art::GOLD_LIGHT));
    f.draw(&format!("{}, {}", wg.maker, wg.year_label), tx, y + 24.0, col(art::MARIGOLD));
    let mut ly = y + 40.0;
    for l in font::wrap(&wg.plaque, 236).iter().take(13) {
        f.draw(l, tx, ly, col(art::CREAM));
        ly += 10.0;
    }
    let mut facts = vec![count_label(wg)];
    if wg.kind == WingKind::Games {
        let on_pc = wg.items.iter().filter(|i| matches!(i, Item::Game(g) if g.on_pc)).count();
        let on_handheld = wg.items.iter().filter(|i| matches!(i, Item::Game(g) if g.on_handheld)).count();
        if on_pc > 0 {
            facts.push(format!("{on_pc} on this PC"));
        }
        if on_handheld > 0 {
            facts.push(format!("{on_handheld} on the handheld"));
        }
    }
    f.draw(&facts.join(", "), x + 14.0, y + h - 42.0, LILAC);
    f.draw(&format!("Plaque: {}", wg.plaque_source), x + 14.0, y + h - 30.0, DIM);
    let mut bar = vec![("B", "back")];
    if wg.wiki.is_some() && m.wikipedia.is_some() {
        bar.insert(0, ("Y", "read the full article"));
    }
    button_bar(f, x + 14.0, y + h - 16.0, &bar, false, 0.0);
}

#[allow(clippy::too_many_arguments)]
fn draw_card(m: &mut Museum, a: &mut Art, f: &Font, wing: usize, item: usize, scroll: usize, confirm: bool, msg: Option<String>, t: f64) {
    let plan = m.plan_for(wing, item);
    let it = m.wings[wing].items[item].clone();
    let wall = m.wings[wing].wall;
    let (x, y, w, h) = (26.0, 16.0, 428.0, 238.0);
    panel(x, y, w, h);
    let (cx, cy) = (x + 14.0, y + 16.0);
    let (bw, bh) = (covers::BIG.0 as f32, covers::BIG.1 as f32);
    draw_rectangle(cx - 4.0, cy - 4.0, bw + 8.0, bh + 8.0, col(art::GOLD_DARK));
    draw_rectangle(cx - 3.0, cy - 3.0, bw + 6.0, bh + 6.0, col(art::GOLD));
    draw_rectangle(cx - 1.0, cy - 1.0, bw + 2.0, bh + 2.0, col(art::INK));
    match m.covers.get(&(wing, item)) {
        Some((_, big)) => draw_at(big, cx, cy),
        None => {
            let tx = a.stand_in((wing, item), true, it.title(), None, wall, it.stand_in());
            draw_at(tx, cx, cy);
        }
    }
    // The fallen get marigolds around their portrait.
    if let Item::Part(p) = &it
        && p.fallen
    {
        for (mx, my) in [(cx - 7.0, cy - 7.0), (cx + bw, cy - 7.0), (cx - 7.0, cy + bh), (cx + bw, cy + bh), (cx + bw / 2.0 - 3.0, cy + bh + 2.0)] {
            draw_at(&a.marigold, mx, my);
        }
    }
    let tx = x + 114.0;
    let mut ly = y + 14.0;
    for l in font::wrap(it.title(), CARD_TEXT_W).iter().take(2) {
        f.shadow(l, tx, ly, col(art::GOLD_LIGHT));
        ly += 10.0;
    }
    ly += 2.0;
    let warm = matches!(&it, Item::Part(p) if p.fallen);
    for (i, fact) in it.facts().iter().take(6).enumerate() {
        f.draw(&font::ellipsize(fact, CARD_TEXT_W), tx, ly, if i == 0 || warm { col(art::MARIGOLD) } else { LILAC });
        ly += 10.0;
    }
    let place = it.place();
    if !place.is_empty() {
        f.draw(&font::ellipsize(&place, CARD_TEXT_W), tx, ly, MINT);
        ly += 10.0;
    }
    ly += 4.0;
    let lines = font::wrap(&it.body(), CARD_TEXT_W);
    for l in lines.iter().skip(scroll).take(CARD_LINES) {
        f.draw(l, tx, ly, col(art::CREAM));
        ly += 10.0;
    }
    if scroll + CARD_LINES < lines.len() {
        f.draw("v", x + w - 14.0, y + h - 44.0, col(art::GOLD));
    }
    // What the buttons do for this kind of thing.
    let mut bar: Vec<(&str, &str)> = Vec::new();
    match (&it, &plan) {
        (Item::Game(g), _) if !g.on_pc && g.on_handheld => bar.push(("A", if m.on_up_next(&g.system, &g.name) { "take off the handheld list" } else { "up next on the handheld" })),
        (Item::Game(_), Plan::No(_)) => {}
        (Item::Game(_), _) if confirm => bar.push(("A", "again to start")),
        (Item::Game(_), _) => bar.push(("A", "play")),
        (Item::Book(b), _) if b.is_zim() && m.library.access == museum_wing::library::Access::Open => bar.push(("A", "read")),
        _ => {}
    }
    if m.can_read_about(&it) {
        bar.push(("Y", "read about it"));
    }
    bar.push(("B", if confirm { "cancel" } else { "back" }));
    bar.push(("<>", "next"));
    button_bar(f, x + 14.0, y + h - 16.0, &bar, confirm, t);
    let note = match (&msg, &plan) {
        (Some(mm), _) => Some(mm.clone()),
        // A handheld game's card already says where it is; no need to repeat it below.
        (None, Plan::No(_)) if matches!(&it, Item::Game(g) if !g.on_pc && g.on_handheld) => None,
        (None, Plan::No(why)) if !why.is_empty() => Some(why.clone()),
        _ => None,
    };
    if let Some(n) = note {
        f.draw(&font::ellipsize(&n, 400), x + 14.0, y + h - 29.0, if msg.is_some() { col(art::MARIGOLD) } else { DIM });
    }
}

/// Search everything: a query box, the on-screen keyboard and the matches.
fn draw_find(m: &Museum, f: &Font, v: &super::FindView, t: f64) {
    let (x, y, w, h) = (14.0, 14.0, 452.0, 242.0);
    panel(x, y, w, h);
    let tx = x + 16.0;
    let ty = y + 12.0;
    f.draw("Search the museum", tx, ty, col(art::GOLD_LIGHT));
    draw_rectangle(tx, ty + 14.0, w - 32.0, 14.0, Color::from_rgba(14, 8, 16, 255));
    draw_rectangle_lines(tx, ty + 14.0, w - 32.0, 14.0, 1.0, col(art::GOLD_DARK));
    let qw = f.draw(&v.query, tx + 4.0, ty + 17.0, col(art::CREAM));
    if (t * 2.0).fract() < 0.5 {
        draw_rectangle(tx + 4.0 + qw, ty + 16.0, 1.0, 10.0, col(art::GOLD_LIGHT));
    }
    let ky = ty + 34.0;
    for (i, ch) in KEYS.chars().enumerate() {
        let kx = tx + i as f32 * 11.0;
        let on = v.focus == Focus::Keys && v.key == i;
        draw_rectangle(kx, ky, 10.0, 12.0, if on { col(art::GOLD) } else { Color::from_rgba(52, 34, 58, 255) });
        f.draw(&ch.to_string(), kx + 2.0, ky + 2.0, if on { col(art::INK) } else { col(art::CREAM) });
    }
    let ry = ky + 20.0;
    if v.rows() == 0 {
        let note = if v.query.trim().is_empty() { "Games, books and drives. Type, or pick letters with Left/Right and A." } else { "Nothing in the museum by that name." };
        f.draw(note, tx, ry, DIM);
    }
    for (row, &(wi, ii)) in v.results.iter().enumerate() {
        let ly = ry + row as f32 * 12.0;
        let on = v.focus == Focus::Hits && v.sel == row;
        if on {
            draw_rectangle(tx - 2.0, ly - 2.0, w - 28.0, 12.0, Color::from_rgba(120, 50, 90, 255));
        }
        let it = &m.wings[wi].items[ii];
        // Wing and year: two regional copies of one game stay told apart.
        let tag = it.tag();
        let where_ = font::ellipsize(&if tag.is_empty() { m.wings[wi].name.clone() } else { format!("{}  {tag}", m.wings[wi].name) }, 150);
        let ww = font::text_width(&where_) as f32;
        f.draw(&font::ellipsize(it.title(), 260), tx, ly, if on { col(art::GOLD_LIGHT) } else { col(art::CREAM) });
        f.draw(&where_, x + w - 18.0 - ww, ly, LILAC);
    }
    if v.wiki && !v.query.trim().is_empty() {
        let row = v.results.len();
        let ly = ry + row as f32 * 12.0;
        let on = v.focus == Focus::Hits && v.sel == row;
        if on {
            draw_rectangle(tx - 2.0, ly - 2.0, w - 28.0, 12.0, Color::from_rgba(120, 50, 90, 255));
        }
        f.draw(&font::ellipsize(&format!("Read about \"{}\" in Wikipedia", v.query.trim()), 420), tx, ly, MINT);
    }
    button_bar(f, x + 12.0, y + h - 14.0, &[("<>", "letter"), ("A", "type / open"), ("Dn", "results"), ("B", "close")], false, t);
}

/// The Tonight board, up close: pick an entry to walk to that game.
fn draw_tonight(m: &Museum, f: &Font, sel: usize) {
    let n = m.tonight.entries.len();
    let shown = n.clamp(1, TONIGHT_ROWS);
    let first = museum_wing::nav::window_start(sel, n, TONIGHT_ROWS);
    let h = 64.0 + shown as f32 * 22.0;
    let (x, y, w) = (60.0, ((SCREEN_H - h) / 2.0).max(8.0), 360.0);
    panel(x, y, w, h);
    f.center("TONIGHT", x + w / 2.0, y + 9.0, col(art::GOLD_LIGHT));
    if let Some(p) = &m.tonight.picker {
        f.center(p, x + w / 2.0, y + 22.0, col(art::MARIGOLD));
    }
    if n == 0 {
        f.draw("Nothing in progress or played lately.", x + 16.0, y + 42.0, DIM);
    }
    for (i, e) in m.tonight.entries.iter().enumerate().skip(first).take(TONIGHT_ROWS) {
        let ly = y + 40.0 + (i - first) as f32 * 22.0;
        if i == sel {
            draw_rectangle(x + 8.0, ly - 3.0, w - 16.0, 21.0, Color::from_rgba(120, 50, 90, 255));
        }
        let tag = match e.kind {
            museum_wing::tonight::Kind::InProgress => "NOW",
            museum_wing::tonight::Kind::UpNextHandheld => "HANDHELD",
            museum_wing::tonight::Kind::Recent => "LAST",
        };
        f.draw(tag, x + 14.0, ly, col(art::MARIGOLD));
        f.draw(&font::ellipsize(&e.title, 270), x + 50.0, ly, col(art::CREAM));
        f.draw(&font::ellipsize(&e.note, 270), x + 50.0, ly + 9.0, if e.target.is_some() { LILAC } else { DIM });
    }
    if n > TONIGHT_ROWS {
        f.draw(&format!("{}/{}", sel + 1, n), x + w - 40.0, y + h - 14.0, DIM);
    }
    button_bar(f, x + 12.0, y + h - 14.0, &[("A", "go to the game"), ("B", "close")], false, 0.0);
}

/// Rows the Tonight list shows at once (it scrolls past that).
const TONIGHT_ROWS: usize = 8;

fn draw_reader(m: &Museum, f: &Font, t: f64) {
    let Overlay::Reader(view) = &m.overlay else { return };
    let (x, y, w, h) = (14.0, 14.0, 452.0, 242.0);
    panel(x, y, w, h);
    // Header: the book's name like a running head.
    let head = view.book_name.to_uppercase().to_string();
    f.draw(&font::ellipsize(&head, 300), x + 12.0, y + 8.0, col(art::MARIGOLD));
    if view.loading() {
        let dots = ".".repeat(((t * 3.0) as usize % 3) + 1);
        f.draw(&format!("turning pages{dots}"), x + w - 110.0, y + 8.0, DIM);
    }
    draw_rectangle(x + 10.0, y + 19.0, w - 20.0, 1.0, col(art::GOLD_DARK));
    let tx = x + 16.0;
    let ty = y + 24.0;
    if let Some(s) = &view.search {
        draw_search(f, s, x, y, w, h, t);
        return;
    }
    // With no page yet the error fills the page; over a page it goes in the footer.
    if let Some(err) = &view.error {
        if view.article.is_none() {
            for (i, l) in font::wrap(err, 400).iter().enumerate() {
                f.draw(l, tx, ty + i as f32 * 10.0, col(art::MARIGOLD));
            }
        } else {
            f.draw(&font::ellipsize(err, 420), tx, y + h - 26.0, col(art::MARIGOLD));
        }
    }
    if let Some(article) = &view.article {
        for (i, line) in article.lines.iter().skip(view.scroll).take(READER_LINES).enumerate() {
            let ly = ty + i as f32 * 10.0;
            let mut lx = tx + (line.indent * font::ADVANCE) as f32;
            match line.kind {
                LineKind::Rule => {
                    draw_rectangle(tx, ly + 4.0, 408.0, 1.0, col(art::GOLD_DARK));
                    continue;
                }
                LineKind::Quote => draw_rectangle(tx + 2.0, ly - 1.0, 2.0, 10.0, col(art::GOLD_DARK)),
                _ => {}
            }
            for span in &line.spans {
                let base = match line.kind {
                    LineKind::Title => col(art::GOLD_LIGHT),
                    LineKind::Heading => col(art::MARIGOLD),
                    LineKind::Pre => LILAC,
                    _ => col(art::CREAM),
                };
                let color = match span.link {
                    Some(k) if view.link == Some(k) => {
                        let wpx = font::text_width(&span.text) as f32;
                        draw_rectangle(lx - 1.0, ly - 1.0, wpx + 2.0, 10.0, col(art::GOLD));
                        col(art::INK)
                    }
                    Some(_) => MINT,
                    None => base,
                };
                let wpx = if line.kind == LineKind::Title { f.shadow(&span.text, lx, ly, color) } else { f.draw(&span.text, lx, ly, color) };
                if span.link.is_some() && view.link != span.link {
                    draw_rectangle(lx, ly + 8.0, wpx - 1.0, 1.0, Color::from_rgba(80, 170, 150, 255));
                }
                lx += wpx;
            }
        }
        // Scroll bar.
        let total = article.lines.len().max(1) as f32;
        if total > READER_LINES as f32 {
            let bar_h = (h - 50.0) * (READER_LINES as f32 / total).min(1.0);
            let bar_y = ty + (h - 50.0 - bar_h) * (view.scroll as f32 / (total - READER_LINES as f32).max(1.0));
            draw_rectangle(x + w - 9.0, ty, 3.0, h - 50.0, Color::from_rgba(60, 40, 60, 255));
            draw_rectangle(x + w - 9.0, bar_y, 3.0, bar_h.max(6.0), col(art::GOLD));
        }
        if let Some(n) = &article.notice
            && view.error.is_none()
        {
            f.draw(&font::ellipsize(n, 420), tx, y + h - 26.0, DIM);
        }
    }
    let bar: Vec<(&str, &str)> = vec![("Up/Dn", "scroll"), ("<>", "links"), ("A", "open link"), ("Y", "search"), ("B", if view.history.len() > 1 { "back a page" } else { "close" })];
    button_bar(f, x + 12.0, y + h - 14.0, &bar, false, t);
}

fn draw_search(f: &Font, s: &super::Search, x: f32, y: f32, w: f32, h: f32, t: f64) {
    let tx = x + 16.0;
    let ty = y + 26.0;
    f.draw("Search this book", tx, ty, col(art::GOLD_LIGHT));
    // The query box with a blinking cursor.
    draw_rectangle(tx, ty + 14.0, w - 32.0, 14.0, Color::from_rgba(14, 8, 16, 255));
    draw_rectangle_lines(tx, ty + 14.0, w - 32.0, 14.0, 1.0, col(art::GOLD_DARK));
    let qw = f.draw(&s.query, tx + 4.0, ty + 17.0, col(art::CREAM));
    if (t * 2.0).fract() < 0.5 {
        draw_rectangle(tx + 4.0 + qw, ty + 16.0, 1.0, 10.0, col(art::GOLD_LIGHT));
    }
    // On-screen keyboard, one row, for the controller.
    let ky = ty + 34.0;
    for (i, ch) in KEYS.chars().enumerate() {
        let kx = tx + i as f32 * 11.0;
        let label = match ch {
            '_' => "_".to_string(),
            '<' => "<".to_string(),
            c => c.to_string(),
        };
        let on = s.focus == Focus::Keys && s.key == i;
        draw_rectangle(kx, ky, 10.0, 12.0, if on { col(art::GOLD) } else { Color::from_rgba(52, 34, 58, 255) });
        f.draw(&label, kx + 2.0, ky + 2.0, if on { col(art::INK) } else { col(art::CREAM) });
    }
    // Results.
    let ry = ky + 20.0;
    if s.hits.is_empty() {
        let note = if s.query.trim().is_empty() { "Type, or pick letters with Left/Right and A." } else if s.asked == s.query { "No titles start like that." } else { "" };
        f.draw(note, tx, ry, Color::from_rgba(150, 130, 120, 255));
    }
    for (i, hit) in s.hits.iter().take(super::MAX_HITS).enumerate() {
        let ly = ry + i as f32 * 11.0;
        let on = s.focus == super::Focus::Hits && s.sel == i;
        if on {
            draw_rectangle(tx - 2.0, ly - 2.0, w - 28.0, 11.0, Color::from_rgba(120, 50, 90, 255));
        }
        f.draw(&font::ellipsize(&hit.title, 400), tx, ly, if on { col(art::GOLD_LIGHT) } else { col(art::CREAM) });
    }
    let bar = [("<>", "letter"), ("A", "type / open"), ("Dn", "results"), ("B", "close search")];
    button_bar(f, x + 12.0, y + h - 14.0, &bar, false, t);
}
