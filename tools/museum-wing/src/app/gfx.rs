//! Textures, colours and the pixel font on the GPU side.

use macroquad::prelude::*;
use museum_wing::art;
use museum_wing::catrin;
use museum_wing::exhibits::{Centerpiece, StandIn, Wing};
use museum_wing::font;
use museum_wing::layout::{FRAME_H, FRAME_W};
use museum_wing::pixel::{Canvas, Rgba};
use std::collections::HashMap;

pub fn tex(c: &Canvas) -> Texture2D {
    let t = Texture2D::from_rgba8(c.w.max(1) as u16, c.h.max(1) as u16, &if c.px.is_empty() { vec![0; 4] } else { c.to_bytes() });
    t.set_filter(FilterMode::Nearest);
    t
}

pub fn col(c: Rgba) -> Color {
    Color::from_rgba(c.0, c.1, c.2, c.3)
}

pub fn draw_at(t: &Texture2D, x: f32, y: f32) {
    draw_texture(t, x.round(), y.round(), WHITE);
}

pub fn draw_flipped(t: &Texture2D, x: f32, y: f32, flip: bool) {
    draw_texture_ex(t, x.round(), y.round(), WHITE, DrawTextureParams { flip_x: flip, ..Default::default() });
}

pub fn draw_scaled(t: &Texture2D, x: f32, y: f32, k: f32) {
    draw_texture_ex(t, x.round(), y.round(), WHITE, DrawTextureParams { dest_size: Some(vec2(t.width() * k, t.height() * k)), ..Default::default() });
}

pub const SHADOW: Color = Color { r: 0.08, g: 0.04, b: 0.09, a: 1.0 };

pub struct Font {
    atlas: Texture2D,
}

impl Font {
    pub fn new() -> Font {
        let mut c = Canvas::new(95 * font::ADVANCE, font::GLYPH_H);
        for (i, ch) in (' '..='~').enumerate() {
            c.text((i * font::ADVANCE) as i32, 0, &ch.to_string(), Rgba::rgb(255, 255, 255));
        }
        Font { atlas: tex(&c) }
    }

    pub fn draw(&self, s: &str, x: f32, y: f32, color: Color) -> f32 {
        let mut cx = x.round();
        for ch in s.chars() {
            let idx = if (' '..='~').contains(&ch) { ch as usize - 32 } else { '?' as usize - 32 };
            draw_texture_ex(&self.atlas, cx, y.round(), color, DrawTextureParams { source: Some(Rect::new((idx * font::ADVANCE) as f32, 0.0, font::ADVANCE as f32, font::GLYPH_H as f32)), ..Default::default() });
            cx += font::ADVANCE as f32;
        }
        cx - x
    }

    pub fn shadow(&self, s: &str, x: f32, y: f32, color: Color) -> f32 {
        self.draw(s, x + 1.0, y + 1.0, SHADOW);
        self.draw(s, x, y, color)
    }

    pub fn center(&self, s: &str, cx: f32, y: f32, color: Color) {
        self.shadow(s, (cx - font::text_width(s) as f32 / 2.0).round(), y, color);
    }
}

pub const LOBBY_WALL: [u8; 3] = [86, 40, 58];

pub fn centerpiece_canvas(c: Centerpiece) -> Canvas {
    match c {
        Centerpiece::Console(shape) => art::console_sprite(shape),
        Centerpiece::Bookcase => art::bookcase(),
        Centerpiece::Machine => art::machine(),
        Centerpiece::Couch => art::couch(),
    }
}

/// Every texture the museum draws, made once at start-up (stand-ins on demand).
pub struct Art {
    pub curator: Vec<Texture2D>,
    pub centerpieces: Vec<Texture2D>,
    pub pedestal: Texture2D,
    pub candles: Vec<Texture2D>,
    pub glow: Texture2D,
    pub marigold: Texture2D,
    pub skull: Texture2D,
    pub frame: Texture2D,
    pub papel: Vec<Texture2D>,
    pub floor: Texture2D,
    pub ceiling: Texture2D,
    pub spotlight: Texture2D,
    pub walls: HashMap<[u8; 3], Texture2D>,
    pub plaques: Vec<Texture2D>,
    pub banners: Vec<Texture2D>,
    pub lobby_title: Texture2D,
    stand_ins: HashMap<(usize, usize, bool), Texture2D>,
}

impl Art {
    pub fn new(wings: &[Wing]) -> Art {
        let mut walls = HashMap::new();
        walls.insert(LOBBY_WALL, tex(&art::wall_panel(LOBBY_WALL)));
        for w in wings {
            walls.entry(w.wall).or_insert_with(|| tex(&art::wall_panel(w.wall)));
        }
        let plaques = wings
            .iter()
            .map(|w| {
                let mut lines = font::wrap(&w.plaque, 160);
                if lines.len() > 9 {
                    lines.truncate(9);
                    let last = lines[8].clone();
                    lines[8] = font::ellipsize(&format!("{last} ..."), 160);
                }
                tex(&art::plaque(&w.maker.to_uppercase(), &lines, &w.plaque_source))
            })
            .collect();
        Art {
            curator: catrin::frames().iter().map(tex).collect(),
            centerpieces: wings.iter().map(|w| tex(&centerpiece_canvas(w.centerpiece))).collect(),
            pedestal: tex(&art::pedestal()),
            candles: (0..4).map(|i| tex(&art::candle(i))).collect(),
            glow: tex(&art::glow(14)),
            marigold: tex(&art::marigold()),
            skull: tex(&art::sugar_skull()),
            frame: tex(&art::picture_frame(FRAME_W as usize, FRAME_H as usize)),
            papel: (0..3).map(|i| tex(&art::papel_picado(240, i * 2))).collect(),
            floor: tex(&art::floor_tile()),
            ceiling: tex(&art::ceiling()),
            spotlight: tex(&art::spotlight()),
            walls,
            plaques,
            banners: wings.iter().map(|w| tex(&art::big_text(&w.name, art::GOLD_LIGHT))).collect(),
            lobby_title: tex(&art::big_text("THE MUSEUM WING", art::GOLD_LIGHT)),
            stand_ins: HashMap::new(),
        }
    }

    /// The drawn stand-in for an item with no picture (small for the wall, big for cards).
    pub fn stand_in(&mut self, key: (usize, usize), big: bool, title: &str, short: Option<&str>, wall: [u8; 3], kind: StandIn) -> &Texture2D {
        self.stand_ins.entry((key.0, key.1, big)).or_insert_with(|| {
            let (w, h) = if big { museum_wing::covers::BIG } else { museum_wing::covers::SMALL };
            tex(&art::stand_in(title, if big { None } else { short }, w, h, wall, kind))
        })
    }
}
