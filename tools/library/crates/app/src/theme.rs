//! Colours and fonts. The colours are the browser page's tokens, so the two windows look like one product; the fonts are the system's own (Segoe UI and the Windows fallbacks for other scripts), loaded
//! at start, so Wikipedia text in Cyrillic, Greek, Chinese, Japanese or Korean is drawn instead of boxes.
use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub struct Palette {
    pub bad: Color32,
    pub bad_bg: Color32,
    pub warn: Color32,
    pub warn_bg: Color32,
    pub accent: Color32,
    pub accent_ink: Color32,
    pub muted: Color32,
    pub surface: Color32,
    pub line: Color32,
}

pub fn palette(dark: bool) -> Palette {
    let c = |hex: u32| Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8);
    if dark {
        Palette {
            bad: c(0xf19a9c),
            bad_bg: c(0x432024),
            warn: c(0xf0c36a),
            warn_bg: c(0x3d3216),
            accent: c(0x8db4ee),
            accent_ink: c(0x0f1620),
            muted: c(0xa5afbd),
            surface: c(0x1b212b),
            line: c(0x2f3947),
        }
    } else {
        Palette {
            bad: c(0xa3262a),
            bad_bg: c(0xf6d9d9),
            warn: c(0x7a4f00),
            warn_bg: c(0xf7e8c2),
            accent: c(0x1f3a5f),
            accent_ink: c(0xffffff),
            muted: c(0x4a5666),
            surface: c(0xfffefb),
            line: c(0xd9d4c7),
        }
    }
}

/// Where the Windows fonts are, in the order they are tried for glyphs the first font lacks.
const FALLBACKS: [&str; 7] = ["seguisym.ttf", "YuGothR.ttc", "msyh.ttc", "malgun.ttf", "simsunb.ttf", "arial.ttf", "seguiemj.ttf"];

fn windows_font(name: &str) -> Option<Vec<u8>> {
    let dir = std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into()).join("Fonts");
    std::fs::read(dir.join(name)).ok()
}

/// Segoe UI first, then the egui defaults, then the system's fallbacks for other scripts. Fonts that are not on this PC are skipped.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let add = |fonts: &mut FontDefinitions, file: &str, first: bool| {
        if let Some(bytes) = windows_font(file) {
            let key = format!("win-{file}");
            fonts.font_data.insert(key.clone(), Arc::new(FontData::from_owned(bytes)));
            let list = fonts.families.entry(FontFamily::Proportional).or_default();
            if first {
                list.insert(0, key.clone());
            } else {
                list.push(key.clone());
            }
        }
    };
    add(&mut fonts, "segoeui.ttf", true);
    for file in FALLBACKS {
        add(&mut fonts, file, false);
    }
    // a real bold face: egui's own "strong" only brightens the colour. Always defined (egui refuses an undefined family), falling back to the regular fonts when Segoe UI Bold is missing.
    let mut bold: Vec<String> = Vec::new();
    if let Some(bytes) = windows_font("segoeuib.ttf") {
        fonts.font_data.insert("win-segoeuib.ttf".to_string(), Arc::new(FontData::from_owned(bytes)));
        bold.push("win-segoeuib.ttf".to_string());
    }
    bold.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(FontFamily::Name("bold".into()), bold);
    ctx.set_fonts(fonts);
}

/// Spacing and shape: a little roomier than egui's default, so rows are easy to hit.
pub fn style(ctx: &egui::Context) {
    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 6.0);
        s.spacing.interact_size.y = 30.0;
        s.visuals.widgets.noninteractive.corner_radius = egui::CornerRadius::same(8);
        s.visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(8);
        s.visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(8);
        s.visuals.widgets.active.corner_radius = egui::CornerRadius::same(8);
        s.visuals.window_corner_radius = egui::CornerRadius::same(10);
    });
}

/// The bold face at `size` points. Only valid after `install_fonts`.
pub fn bold(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name("bold".into()))
}
