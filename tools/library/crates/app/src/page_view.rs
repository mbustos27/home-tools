//! Draws a parsed page (`html::Page`) with egui. Returns the link the person clicked, as written in the page. Nothing here fetches, runs or opens anything.
use crate::html::{Block, Page, Run};
use crate::theme::{Palette, bold};
use eframe::egui::{self, RichText};

fn runs_ui(ui: &mut egui::Ui, runs: &[Run], size: f32, bold_all: bool, pal: &Palette) -> Option<String> {
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        // runs carry their own spaces, so no extra gap between them
        ui.spacing_mut().item_spacing.x = 0.0;
        for run in runs {
            match run {
                Run::Break => ui.end_row(),
                Run::Text(text, style) => {
                    let sz = if style.small { size * 0.8 } else { size };
                    let mut rt = RichText::new(text.as_str()).size(sz);
                    if style.bold || bold_all {
                        rt = rt.font(bold(sz)).color(ui.visuals().strong_text_color());
                    }
                    if style.italic {
                        rt = rt.italics();
                    }
                    if style.code {
                        rt = rt.monospace().background_color(pal.surface);
                    }
                    match &style.link {
                        Some(href) => {
                            let response = ui.add(egui::Link::new(rt.color(pal.accent)));
                            if response.clicked() {
                                clicked = Some(href.clone());
                            }
                            response.on_hover_text(href.as_str());
                        }
                        None => {
                            ui.label(rt);
                        }
                    }
                }
            }
        }
    });
    clicked
}

fn heading_size(level: u8) -> f32 {
    match level {
        1 => 28.0,
        2 => 23.0,
        3 => 19.0,
        4 => 17.0,
        _ => 15.5,
    }
}

/// Draws the whole page and returns the clicked link, if any.
pub fn show(ui: &mut egui::Ui, page: &Page, pal: &Palette, base: f32) -> Option<String> {
    let mut clicked = None;
    if page.needs_script {
        egui::Frame::new().fill(pal.warn_bg).stroke(egui::Stroke::new(1.0_f32, pal.warn)).corner_radius(8).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
            ui.label(RichText::new("This page is a small web app that needs JavaScript. The reader runs no scripts, so it shows only the text that is in the page. To use the page as intended, start the library's web reader with `library serve` and open it in a browser.").color(pal.warn));
        });
        ui.add_space(6.0);
    }
    for (i, block) in page.blocks.iter().enumerate() {
        match block {
            Block::Heading(level, runs) => {
                ui.add_space(if *level <= 2 { 14.0 } else { 8.0 });
                if let Some(h) = runs_ui(ui, runs, heading_size(*level), true, pal) {
                    clicked = Some(h);
                }
                if *level <= 2 {
                    ui.separator();
                }
            }
            Block::Paragraph(runs) => {
                if let Some(h) = runs_ui(ui, runs, base, false, pal) {
                    clicked = Some(h);
                }
                ui.add_space(4.0);
            }
            Block::Item { depth, marker, runs } => {
                ui.horizontal_top(|ui| {
                    ui.add_space(14.0 + *depth as f32 * 20.0);
                    ui.label(RichText::new(marker.as_str()).size(base).color(pal.muted));
                    ui.vertical(|ui| {
                        if let Some(h) = runs_ui(ui, runs, base, false, pal) {
                            clicked = Some(h);
                        }
                    });
                });
            }
            Block::Quote(runs) => {
                egui::Frame::new().fill(pal.surface).inner_margin(egui::Margin::symmetric(12, 6)).stroke(egui::Stroke::new(1.0_f32, pal.line)).show(ui, |ui| {
                    if let Some(h) = runs_ui(ui, runs, base, false, pal) {
                        clicked = Some(h);
                    }
                });
                ui.add_space(4.0);
            }
            Block::Pre(text) => {
                egui::Frame::new().fill(pal.surface).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(text.as_str()).monospace().size(base - 1.0)).wrap());
                });
                ui.add_space(4.0);
            }
            Block::Table(rows) => {
                let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
                let mut draw = |ui: &mut egui::Ui| {
                    let width = ((ui.available_width() - 8.0 * columns as f32) / columns as f32).max(80.0);
                    egui::Grid::new(("table", i)).striped(true).max_col_width(width).min_col_width(40.0).show(ui, |ui| {
                        for row in rows {
                            for cell in row {
                                if let Some(h) = runs_ui(ui, cell, base - 1.0, false, pal) {
                                    clicked = Some(h);
                                }
                            }
                            ui.end_row();
                        }
                    });
                };
                // a long table (an infobox) starts closed, so the article's own text comes first
                if rows.len() > 10 {
                    egui::CollapsingHeader::new(RichText::new(format!("Table, {} rows", rows.len())).color(pal.muted))
                        .id_salt(("table-head", i))
                        .default_open(false)
                        .show(ui, draw);
                } else {
                    draw(ui);
                }
                ui.add_space(6.0);
            }
            Block::Rule => {
                ui.separator();
            }
        }
    }
    clicked
}
