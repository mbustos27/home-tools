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
            accent: c(0xf96985),
            accent_ink: c(0x24060f),
            muted: c(0xd3bfc1),
            surface: c(0x2a1217),
            line: c(0x4a2e35),
        }
    } else {
        Palette {
            bad: c(0xa3262a),
            bad_bg: c(0xf6d9d9),
            warn: c(0x7a4f00),
            warn_bg: c(0xf7e8c2),
            accent: c(0xbc1e47),
            accent_ink: c(0xffffff),
            muted: c(0x6b4148),
            surface: c(0xfffafa),
            line: c(0xecd5d5),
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
    // Background, cards, buttons, text, borders, edges, selection, accent: the same set the pages use.
    let sets: [(egui::Theme, [u32; 8]); 2] = [
        (egui::Theme::Light, [0xfbeae8, 0xfffafa, 0xf5dfdf, 0x2d0f16, 0xecd5d5, 0xa8606e, 0xf7cfd4, 0xbc1e47]),
        (egui::Theme::Dark, [0x170508, 0x2a1217, 0x3f2329, 0xf8eff0, 0x4a2e35, 0xb06a7a, 0x54202e, 0xf96985]),
    ];
    for (theme, set) in sets {
        let [bg, surface, button, text, border, edge, soft, accent] = set.map(|h| Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8));
        ctx.style_mut_of(theme, |s| {
            let v = &mut s.visuals;
            v.panel_fill = bg;
            v.window_fill = surface;
            v.extreme_bg_color = surface;
            v.faint_bg_color = surface;
            v.hyperlink_color = accent;
            v.selection.bg_fill = soft;
            v.selection.stroke.color = text;
            v.widgets.noninteractive.bg_stroke.color = border;
            for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
                w.weak_bg_fill = button;
                w.bg_fill = button;
                w.bg_stroke = egui::Stroke::new(1.0_f32, border);
            }
            v.widgets.hovered.bg_stroke.color = edge;
            v.widgets.active.bg_stroke.color = accent;
            for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
                w.fg_stroke.color = text;
            }
        });
    }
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
