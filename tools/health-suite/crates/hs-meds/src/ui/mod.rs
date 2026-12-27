//! The window. Four screens (Today, Add/Edit, History, Settings) plus the two one-time screens (recovery code, locked data).
//! Every screen leaves with Esc or a visible button. The window never drives reminders: closing it hides it, and the scheduler keeps going.
pub mod form;
pub mod theme;

use crate::domain::{self, Kind, Status, fmt, timeparse};
use crate::engine::{Core, Notifier, Row};
use crate::store::copies::{self, DayCopy};
use crate::store::{Locked, Opened, Settings, Store, StoreError};
use eframe::egui::{self, Align, Color32, Key, Layout, RichText};
use form::Form;
use jiff::Timestamp;
use std::sync::{Arc, Mutex};

/// The app's live state: the core and the notifier, behind one lock (always taken together).
pub struct Live {
    pub core: Core,
    pub notifier: Box<dyn Notifier>,
}

pub type Shared = Arc<Mutex<Live>>;

/// What the window needs from Windows, so tests can stand in for it.
pub trait Platform {
    fn autostart(&self) -> bool;
    fn set_autostart(&self, on: bool) -> Result<(), String>;
    /// Opens Settings > System > Notifications.
    fn open_notification_settings(&self);
    /// Where a backup goes by default.
    fn backup_dir(&self) -> std::path::PathBuf;
    /// Close the window; reminders keep running in the tray.
    fn hide(&self);
    fn quit(&self);
    /// The window wrote to the data (a dose, an edit, a snooze, a setting): tell the reminder process.
    fn changed(&self) {}
}

pub enum Phase {
    /// The data's key belongs to another Windows account or install: it needs the recovery code.
    Locked {
        locked: Option<Locked>,
        code: String,
        error: Option<String>,
    },
    /// The data file does not open. When it is damaged, an earlier copy can take its place.
    Damaged {
        data: std::path::PathBuf,
        why: String,
        copies: Vec<DayCopy>,
    },
    Ready(Shared),
}

impl Phase {
    pub fn damaged(data: &std::path::Path, e: &StoreError) -> Phase {
        let copies = if e.damaged() { copies::list(data) } else { Vec::new() };
        Phase::Damaged { data: data.to_path_buf(), why: e.to_string(), copies }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Screen {
    Today,
    Edit(Box<Form>),
    History,
    Settings,
    /// The recovery code, shown once when the data is created (and on request from Settings).
    Code {
        code: String,
        first: bool,
    },
}

struct LogAt {
    med: i64,
    text: String,
    error: Option<String>,
}

struct Banner {
    text: String,
    undo: Option<i64>,
}

pub struct App {
    pub phase: Phase,
    pub screen: Screen,
    log_at: Option<LogAt>,
    banner: Option<Banner>,
    settings_draft: Option<Settings>,
    /// Settings > ingredient limits as typed: (ingredient, unit, text).
    limits_draft: Option<Vec<(String, String, String)>>,
    backup_note: Option<String>,
    platform: Box<dyn Platform>,
    clock: Box<dyn Fn() -> Timestamp>,
    /// Called once when the data opens (starts the scheduler).
    on_ready: Option<Box<dyn FnOnce(Shared)>>,
    fonts_done: bool,
    /// --screenshot: save the window to this PNG after a few frames, then close.
    pub screenshot: Option<std::path::PathBuf>,
    frames: u32,
}

fn button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(text))
}

fn primary(ui: &mut egui::Ui, text: &str, p: &theme::Palette) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(p.accent_ink).strong()).fill(p.accent))
}

impl App {
    pub fn new(
        phase: Phase,
        first_code: Option<String>,
        platform: Box<dyn Platform>,
        clock: Box<dyn Fn() -> Timestamp>,
        on_ready: Option<Box<dyn FnOnce(Shared)>>,
    ) -> App {
        let mut app = App {
            phase,
            screen: Screen::Today,
            log_at: None,
            banner: None,
            settings_draft: None,
            limits_draft: None,
            backup_note: None,
            platform,
            clock,
            on_ready,
            fonts_done: false,
            screenshot: None,
            frames: 0,
        };
        if let Some(code) = first_code {
            app.screen = Screen::Code { code, first: true };
        } else if let Phase::Ready(s) = &app.phase {
            let unsaved = !s.lock().expect("state lock").core.settings.recovery_saved;
            if unsaved {
                let code = s.lock().expect("state lock").core.store().recovery_code();
                app.screen = Screen::Code { code, first: true };
            }
        }
        if let (Phase::Ready(s), Some(f)) = (&app.phase, app.on_ready.take()) {
            f(s.clone());
        }
        app
    }

    pub fn now(&self) -> Timestamp {
        (self.clock)()
    }

    /// Seconds until the window next needs to redraw on its own (a countdown changes).
    pub fn next_redraw(&self) -> f32 {
        let Phase::Ready(s) = &self.phase else { return 60.0 };
        let now = self.now();
        let live = s.lock().expect("state lock");
        let near = live.core.rows(now).iter().any(|r| match r.status {
            Status::Upcoming { due } | Status::Due { due } => (due.as_second() - now.as_second()).abs() < 120,
            Status::AsNeeded { from: Some(f), .. } => (f.as_second() - now.as_second()).abs() < 120,
            _ => false,
        });
        if near { 1.0 } else { (60 - now.as_second().rem_euclid(60)) as f32 + 0.05 }
    }

    /// One frame of the window: read what the reminder process wrote, draw, and tell it when this frame wrote something.
    pub fn frame(&mut self, ctx: &egui::Context) {
        let version = |p: &Phase| if let Phase::Ready(s) = p { Some(s.lock().expect("state lock").core.version) } else { None };
        if let Phase::Ready(s) = &self.phase {
            let mut live = s.lock().expect("state lock");
            let Live { core, notifier } = &mut *live;
            let (settings, limits) = (core.settings.clone(), core.limits.clone());
            // a failed read shows the data as it was; the next frame tries again
            let _ = core.sync(notifier.as_mut());
            // changed from the command line while Settings is open: show that, instead of writing the page's older values back
            if core.settings != settings {
                self.settings_draft = None;
            }
            if core.limits != limits {
                self.limits_draft = None;
            }
        }
        let before = version(&self.phase);
        self.ui(ctx);
        let after = version(&self.phase);
        if after.is_some() && after != before {
            self.platform.changed();
        }
    }

    pub fn ui(&mut self, ctx: &egui::Context) {
        if !self.fonts_done {
            theme::install_fonts(ctx);
            theme::style(ctx);
            self.fonts_done = true;
            // fonts take effect on the next frame; the bold face does not exist before then
            ctx.request_repaint();
            return;
        }
        let p = theme::palette(ctx.style().visuals.dark_mode);
        egui::CentralPanel::default().show(ctx, |ui| {
            if matches!(self.phase, Phase::Locked { .. }) {
                self.locked(ui, &p);
                return;
            }
            if matches!(self.phase, Phase::Damaged { .. }) {
                self.damaged(ui, &p);
                return;
            }
            let screen = self.screen.clone();
            match screen {
                Screen::Today => self.today(ui, &p),
                Screen::Edit(f) => self.edit(ui, *f, &p),
                Screen::History => self.history(ui, &p),
                Screen::Settings => self.settings(ui, &p),
                Screen::Code { code, first } => self.code(ui, &code, first, &p),
            }
        });
    }

    fn shared(&self) -> Shared {
        match &self.phase {
            Phase::Ready(s) => s.clone(),
            Phase::Locked { .. } | Phase::Damaged { .. } => unreachable!("the other screens run only when the data is open"),
        }
    }

    fn header(&mut self, ui: &mut egui::Ui, title: &str, back: bool) {
        ui.horizontal(|ui| {
            if back && (button(ui, "‹ Back").clicked() || ui.input(|i| i.key_pressed(Key::Escape))) {
                self.screen = Screen::Today;
                self.settings_draft = None;
                self.limits_draft = None;
                self.backup_note = None;
            }
            ui.label(RichText::new(title).font(theme::bold(20.0)).color(ui.visuals().strong_text_color()));
        });
        ui.add_space(6.0);
    }

    // ---------- Today ----------

    fn today(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        let now = self.now();
        let shared = self.shared();
        if self.log_at.is_some() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.log_at = None;
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Medication Reminders").font(theme::bold(20.0)).color(ui.visuals().strong_text_color()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Settings").clicked() {
                    self.screen = Screen::Settings;
                }
                if button(ui, "History").clicked() {
                    self.screen = Screen::History;
                }
            });
        });
        let (rows, blocked, tz) = {
            let live = shared.lock().expect("state lock");
            (live.core.rows(now), live.notifier.blocked(), live.core.tz.clone())
        };
        if let Some(b) = blocked {
            egui::Frame::new().fill(p.warn_bg).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
                ui.label(RichText::new(b).color(p.warn));
                if button(ui, "Open Windows notification settings").clicked() {
                    self.platform.open_notification_settings();
                }
            });
        }
        ui.add_space(4.0);
        if primary(ui, "+ Add medication", p).clicked() {
            self.screen = Screen::Edit(Box::default());
        }
        ui.add_space(6.0);
        if rows.is_empty() {
            ui.label(RichText::new("No medications yet. Add one to see when each dose is due.").color(p.muted));
        }
        egui::ScrollArea::vertical().auto_shrink([false, true]).max_height(ui.available_height() - if self.banner.is_some() { 56.0 } else { 0.0 }).show(
            ui,
            |ui| {
                for row in &rows {
                    self.card(ui, row, now, &tz, &shared, p);
                    ui.add_space(8.0);
                }
            },
        );
        let mut undo: Option<i64> = None;
        let mut close = false;
        if let Some(b) = &self.banner {
            egui::Frame::new().fill(p.surface).stroke((1.0, p.line)).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(&b.text);
                    if let Some(seq) = b.undo
                        && button(ui, "Undo").clicked()
                    {
                        undo = Some(seq);
                    }
                    if button(ui, "✕").on_hover_text("Close").clicked() {
                        close = true;
                    }
                });
            });
        }
        if let Some(seq) = undo {
            let mut live = shared.lock().expect("state lock");
            let done = live.core.undo(seq, now).unwrap_or(false);
            self.banner = Some(Banner { text: if done { "Undone.".into() } else { "That entry was already undone.".into() }, undo: None });
        } else if close {
            self.banner = None;
        }
    }

    fn status_line(row: &Row, now: Timestamp, tz: &jiff::tz::TimeZone, snoozed: Option<Timestamp>, p: &theme::Palette) -> (String, Color32) {
        match row.status {
            Status::Due { due } => {
                let mut s = format!("Due {} · {}", fmt::when(due, now, tz), fmt::relative(due, now));
                if let Some(u) = snoozed {
                    s.push_str(&format!(" · snoozed until {}", fmt::when(u, now, tz)));
                }
                (s, p.warn)
            }
            Status::Upcoming { due } => (format!("Next {} · {}", fmt::when(due, now, tz), fmt::relative(due, now)), p.accent),
            Status::NotStarted => ("Starts when the first dose is logged".into(), p.muted),
            Status::Paused { .. } => ("Paused · no dose logged for over a day · starts again at the next one".into(), p.muted),
            Status::AsNeeded { from, used, max } => {
                let count = if max > 0 { format!(" · {used} of {max} in 24 h") } else { format!(" · {used} in 24 h") };
                match from {
                    None => (format!("Within your limits now{count}"), p.accent),
                    Some(f) => (format!("Your limits allow {} · {}{count}", fmt::when(f, now, tz), fmt::relative(f, now)), p.muted),
                }
            }
        }
    }

    fn card(&mut self, ui: &mut egui::Ui, row: &Row, now: Timestamp, tz: &jiff::tz::TimeZone, shared: &Shared, p: &theme::Palette) {
        let id = row.med.id;
        let snoozed = shared.lock().expect("state lock").core.snoozed_until(id, now);
        let is_due = matches!(row.status, Status::Due { .. });
        let stroke = if is_due { p.warn } else { p.line };
        egui::Frame::new().fill(p.surface).stroke((1.0, stroke)).corner_radius(10.0).inner_margin(12.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(&row.med.info.name).font(theme::bold(16.0)).color(ui.visuals().strong_text_color()));
                if !row.med.info.dose.trim().is_empty() {
                    ui.label(RichText::new(row.med.info.dose.trim()).color(p.muted));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Edit").on_hover_text(format!("Edit {}", row.med.info.name)).clicked() {
                        self.screen = Screen::Edit(Box::new(
                            Form::from_med(&row.med).with_left(shared.lock().expect("state lock").core.supply_left(id, now).map(|l| l.left)),
                        ));
                    }
                });
            });
            let (line, color) = Self::status_line(row, now, tz, snoozed, p);
            ui.label(RichText::new(line).color(color));
            let mut sub = fmt::schedule(&row.med.info.schedule);
            if let Some(e) = &row.last {
                let verb = if e.kind == Kind::Taken { "taken" } else { "skipped" };
                sub.push_str(&format!(" · Last {verb} {}", fmt::when(e.at, now, tz)));
            }
            ui.label(RichText::new(sub).color(p.muted).size(13.0));
            if !row.med.info.note.trim().is_empty() {
                ui.label(RichText::new(row.med.info.note.trim()).color(p.muted).size(13.0));
            }
            if let Some(l) = shared.lock().expect("state lock").core.supply_left(id, now) {
                let (line, low) = fmt::supply(&l, now, tz);
                ui.label(RichText::new(line).color(if low { p.warn } else { p.muted }).size(13.0));
            }
            if !row.med.info.ingredients.is_empty() {
                let totals = shared.lock().expect("state lock").core.ingredient_totals(now);
                for i in &row.med.info.ingredients {
                    let key = i.name.to_lowercase();
                    let Some((_, unit, total, limit)) = totals.iter().find(|t| t.0 == key && t.1 == i.unit) else { continue };
                    let (line, color) = ingredient_line(&i.name, unit, *total, *limit, p);
                    ui.label(RichText::new(line).color(color).size(13.0));
                }
            }
            ui.add_space(4.0);
            let editing = self.log_at.as_ref().is_some_and(|l| l.med == id);
            if editing {
                self.log_at_row(ui, row, now, tz, shared, p);
                return;
            }
            let fits = shared.lock().expect("state lock").core.taken_now_fits(id, now);
            ui.horizontal_wrapped(|ui| {
                if fits && primary(ui, "Taken", p).on_hover_text(format!("Log {} as taken now", row.med.info.name)).clicked() {
                    self.log(shared, id, Kind::Taken, None, Some(row.status), now);
                }
                if button(ui, "Taken at…").clicked() {
                    self.log_at = Some(LogAt { med: id, text: String::new(), error: None });
                }
                if is_due {
                    let mins = shared.lock().expect("state lock").core.settings.snooze_minutes.max(1);
                    if button(ui, &format!("Snooze {mins} min")).clicked() {
                        let mut live = shared.lock().expect("state lock");
                        let Live { core, notifier } = &mut *live;
                        core.snooze(id, now, notifier.as_mut());
                    }
                    if button(ui, "Skip").clicked() {
                        self.log(shared, id, Kind::Skipped, None, Some(row.status), now);
                    }
                }
            });
        });
    }

    fn log_at_row(&mut self, ui: &mut egui::Ui, row: &Row, now: Timestamp, tz: &jiff::tz::TimeZone, shared: &Shared, p: &theme::Palette) {
        let Some(la) = &mut self.log_at else { return };
        let mut submit = false;
        let mut cancel = false;
        ui.horizontal(|ui| {
            let l = ui.label("Taken at");
            let r = ui.add(egui::TextEdit::singleline(&mut la.text).hint_text("7:45 PM").desired_width(110.0)).labelled_by(l.id);
            r.request_focus();
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                submit = true;
            }
            if primary(ui, "Log", p).clicked() {
                submit = true;
            }
            if button(ui, "Cancel").clicked() {
                cancel = true;
            }
        });
        if let Some(e) = &la.error {
            ui.label(RichText::new(e).color(p.bad));
        }
        if cancel {
            self.log_at = None;
            return;
        }
        if submit {
            match resolve_past(&la.text, now, tz) {
                Ok(at) => {
                    let id = row.med.id;
                    self.log_at = None;
                    self.log(shared, id, Kind::Taken, Some(at), None, now);
                }
                Err(e) => la.error = Some(e),
            }
        }
    }

    fn log(&mut self, shared: &Shared, med: i64, kind: Kind, at: Option<Timestamp>, seen: Option<Status>, now: Timestamp) {
        let mut live = shared.lock().expect("state lock");
        let Live { core, notifier } = &mut *live;
        self.banner = Some(match core.log(med, kind, at, seen, now, notifier.as_mut()) {
            Ok(l) => Banner { text: l.text, undo: Some(l.seq) },
            Err(e) => Banner { text: e.to_string(), undo: None },
        });
    }

    // ---------- Add / Edit ----------

    fn edit(&mut self, ui: &mut egui::Ui, mut f: Form, p: &theme::Palette) {
        let title = if f.id.is_some() { "Edit medication" } else { "Add medication" };
        ui.label(RichText::new(title).font(theme::bold(20.0)).color(ui.visuals().strong_text_color()));
        ui.add_space(6.0);
        let action = egui::ScrollArea::vertical().show(ui, |ui| f.show(ui, p)).inner;
        let now = self.now();
        let shared = self.shared();
        match action {
            form::Action::None => self.screen = Screen::Edit(Box::new(f)),
            form::Action::Cancel => self.screen = Screen::Today,
            form::Action::Save(info) => {
                let mut live = shared.lock().expect("state lock");
                let r = match f.id {
                    Some(id) => live.core.update_med(id, &info, now).map(|_| format!("Saved {}.", info.name)),
                    None => live.core.add_med(&info, now).map(|_| format!("Added {}.", info.name)),
                };
                match r {
                    Ok(text) => {
                        self.banner = Some(Banner { text, undo: None });
                        self.screen = Screen::Today;
                    }
                    Err(e) => {
                        f.error = Some(e.to_string());
                        self.screen = Screen::Edit(Box::new(f));
                    }
                }
            }
            form::Action::Stop(id) => {
                let mut live = shared.lock().expect("state lock");
                let Live { core, notifier } = &mut *live;
                let name = core.med(id).map(|m| m.info.name.clone()).unwrap_or_default();
                match core.archive_med(id, now, notifier.as_mut()) {
                    Ok(()) => {
                        self.banner = Some(Banner { text: format!("Stopped tracking {name}. Its history stays."), undo: None });
                        self.screen = Screen::Today;
                    }
                    Err(e) => {
                        f.error = Some(e.to_string());
                        self.screen = Screen::Edit(Box::new(f));
                    }
                }
            }
        }
    }

    // ---------- History ----------

    fn history(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        self.header(ui, "History", true);
        let now = self.now();
        let shared = self.shared();
        let since = domain::add_secs(now, -14 * domain::DAY);
        let (items, tz) = {
            let live = shared.lock().expect("state lock");
            (live.core.history(since, now), live.core.tz.clone())
        };
        if items.is_empty() {
            ui.label(RichText::new("Nothing logged in the last 14 days.").color(p.muted));
        }
        let mut undo = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            let mut day = None;
            for crate::engine::HistoryItem { at: t, name, what, seq, .. } in &items {
                let d = domain::local_date(&tz, *t);
                if day != Some(d) {
                    day = Some(d);
                    ui.add_space(6.0);
                    ui.label(RichText::new(fmt::day(d, domain::local_date(&tz, now))).font(theme::bold(15.0)).color(ui.visuals().strong_text_color()));
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new(timeparse::fmt_time(tz.to_datetime(*t).time())).monospace());
                    ui.label(RichText::new(name).strong());
                    let c = if what == crate::engine::NOT_LOGGED { p.warn } else { p.muted };
                    ui.label(RichText::new(what).color(c));
                    if let Some(s) = seq {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Undo").on_hover_text(format!("Undo {name} {what}")).clicked() {
                                undo = Some(*s);
                            }
                        });
                    }
                });
            }
        });
        if let Some(seq) = undo {
            let _ = shared.lock().expect("state lock").core.undo(seq, now);
        }
    }

    // ---------- Settings ----------

    fn settings(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        self.header(ui, "Settings", true);
        if self.screen != Screen::Settings {
            return;
        }
        let shared = self.shared();
        let saved = shared.lock().expect("state lock").core.settings.clone();
        let mut s = self.settings_draft.clone().unwrap_or_else(|| saved.clone());
        ui.label(RichText::new("Reminders").font(theme::bold(15.0)).color(ui.visuals().strong_text_color()));
        ui.horizontal(|ui| {
            ui.label("Repeat an unanswered reminder every");
            ui.add(egui::DragValue::new(&mut s.repeat_minutes).range(Settings::REPEAT_MINUTES).suffix(" min"));
        });
        ui.horizontal(|ui| {
            ui.label("Repeat it up to");
            ui.add(egui::DragValue::new(&mut s.max_repeats).range(Settings::MAX_REPEATS).suffix(" times"));
        });
        ui.horizontal(|ui| {
            ui.label("Snooze for");
            ui.add(egui::DragValue::new(&mut s.snooze_minutes).range(Settings::SNOOZE_MINUTES).suffix(" min"));
        });
        if s != saved {
            let _ = shared.lock().expect("state lock").core.save_settings(s.clone());
        }
        self.settings_draft = Some(s);
        self.limits(ui, &shared, p);
        ui.add_space(10.0);
        ui.label(RichText::new("Windows").font(theme::bold(15.0)).color(ui.visuals().strong_text_color()));
        let mut on = self.platform.autostart();
        if ui.checkbox(&mut on, "Start with Windows (in the tray)").changed()
            && let Err(e) = self.platform.set_autostart(on)
        {
            self.backup_note = Some(e);
        }
        if button(ui, "Open Windows notification settings").clicked() {
            self.platform.open_notification_settings();
        }
        ui.add_space(10.0);
        ui.label(RichText::new("Your data").font(theme::bold(15.0)).color(ui.visuals().strong_text_color()));
        ui.label(RichText::new("Stored only on this PC, encrypted. Nothing is sent anywhere.").color(p.muted));
        ui.horizontal(|ui| {
            if button(ui, "Back up a copy").clicked() {
                let now = self.now();
                let tz = shared.lock().expect("state lock").core.tz.clone();
                let r = shared.lock().expect("state lock").core.store().backup_into(&self.platform.backup_dir(), domain::local_date(&tz, now));
                self.backup_note = Some(r.unwrap_or_else(|e| e));
            }
            if button(ui, "Show recovery code").clicked() {
                let code = shared.lock().expect("state lock").core.store().recovery_code();
                self.screen = Screen::Code { code, first: false };
            }
        });
        if let Some(n) = &self.backup_note {
            ui.label(RichText::new(n).color(p.muted));
        }
        ui.add_space(10.0);
        if button(ui, "Quit (reminders stop)").clicked() {
            self.platform.quit();
        }
    }

    /// Settings > your own limit per ingredient, for medications picked from the list. Empty means no limit.
    fn limits(&mut self, ui: &mut egui::Ui, shared: &Shared, p: &theme::Palette) {
        let (names, saved) = {
            let live = shared.lock().expect("state lock");
            (live.core.limit_ingredients(), live.core.limits.clone())
        };
        if names.is_empty() {
            return;
        }
        let mut draft = self.limits_draft.take().unwrap_or_else(|| {
            names
                .iter()
                .map(|(n, u)| {
                    let v = saved.iter().find(|l| &l.ingredient == n && &l.unit == u).map(|l| domain::drugs::amount_text(l.amount)).unwrap_or_default();
                    (n.clone(), u.clone(), v)
                })
                .collect()
        });
        ui.add_space(10.0);
        ui.label(RichText::new("Your ingredient limits").font(theme::bold(15.0)).color(ui.visuals().strong_text_color()));
        ui.label(RichText::new("Optional. Each card shows the 24-hour total, and marks it when it is over the limit you set here.").color(p.muted).size(13.0));
        let mut problem = false;
        for (name, unit, text) in draft.iter_mut() {
            ui.horizontal(|ui| {
                let l = ui.label(format!("{} per 24 h ({})", capitalized(name), domain::drugs::unit_text(unit)));
                ui.add(egui::TextEdit::singleline(text).hint_text("No limit").desired_width(90.0)).labelled_by(l.id);
                if let Err(e) = domain::limit_amount(text) {
                    problem = true;
                    ui.label(RichText::new(e).color(p.bad).size(13.0));
                }
            });
        }
        if !problem {
            let limits: Vec<domain::Limit> = draft
                .iter()
                .filter_map(|(n, u, t)| domain::limit_amount(t).ok().flatten().map(|amount| domain::Limit { ingredient: n.clone(), unit: u.clone(), amount }))
                .collect();
            // keep limits for ingredients not on the list now (a stopped medication may come back)
            let mut all: Vec<domain::Limit> = saved.iter().filter(|l| !names.iter().any(|(n, u)| *n == l.ingredient && *u == l.unit)).cloned().collect();
            all.extend(limits);
            if all != saved {
                let _ = shared.lock().expect("state lock").core.save_limits(all);
            }
        }
        self.limits_draft = Some(draft);
    }

    // ---------- one-time screens ----------

    fn code(&mut self, ui: &mut egui::Ui, code: &str, first: bool, p: &theme::Palette) {
        ui.label(RichText::new("Your recovery code").font(theme::bold(20.0)).color(ui.visuals().strong_text_color()));
        ui.add_space(6.0);
        ui.label(
            "Your data is encrypted and locked to this Windows account. This code opens it on another PC, after Windows is reinstalled, or from a backup copy.",
        );
        ui.label(
            RichText::new("Keep it somewhere safe, such as a password manager. Anyone with the code and a copy of the data file can read it.").color(p.muted),
        );
        ui.add_space(8.0);
        egui::Frame::new().fill(p.surface).stroke((1.0, p.line)).corner_radius(8.0).inner_margin(12.0).show(ui, |ui| {
            // two lines of eight groups, so a group never breaks across lines
            let groups: Vec<&str> = code.split('-').collect();
            for half in groups.chunks(8) {
                ui.label(RichText::new(half.join("-")).monospace().size(15.0));
            }
        });
        ui.add_space(8.0);
        let shared = self.shared();
        let mut done = false;
        ui.horizontal(|ui| {
            if button(ui, "Copy").clicked() {
                ui.ctx().copy_text(code.to_string());
            }
            if primary(ui, if first { "I saved it" } else { "Done" }, p).clicked() {
                if first {
                    let mut live = shared.lock().expect("state lock");
                    let s = Settings { recovery_saved: true, ..live.core.settings.clone() };
                    let _ = live.core.save_settings(s);
                }
                done = true;
            }
            if first && button(ui, "Later").on_hover_text("Shown again next time the app starts").clicked() {
                done = true;
            }
        });
        if done || ui.input(|i| i.key_pressed(Key::Escape)) {
            self.screen = if first { Screen::Today } else { Screen::Settings };
        }
    }

    fn damaged(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        let now = self.now();
        let Phase::Damaged { data, why, copies } = &self.phase else { return };
        ui.label(RichText::new("The data file did not open").font(theme::bold(20.0)).color(ui.visuals().strong_text_color()));
        ui.add_space(6.0);
        ui.label(RichText::new(why).color(p.bad));
        ui.label("Reminders are off until it opens.");
        ui.add_space(10.0);
        let mut chosen = None;
        if !copies.is_empty() {
            ui.label("The app keeps a copy for each weekday. Doses logged after a copy was made are not in it. The file it replaces is kept.");
            ui.add_space(6.0);
            for (i, c) in copies.iter().enumerate() {
                let text = format!("Use the copy from {}", fmt::when(c.made, now, &crate::shell::tz::local()));
                if (if i == 0 { primary(ui, &text, p) } else { button(ui, &text) }).clicked() {
                    chosen = Some(c.path.clone());
                }
            }
            ui.add_space(10.0);
        }
        if button(ui, "Quit").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
            self.platform.quit();
            return;
        }
        let Some(from) = chosen else { return };
        let data = data.clone();
        match copies::restore(&data, &from, now).and_then(|_| Store::open(&data, &crate::store::crypto::Dpapi)) {
            Ok(Opened::Ready { store, .. }) => match crate::engine::Core::new(store, crate::shell::tz::local()) {
                Ok(core) => self.opened(core),
                Err(e) => self.phase = Phase::damaged(&data, &e),
            },
            Ok(Opened::Locked(l)) => self.phase = Phase::Locked { locked: Some(l), code: String::new(), error: None },
            Err(e) => self.phase = Phase::damaged(&data, &e),
        }
    }

    fn opened(&mut self, core: crate::engine::Core) {
        let shared: Shared = Arc::new(Mutex::new(Live { core, notifier: Box::new(crate::engine::FakeNotifier::default()) }));
        self.phase = Phase::Ready(shared.clone());
        self.screen = Screen::Today;
        if let Some(f) = self.on_ready.take() {
            f(shared);
        }
    }

    fn locked(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        ui.label(RichText::new("Enter your recovery code").font(theme::bold(20.0)).color(ui.visuals().strong_text_color()));
        ui.add_space(6.0);
        ui.label("This data was locked by another Windows account or an earlier Windows install. The recovery code opens it here.");
        let Phase::Locked { code, error, .. } = &mut self.phase else { return };
        ui.add_space(6.0);
        let l = ui.label("Recovery code");
        let r =
            ui.add(egui::TextEdit::singleline(code).hint_text("XXXX-XXXX-…").desired_width(f32::INFINITY).font(egui::TextStyle::Monospace)).labelled_by(l.id);
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if let Some(e) = error {
            ui.label(RichText::new(e.as_str()).color(p.bad));
        }
        let mut open = enter;
        let mut quit = ui.input(|i| i.key_pressed(Key::Escape));
        ui.horizontal(|ui| {
            open |= primary(ui, "Open", p).clicked();
            quit |= button(ui, "Quit").clicked();
        });
        if quit {
            self.platform.quit();
            return;
        }
        if open {
            let Phase::Locked { locked, code, error } = &mut self.phase else { return };
            let Some(l) = locked.take() else { return };
            match l.unlock(code, &crate::store::crypto::Dpapi) {
                Ok(store) => match crate::engine::Core::new(store, crate::shell::tz::local()) {
                    Ok(core) => self.opened(core),
                    Err(e) => *error = Some(e.to_string()),
                },
                Err((back, e)) => {
                    *locked = Some(back);
                    *error = Some(e.to_string());
                }
            }
        }
    }
}

/// "Taken at 7:45 PM": the most recent such time that is not in the future (today, or yesterday if today's has not come yet).
/// Without AM/PM, the later of the two that has passed.
pub fn resolve_past(text: &str, now: Timestamp, tz: &jiff::tz::TimeZone) -> Result<Timestamp, String> {
    let candidates = match timeparse::parse(text).map_err(|e| e.to_string())? {
        timeparse::Parsed::Exact(t) => vec![t],
        timeparse::Parsed::Ambiguous { am, pm } => vec![am, pm],
    };
    let today = domain::local_date(tz, now);
    let mut best: Option<Timestamp> = None;
    for d in [Ok(today), today.yesterday()].into_iter().flatten() {
        for t in &candidates {
            let at = domain::local(tz, d, *t);
            if at <= now && best.is_none_or(|b| at > b) {
                best = Some(at);
            }
        }
    }
    best.ok_or_else(|| "That time has not happened yet.".to_string())
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// "Acetaminophen: 1,000 mg in the last 24 h", with your limit when set. Facts only.
pub fn ingredient_line(name: &str, unit: &str, total: f64, limit: Option<f64>, p: &theme::Palette) -> (String, Color32) {
    let u = domain::drugs::unit_text(unit);
    let mut s = format!("{}: {} {u} in the last 24 h", capitalized(name), domain::drugs::amount_text(total));
    match limit {
        Some(l) if total > l => {
            s.push_str(&format!(", over your limit of {} {u}", domain::drugs::amount_text(l)));
            (s, p.bad)
        }
        Some(l) => {
            s.push_str(&format!(" · your limit {} {u}", domain::drugs::amount_text(l)));
            (s, p.muted)
        }
        None => (s, p.muted),
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(path) = self.screenshot.clone() {
            self.ui(ctx);
            self.frames += 1;
            if self.frames == 8 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            }
            let image = ctx.input(|i| i.events.iter().find_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }));
            if let Some(image) = image {
                let [w, h] = image.size;
                let bytes: Vec<u8> = image.pixels.iter().flat_map(|p| [p.r(), p.g(), p.b(), p.a()]).collect();
                if let Err(e) = image::save_buffer(&path, &bytes, w as u32, h as u32, image::ColorType::Rgba8) {
                    eprintln!("could not save the screenshot {}: {e}", path.display());
                }
                std::process::exit(0);
            }
            ctx.request_repaint();
            return;
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.log_at = None;
            self.platform.hide();
            return;
        }
        self.frame(ctx);
        ctx.request_repaint_after(std::time::Duration::from_secs_f32(self.next_redraw().min(2.0)));
    }
}

#[cfg(test)]
mod tests;
