//! The Add/Edit form. Fields can be filled in any order; Save checks everything at once and names each problem.
use super::theme::Palette;
use crate::domain::{Ingredient, Med, MedInfo, Schedule, Supply, drugs, timeparse};
use eframe::egui::{self, Key, RichText};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Times,
    Every,
    AsNeeded,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    pub id: Option<i64>,
    pub name: String,
    pub dose: String,
    pub kind: Kind,
    pub times: Vec<String>,
    pub every_hours: String,
    pub gap_hours: String,
    pub max_24: String,
    pub note: String,
    /// Picked from the medication list: its code, ingredients, and how it reads.
    pub picked: Option<Picked>,
    /// Units per dose, for ingredient totals ("2" tablets).
    pub per_dose: String,
    /// Units on hand. Changing it starts a new count when saved.
    pub on_hand: String,
    /// The saved count and how it read when the form opened; kept as is when `on_hand` is not changed.
    pub supply_was: Option<(String, Supply)>,
    pub error: Option<String>,
    pub confirm_stop: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Picked {
    pub rxcui: Option<u32>,
    pub ingredients: Vec<Ingredient>,
    pub label: String,
}

/// Results shown under Name while typing.
const SUGGESTIONS: usize = 6;

pub enum Action {
    None,
    Cancel,
    Save(MedInfo),
    Stop(i64),
}

fn hours_text(minutes: u32) -> String {
    if minutes.is_multiple_of(60) { format!("{}", minutes / 60) } else { format!("{}", minutes as f64 / 60.0) }
}

/// Hours as typed: `8`, `8h`, `4.5`, `4:30`. Returns minutes.
pub fn parse_hours(s: &str) -> Option<u32> {
    let t = s.trim().trim_end_matches(['h', 'H']).trim();
    if let Some((h, m)) = t.split_once(':') {
        let (h, m): (u32, u32) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
        return (m < 60 && h * 60 + m > 0).then_some(h * 60 + m);
    }
    let h: f64 = t.parse().ok()?;
    let m = (h * 60.0).round();
    (h.is_finite() && (1.0..=7.0 * 24.0 * 60.0).contains(&m)).then_some(m as u32)
}

impl Form {
    pub fn new() -> Form {
        Form {
            id: None,
            name: String::new(),
            dose: String::new(),
            kind: Kind::Times,
            times: vec![String::new()],
            every_hours: String::new(),
            gap_hours: String::new(),
            max_24: String::new(),
            note: String::new(),
            picked: None,
            per_dose: String::new(),
            on_hand: String::new(),
            supply_was: None,
            error: None,
            confirm_stop: false,
        }
    }

    /// Fills name, dose and ingredients from the medication list.
    pub fn pick(&mut self, d: &drugs::Drug) {
        self.name = d.name();
        // a dose typed before picking stays
        if self.dose.trim().is_empty() {
            self.dose = d.dose();
        }
        self.picked = Some(Picked { rxcui: Some(d.rxcui), ingredients: d.ingredients.clone(), label: d.label() });
    }

    pub fn from_med(m: &Med) -> Form {
        let mut f = Form { id: Some(m.id), name: m.info.name.clone(), dose: m.info.dose.clone(), note: m.info.note.clone(), ..Form::new() };
        if !m.info.ingredients.is_empty() {
            let label = m.info.rxcui.and_then(drugs::by_rxcui).map(|d| d.label()).unwrap_or_else(|| {
                m.info
                    .ingredients
                    .iter()
                    .map(|i| format!("{} {} {}", i.name, drugs::amount_text(i.amount), drugs::unit_text(&i.unit)))
                    .collect::<Vec<_>>()
                    .join(" / ")
            });
            f.picked = Some(Picked { rxcui: m.info.rxcui, ingredients: m.info.ingredients.clone(), label });
        }
        f.per_dose = m.info.per_dose.map(drugs::amount_text).unwrap_or_default();
        if let Some(s) = &m.info.supply {
            f.on_hand = drugs::amount_text(s.count);
            f.supply_was = Some((f.on_hand.clone(), s.clone()));
        }
        match &m.info.schedule {
            Schedule::Times(ts) => {
                f.kind = Kind::Times;
                f.times = ts.iter().map(|t| timeparse::fmt_time(*t)).collect();
            }
            Schedule::Every { minutes } => {
                f.kind = Kind::Every;
                f.every_hours = hours_text(*minutes);
            }
            Schedule::AsNeeded { min_gap_minutes, max_per_24h } => {
                f.kind = Kind::AsNeeded;
                f.gap_hours = if *min_gap_minutes > 0 { hours_text(*min_gap_minutes) } else { String::new() };
                f.max_24 = if *max_per_24h > 0 { max_per_24h.to_string() } else { String::new() };
            }
        }
        f
    }

    /// Shows what is left now in On hand, instead of the count as it was entered.
    pub fn with_left(mut self, left: Option<f64>) -> Form {
        if let (Some(l), Some((text, _))) = (left, &mut self.supply_was) {
            *text = drugs::amount_text(l.max(0.0));
            self.on_hand = text.clone();
        }
        self
    }

    /// Every problem at once, or the medication to save.
    pub fn check(&self) -> Result<MedInfo, String> {
        let mut problems = Vec::new();
        let name = self.name.trim();
        if name.is_empty() {
            problems.push("Enter a name.".to_string());
        }
        let schedule = match self.kind {
            Kind::Times => {
                let mut ts = Vec::new();
                for (i, raw) in self.times.iter().enumerate() {
                    if raw.trim().is_empty() {
                        continue;
                    }
                    match timeparse::parse_exact(raw) {
                        Ok(t) => ts.push(t),
                        Err(e) => problems.push(format!("Time {}: {e}", i + 1)),
                    }
                }
                ts.sort();
                ts.dedup();
                if ts.is_empty() && problems.iter().all(|p| !p.starts_with("Time")) {
                    problems.push("Enter at least one time, like 8:00 AM.".to_string());
                }
                Schedule::Times(ts)
            }
            Kind::Every => match parse_hours(&self.every_hours) {
                Some(minutes) => Schedule::Every { minutes },
                None => {
                    problems.push("Enter the hours between doses, like 8 or 4.5.".to_string());
                    Schedule::Every { minutes: 0 }
                }
            },
            Kind::AsNeeded => {
                let gap = if self.gap_hours.trim().is_empty() {
                    0
                } else {
                    parse_hours(&self.gap_hours).unwrap_or_else(|| {
                        problems.push("Hours apart: enter a number like 4, or leave it empty.".to_string());
                        0
                    })
                };
                let max = if self.max_24.trim().is_empty() {
                    0
                } else {
                    match self.max_24.trim().parse::<u32>() {
                        Ok(n) if n > 0 => n,
                        _ => {
                            problems.push("Most in 24 hours: enter a whole number, or leave it empty.".to_string());
                            0
                        }
                    }
                };
                Schedule::AsNeeded { min_gap_minutes: gap, max_per_24h: max }
            }
        };
        let per_dose = match self.per_dose.trim() {
            "" => None,
            t => match t.parse::<f64>() {
                Ok(n) if n > 0.0 && n.is_finite() => Some(n),
                _ => {
                    problems.push("How many per dose: enter a number like 1 or 2, or leave it empty.".to_string());
                    None
                }
            },
        };
        let supply = match self.on_hand.trim() {
            "" => None,
            t => match (&self.supply_was, t.replace(',', "").parse::<f64>()) {
                (Some((was, s)), _) if was == t => Some(s.clone()),
                (_, Ok(n)) if n >= 0.0 && n.is_finite() => Some(Supply { count: n, at: None }),
                _ => {
                    problems.push("On hand: enter a count like 30, or leave it empty.".to_string());
                    None
                }
            },
        };
        if problems.is_empty() {
            let (ingredients, rxcui) = match &self.picked {
                Some(p) => (p.ingredients.clone(), p.rxcui),
                None => (Vec::new(), None),
            };
            let per_dose = if ingredients.is_empty() && supply.is_none() { None } else { per_dose.filter(|n| *n != 1.0) };
            Ok(MedInfo {
                name: name.to_string(),
                dose: self.dose.trim().to_string(),
                schedule,
                note: self.note.trim().to_string(),
                ingredients,
                per_dose,
                rxcui,
                supply,
            })
        } else {
            Err(problems.join("\n"))
        }
    }

    fn field(ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str) -> egui::Response {
        let l = ui.label(label);
        ui.add(egui::TextEdit::singleline(value).hint_text(hint).desired_width(f32::INFINITY)).labelled_by(l.id)
    }

    pub fn show(&mut self, ui: &mut egui::Ui, p: &Palette) -> Action {
        let mut enter = false;
        enter |= Self::field(ui, "Name", &mut self.name, "Type to search the medication list").lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        match &self.picked {
            None => {
                let hits = drugs::search(&self.name, SUGGESTIONS);
                let mut chosen = None;
                for d in &hits {
                    if ui.add(egui::Button::new(d.label()).frame(false)).clicked() {
                        chosen = Some(*d);
                    }
                }
                if let Some(d) = chosen {
                    self.pick(d);
                }
            }
            Some(pk) => {
                let label = pk.label.clone();
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("From the medication list: {label}")).color(p.muted).size(13.0));
                    if ui.small_button("Not this one").clicked() {
                        self.picked = None;
                        if self.on_hand.trim().is_empty() {
                            self.per_dose.clear();
                        }
                    }
                });
            }
        }
        enter |= Self::field(ui, "Dose (optional)", &mut self.dose, "1 tablet").lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        enter |= Self::field(ui, "On hand (optional)", &mut self.on_hand, "How many you have, like 30").lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if self.picked.is_some() || !self.on_hand.trim().is_empty() {
            enter |= Self::field(ui, "How many per dose", &mut self.per_dose, "1").lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        }
        ui.add_space(6.0);
        ui.label("When");
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut self.kind, Kind::Times, "At set times");
            ui.radio_value(&mut self.kind, Kind::Every, "Every few hours");
            ui.radio_value(&mut self.kind, Kind::AsNeeded, "As needed");
        });
        match self.kind {
            Kind::Times => {
                let mut remove = None;
                let n = self.times.len();
                for (i, t) in self.times.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        let l = ui.label(format!("Time {}", i + 1));
                        let r = ui.add(egui::TextEdit::singleline(t).hint_text("8:00 AM").desired_width(100.0)).labelled_by(l.id);
                        enter |= r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        match timeparse::parse_exact(t) {
                            Ok(v) if !t.trim().is_empty() => {
                                ui.label(RichText::new(timeparse::fmt_time(v)).color(p.muted));
                            }
                            Err(e) if !t.trim().is_empty() => {
                                ui.label(RichText::new(e.to_string()).color(p.bad).small());
                            }
                            _ => {}
                        }
                        if n > 1 && ui.small_button("✕").on_hover_text(format!("Remove time {}", i + 1)).clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    self.times.remove(i);
                }
                if ui.button("+ Add a time").clicked() {
                    self.times.push(String::new());
                }
            }
            Kind::Every => {
                enter |= Self::field(ui, "Hours between doses", &mut self.every_hours, "8").lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.label(RichText::new("Counted from the last logged dose. Reminders start after the first one is logged.").color(p.muted).size(13.0));
            }
            Kind::AsNeeded => {
                enter |= Self::field(ui, "Hours apart (optional)", &mut self.gap_hours, "4").lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                enter |= Self::field(ui, "Most in 24 hours (optional)", &mut self.max_24, "4").lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.label(RichText::new("No reminders. The list shows when your own limits allow the next one.").color(p.muted).size(13.0));
            }
        }
        ui.add_space(6.0);
        let l = ui.label("Note (optional)");
        ui.add(egui::TextEdit::multiline(&mut self.note).hint_text("With food").desired_rows(2).desired_width(f32::INFINITY)).labelled_by(l.id);
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(p.bad));
        }
        ui.add_space(8.0);
        let mut action = Action::None;
        ui.horizontal(|ui| {
            let save = ui.add(egui::Button::new(RichText::new("Save").color(p.accent_ink).strong()).fill(p.accent)).clicked();
            if save || enter || ui.input(|i| i.modifiers.ctrl && i.key_pressed(Key::Enter)) {
                match self.check() {
                    Ok(info) => action = Action::Save(info),
                    Err(e) => self.error = Some(e),
                }
            }
            if ui.button("Cancel").clicked() {
                action = Action::Cancel;
            }
        });
        if let Some(id) = self.id {
            ui.add_space(12.0);
            if self.confirm_stop {
                ui.label(format!("Stop tracking {}? It leaves the list and its reminders stop. Its history stays.", self.name.trim()));
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(RichText::new("Stop tracking").color(p.bad))).clicked() {
                        action = Action::Stop(id);
                    }
                    if ui.button("Keep").clicked() {
                        self.confirm_stop = false;
                    }
                });
            } else if ui.button("Stop tracking…").clicked() {
                self.confirm_stop = true;
            }
        }
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            if self.confirm_stop {
                self.confirm_stop = false;
            } else {
                action = Action::Cancel;
            }
        }
        action
    }
}

impl Default for Form {
    fn default() -> Self {
        Form::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::time;

    #[test]
    fn hours_read_the_ways_people_write_them() {
        assert_eq!(parse_hours("8"), Some(480));
        assert_eq!(parse_hours("8h"), Some(480));
        assert_eq!(parse_hours(" 4.5 "), Some(270));
        assert_eq!(parse_hours("4:30"), Some(270));
        for bad in ["", "0", "-2", "abc", "4:75", "9999"] {
            assert_eq!(parse_hours(bad), None, "{bad}");
        }
    }

    #[test]
    fn check_names_every_problem_at_once() {
        let f = Form { times: vec!["8:30".into(), "25pm".into()], ..Form::new() };
        assert_eq!(
            f.check().unwrap_err(),
            "Enter a name.\nTime 1: \"8:30\" has no AM or PM. Add AM or PM.\nTime 2: \"25pm\" is not a time. Enter a time like 8:30 PM."
        );
        assert_eq!(Form { name: "Med A".into(), ..Form::new() }.check().unwrap_err(), "Enter at least one time, like 8:00 AM.");
    }

    #[test]
    fn times_are_sorted_and_repeats_dropped_and_the_form_round_trips() {
        let f = Form { name: " Med A ".into(), times: vec!["8 pm".into(), "".into(), "8a".into(), "20:00".into()], ..Form::new() };
        let info = f.check().unwrap();
        assert_eq!(info.name, "Med A");
        assert_eq!(info.schedule, Schedule::Times(vec![time(8, 0, 0, 0), time(20, 0, 0, 0)]));
        let back = Form::from_med(&Med { id: 4, created: jiff::Timestamp::UNIX_EPOCH, info: info.clone() });
        assert_eq!(back.times, ["8:00 AM", "8:00 PM"]);
        assert_eq!(back.check().unwrap(), info);
    }

    /// On hand opens at what is left; left alone it keeps the saved count and its time, changed it starts a new count.
    #[test]
    fn on_hand_keeps_the_count_unless_changed() {
        let counted = jiff::Timestamp::from_second(1_000).unwrap();
        let info = MedInfo {
            name: "Med A".into(),
            schedule: Schedule::Times(vec![time(8, 0, 0, 0)]),
            per_dose: Some(2.0),
            supply: Some(Supply { count: 30.0, at: Some(counted) }),
            ..Default::default()
        };
        let med = Med { id: 1, created: jiff::Timestamp::UNIX_EPOCH, info: info.clone() };
        let f = Form::from_med(&med).with_left(Some(24.0));
        assert_eq!((f.on_hand.as_str(), f.per_dose.as_str()), ("24", "2"));
        assert_eq!(f.check().unwrap(), info, "nothing changed, nothing new saved");
        let mut g = f.clone();
        g.on_hand = "60".into();
        assert_eq!(g.check().unwrap().supply, Some(Supply { count: 60.0, at: None }));
        g.on_hand = "lots".into();
        assert_eq!(g.check().unwrap_err(), "On hand: enter a count like 30, or leave it empty.");
        g.on_hand.clear();
        let none = g.check().unwrap();
        assert_eq!((none.supply, none.per_dose), (None, None), "no count and no list entry: per dose has nothing to count");
    }
}
