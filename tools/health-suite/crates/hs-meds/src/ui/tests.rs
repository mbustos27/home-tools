//! Tests through the window itself: they find controls by the text a person sees, click and type, and check what is on screen.
use super::*;
use crate::domain::{MedInfo, Schedule};
use crate::engine::tests::{at, core, times};
use crate::engine::{Action, FakeNotifier};
use crate::store::crypto::Dpapi;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::cell::Cell;
use std::rc::Rc;

#[derive(Default)]
struct Flags {
    hidden: Cell<bool>,
    quit: Cell<bool>,
    autostart: Cell<bool>,
    changed: Cell<u32>,
}

struct FakePlatform(Rc<Flags>);

impl Platform for FakePlatform {
    fn autostart(&self) -> bool {
        self.0.autostart.get()
    }
    fn set_autostart(&self, on: bool) -> Result<(), String> {
        self.0.autostart.set(on);
        Ok(())
    }
    fn open_notification_settings(&self) {}
    fn backup_dir(&self) -> std::path::PathBuf {
        std::env::temp_dir()
    }
    fn hide(&self) {
        self.0.hidden.set(true);
    }
    fn quit(&self) {
        self.0.quit.set(true);
    }
    fn changed(&self) {
        self.0.changed.set(self.0.changed.get() + 1);
    }
}

struct Rig {
    flags: Rc<Flags>,
    shared: Shared,
}

/// A window over fresh data, the clock at `now`, with the recovery code already saved (so it opens on Today).
fn app_at(now: Timestamp, setup: impl FnOnce(&mut Core)) -> (App, Rig) {
    let mut c = core();
    let s = Settings { recovery_saved: true, ..c.settings.clone() };
    c.save_settings(s).unwrap();
    setup(&mut c);
    let shared: Shared = Arc::new(Mutex::new(Live { core: c, notifier: Box::new(FakeNotifier::default()) }));
    let flags = Rc::new(Flags::default());
    let app = App::new(Phase::Ready(shared.clone()), None, Box::new(FakePlatform(flags.clone())), Box::new(move || now), None);
    (app, Rig { flags, shared })
}

fn harness(app: App) -> Harness<'static, App> {
    let mut h = Harness::builder().with_size([460.0, 900.0]).build_state(|ctx, app: &mut App| app.frame(ctx), app);
    h.run_steps(3);
    h
}

fn seen(h: &Harness<'_, App>, text: &str) -> bool {
    h.query_by_label(text).is_some()
}

fn step(h: &mut Harness<'_, App>) {
    h.run_steps(3);
}

fn esc(h: &mut Harness<'_, App>) {
    h.key_press(Key::Escape);
    step(h);
}

fn type_into(h: &mut Harness<'_, App>, label: &str, text: &str) {
    h.get_by_label(label).click();
    step(h);
    h.get_by_label(label).type_text(text);
    step(h);
}

/// Adding a medication gives the same result whichever field is filled first.
#[test]
fn adding_a_med_works_in_either_order() {
    for name_first in [true, false] {
        let (app, rig) = app_at(at(9, 0), |_| {});
        let mut h = harness(app);
        h.get_by_label("+ Add medication").click();
        step(&mut h);
        assert!(seen(&h, "Add medication"));
        if name_first {
            type_into(&mut h, "Name", "Med A");
            h.get_by_label("Every few hours").click();
            step(&mut h);
            type_into(&mut h, "Hours between doses", "8");
        } else {
            h.get_by_label("Every few hours").click();
            step(&mut h);
            type_into(&mut h, "Hours between doses", "8");
            type_into(&mut h, "Name", "Med A");
        }
        h.get_by_label("Save").click();
        step(&mut h);
        assert!(seen(&h, "Added Med A."), "name first: {name_first}");
        assert!(seen(&h, "Starts when the first dose is logged"));
        let live = rig.shared.lock().unwrap();
        assert_eq!(live.core.meds().len(), 1);
        assert_eq!(live.core.meds()[0].info.schedule, Schedule::Every { minutes: 480 });
    }
}

#[test]
fn save_with_problems_names_them_and_stays_on_the_form() {
    let (app, _rig) = app_at(at(9, 0), |_| {});
    let mut h = harness(app);
    h.get_by_label("+ Add medication").click();
    step(&mut h);
    type_into(&mut h, "Time 1", "8:30");
    h.get_by_label("Save").click();
    step(&mut h);
    assert!(seen(&h, "Enter a name.\nTime 1: \"8:30\" has no AM or PM. Add AM or PM."));
    assert!(seen(&h, "Add medication"));
}

#[test]
fn a_due_dose_shows_snooze_and_skip_and_taken_logs_it_with_undo() {
    let (app, rig) = app_at(at(8, 5), |c| {
        c.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
    });
    let mut h = harness(app);
    assert!(seen(&h, "Due 8:00 AM · 5 min ago"));
    assert!(seen(&h, "Snooze 10 min"));
    assert!(seen(&h, "Skip"));
    assert_eq!(rig.flags.changed.get(), 0, "looking writes nothing, so the reminder process is not told");
    h.get_by_label("Taken").click();
    step(&mut h);
    assert!(seen(&h, "Logged Med A, 8:05 AM. Next: Tomorrow 8:00 AM."));
    assert_eq!(rig.flags.changed.get(), 1, "the reminder process is told once, so it takes the notification down");
    assert!(h.query_by_label("Snooze 10 min").is_none());
    h.get_by_label("Undo").click();
    step(&mut h);
    assert!(seen(&h, "Undone."));
    assert!(seen(&h, "Due 8:00 AM · 5 min ago"));
}

/// The toast's Taken and the window's Taken, in both orders: one dose, and the second press says it was already logged.
#[test]
fn window_and_toast_taken_in_either_order_log_once() {
    for toast_first in [true, false] {
        let (app, rig) = app_at(at(8, 5), |c| {
            c.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
        });
        let mut h = harness(app);
        let toast = |rig: &Rig| {
            let mut live = rig.shared.lock().unwrap();
            let Live { core, notifier } = &mut *live;
            core.apply(Action::Taken { med: 1, due: at(8, 0) }, at(8, 5), notifier.as_mut())
        };
        if toast_first {
            assert_eq!(toast(&rig).unwrap(), "Logged Med A, 8:05 AM. Next: Tomorrow 8:00 AM.");
            // the window redraws: the dose shows as logged and there is no Taken button to press twice
            step(&mut h);
            assert!(seen(&h, "Next Tomorrow 8:00 AM · in 23 h 55 min"));
            assert!(h.query_by_label("Taken").is_none());
        } else {
            h.get_by_label("Taken").click();
            step(&mut h);
            assert_eq!(toast(&rig).unwrap(), "Med A was already logged.");
        }
        assert_eq!(rig.shared.lock().unwrap().core.events_since(at(0, 0)).len(), 1, "toast first: {toast_first}");
    }
}

#[test]
fn taken_at_reads_a_typed_time_and_has_two_exits() {
    let (app, rig) = app_at(at(20, 30), |c| {
        c.add_med(&times("Med A", &[(20, 0)]), at(0, 0)).unwrap();
    });
    let mut h = harness(app);
    for exit_by_esc in [false, true] {
        h.get_by_label("Taken at…").click();
        step(&mut h);
        assert!(h.query_by_label("Log").is_some());
        if exit_by_esc {
            esc(&mut h);
        } else {
            h.get_by_label("Cancel").click();
            step(&mut h);
        }
        assert!(h.query_by_label("Log").is_none(), "esc: {exit_by_esc}");
    }
    h.get_by_label("Taken at…").click();
    step(&mut h);
    h.get_by_label("Taken at").type_text("7:45");
    step(&mut h);
    h.get_by_label("Log").click();
    step(&mut h);
    // no AM/PM: the latest 7:45 that has passed is 7:45 PM
    assert!(seen(&h, "Logged Med A, 7:45 PM. Next: Tomorrow 8:00 PM."));
    let tz = rig.shared.lock().unwrap().core.tz.clone();
    // a time that has not come yet today is yesterday's
    assert_eq!(resolve_past("9 pm", at(20, 30), &tz).unwrap(), domain::add_secs(at(21, 0), -domain::DAY));
    assert_eq!(resolve_past("soon", at(20, 30), &tz).unwrap_err(), "\"soon\" is not a time. Enter a time like 8:30 PM.");
}

/// Every screen has a way out: its Back/Cancel button and Esc.
#[test]
fn every_screen_has_an_exit() {
    let (app, rig) = app_at(at(9, 0), |c| {
        c.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
    });
    let mut h = harness(app);
    let on_today = |h: &Harness<'_, App>| h.query_by_label("+ Add medication").is_some();
    for (open, title) in [("History", "History"), ("Settings", "Settings")] {
        for by_esc in [false, true] {
            h.get_by_label(open).click();
            step(&mut h);
            assert!(!on_today(&h) && seen(&h, title));
            if by_esc {
                esc(&mut h);
            } else {
                h.get_by_label("‹ Back").click();
                step(&mut h);
            }
            assert!(on_today(&h), "{open}, esc: {by_esc}");
        }
    }
    for by_esc in [false, true] {
        h.get_by_label("+ Add medication").click();
        step(&mut h);
        if by_esc {
            esc(&mut h);
        } else {
            h.get_by_label("Cancel").click();
            step(&mut h);
        }
        assert!(on_today(&h), "add form, esc: {by_esc}");
    }
    // edit, then the stop-tracking question: Keep and Esc both go back to the form, not off it
    h.get_by_label("Edit").click();
    step(&mut h);
    assert!(seen(&h, "Edit medication"));
    for by_esc in [false, true] {
        h.get_by_label("Stop tracking…").click();
        step(&mut h);
        assert!(seen(&h, "Keep"));
        if by_esc {
            esc(&mut h);
        } else {
            h.get_by_label("Keep").click();
            step(&mut h);
        }
        assert!(seen(&h, "Edit medication") && h.query_by_label("Keep").is_none(), "keep, esc: {by_esc}");
    }
    esc(&mut h);
    assert!(on_today(&h));
    assert_eq!(rig.shared.lock().unwrap().core.meds().len(), 1, "nothing was stopped");
    // settings > recovery code > Done comes back to Settings
    h.get_by_label("Settings").click();
    step(&mut h);
    h.get_by_label("Show recovery code").click();
    step(&mut h);
    assert!(seen(&h, "Your recovery code"));
    h.get_by_label("Done").click();
    step(&mut h);
    assert!(seen(&h, "Show recovery code"));
    h.get_by_label("Quit (reminders stop)").click();
    step(&mut h);
    assert!(rig.flags.quit.get());
}

#[test]
fn the_first_run_code_screen_leaves_by_saved_later_or_esc_and_saved_is_remembered() {
    for how in ["I saved it", "Later", "esc"] {
        let mut c = core();
        let code = c.store().recovery_code();
        c.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
        let shared: Shared = Arc::new(Mutex::new(Live { core: c, notifier: Box::new(FakeNotifier::default()) }));
        let app = App::new(Phase::Ready(shared.clone()), Some(code.clone()), Box::new(FakePlatform(Rc::default())), Box::new(|| at(9, 0)), None);
        let mut h = harness(app);
        assert!(seen(&h, "Your recovery code"));
        assert!(seen(&h, &code.split('-').take(8).collect::<Vec<_>>().join("-")));
        if how == "esc" {
            esc(&mut h);
        } else {
            h.get_by_label(how).click();
            step(&mut h);
        }
        assert!(seen(&h, "+ Add medication"), "{how}");
        assert_eq!(shared.lock().unwrap().core.settings.recovery_saved, how == "I saved it");
    }
}

#[test]
fn locked_data_opens_with_the_code_and_quit_or_esc_leaves() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("meds.db");
    let code = {
        let crate::store::Opened::Ready { store, new_code } = crate::store::Store::open(&path, &Dpapi).unwrap() else { panic!() };
        store.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
        new_code.unwrap()
    };
    let locked_app = |flags: Rc<Flags>| {
        let crate::store::Opened::Locked(l) = crate::store::Store::open(&path, &crate::store::tests::OtherAccount).unwrap() else { panic!() };
        App::new(Phase::Locked { locked: Some(l), code: String::new(), error: None }, None, Box::new(FakePlatform(flags)), Box::new(|| at(9, 0)), None)
    };
    for by_esc in [false, true] {
        let flags = Rc::new(Flags::default());
        let mut h = harness(locked_app(flags.clone()));
        if by_esc {
            esc(&mut h);
        } else {
            h.get_by_label("Quit").click();
            step(&mut h);
        }
        assert!(flags.quit.get(), "esc: {by_esc}");
    }
    let mut h = harness(locked_app(Rc::default()));
    type_into(&mut h, "Recovery code", "1234");
    h.get_by_label("Open").click();
    step(&mut h);
    assert!(seen(&h, "The recovery code does not open this data."));
    // a fresh window for the right code (the field keeps what was typed)
    let mut h = harness(locked_app(Rc::default()));
    type_into(&mut h, "Recovery code", &code);
    h.get_by_label("Open").click();
    step(&mut h);
    assert!(seen(&h, "Med A"));
}

#[test]
fn a_damaged_file_says_so_and_a_copy_brings_the_list_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("meds.db");
    {
        let crate::store::Opened::Ready { store, .. } = crate::store::Store::open(&path, &Dpapi).unwrap() else { panic!() };
        store.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
        store.keep_day_copy(&path, &crate::engine::tests::pacific(), at(9, 0)).unwrap();
    }
    std::fs::write(&path, b"damaged").unwrap();
    let damaged_app = |flags: Rc<Flags>| {
        let Err(e) = crate::store::Store::open(&path, &Dpapi) else { panic!("opened") };
        App::new(Phase::damaged(&path, &e), None, Box::new(FakePlatform(flags)), Box::new(|| at(9, 0)), None)
    };
    for by_esc in [false, true] {
        let flags = Rc::new(Flags::default());
        let mut h = harness(damaged_app(flags.clone()));
        assert!(seen(&h, "The data file did not open") && seen(&h, "Reminders are off until it opens."));
        if by_esc {
            esc(&mut h);
        } else {
            h.get_by_label("Quit").click();
            step(&mut h);
        }
        assert!(flags.quit.get(), "esc: {by_esc}");
    }
    let mut h = harness(damaged_app(Rc::default()));
    h.get_by_label_contains("Use the copy from").click();
    step(&mut h);
    assert!(seen(&h, "Med A"));
}

#[test]
fn settings_change_the_snooze_button_and_start_with_windows() {
    let (app, rig) = app_at(at(8, 5), |c| {
        c.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
    });
    let mut h = harness(app);
    h.get_by_label("Settings").click();
    step(&mut h);
    h.get_by_label("Start with Windows (in the tray)").click();
    step(&mut h);
    assert!(rig.flags.autostart.get());
    let s = Settings { snooze_minutes: 15, ..rig.shared.lock().unwrap().core.settings.clone() };
    rig.shared.lock().unwrap().core.save_settings(s).unwrap();
    // the open Settings page holds a draft; leaving and coming back reads the saved value
    esc(&mut h);
    assert!(seen(&h, "Snooze 15 min"));
}

/// The command line changes a setting and a limit while the Settings page is open: the page shows them and does not write its older values back.
#[test]
fn a_change_from_the_command_line_survives_an_open_settings_page() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("meds.db");
    let open = || {
        let crate::store::Opened::Ready { store, .. } = crate::store::Store::open(&path, &Dpapi).unwrap() else { panic!() };
        Core::new(store, crate::engine::tests::pacific()).unwrap()
    };
    let mut window = open();
    window.save_settings(Settings { recovery_saved: true, ..Settings::default() }).unwrap();
    let d = crate::domain::drugs::by_rxcui(209459).unwrap();
    let info = MedInfo { name: d.name(), schedule: Schedule::Every { minutes: 360 }, ingredients: d.ingredients.clone(), ..Default::default() };
    window.add_med(&info, at(0, 0)).unwrap();
    let shared: Shared = Arc::new(Mutex::new(Live { core: window, notifier: Box::new(FakeNotifier::default()) }));
    let app = App::new(Phase::Ready(shared), None, Box::new(FakePlatform(Rc::new(Flags::default()))), Box::new(|| at(9, 0)), None);
    let mut h = harness(app);
    h.get_by_label("Settings").click();
    step(&mut h);
    let mut other = open();
    other.save_settings(Settings { snooze_minutes: 25, ..other.settings.clone() }).unwrap();
    other.save_limits(vec![crate::domain::Limit { ingredient: "acetaminophen".into(), unit: "MG".into(), amount: 3000.0 }]).unwrap();
    step(&mut h);
    step(&mut h);
    let after = open();
    assert_eq!(after.settings.snooze_minutes, 25);
    assert_eq!(after.limits.len(), 1);
    assert_eq!(h.get_by_label("Acetaminophen per 24 h (mg)").value().as_deref(), Some("3,000"));
}

/// Picking from the medication list fills the name, dose and ingredients; a dose typed first stays. "Not this one" is the way back.
#[test]
fn picking_from_the_medication_list_in_either_order() {
    for dose_first in [false, true] {
        let (app, rig) = app_at(at(9, 0), |_| {});
        let mut h = harness(app);
        h.get_by_label("+ Add medication").click();
        step(&mut h);
        if dose_first {
            type_into(&mut h, "Dose (optional)", "2 tablets");
        }
        type_into(&mut h, "Name", "tylenol 500");
        h.get_by_label("Tylenol · acetaminophen 500 mg oral tablet").click();
        step(&mut h);
        assert!(seen(&h, "From the medication list: Tylenol · acetaminophen 500 mg oral tablet"));
        // the way back, then pick again
        h.get_by_label("Not this one").click();
        step(&mut h);
        assert!(h.query_by_label("How many per dose").is_none());
        h.get_by_label("Tylenol · acetaminophen 500 mg oral tablet").click();
        step(&mut h);
        type_into(&mut h, "How many per dose", "2");
        h.get_by_label("Every few hours").click();
        step(&mut h);
        type_into(&mut h, "Hours between doses", "6");
        h.get_by_label("Save").click();
        step(&mut h);
        assert!(seen(&h, "Added Tylenol."), "dose first: {dose_first}");
        let live = rig.shared.lock().unwrap();
        let info = &live.core.meds()[0].info;
        assert_eq!(info.dose, if dose_first { "2 tablets" } else { "500 mg oral tablet" });
        assert_eq!(info.rxcui, Some(209459));
        assert_eq!(info.per_dose, Some(2.0));
        assert_eq!(info.ingredients[0].name, "acetaminophen");
    }
}

/// The card shows the 24-hour ingredient total, and marks it once it is over the limit set in Settings.
#[test]
fn ingredient_total_shows_on_the_card_and_your_limit_marks_it() {
    let (app, rig) = app_at(at(14, 0), |c| {
        let d = crate::domain::drugs::by_rxcui(209459).unwrap();
        let info = MedInfo {
            name: d.name(),
            dose: d.dose(),
            schedule: Schedule::Every { minutes: 360 },
            ingredients: d.ingredients.clone(),
            per_dose: Some(2.0),
            rxcui: Some(d.rxcui),
            ..Default::default()
        };
        let id = c.add_med(&info, at(0, 0)).unwrap();
        c.log(id, Kind::Taken, Some(at(8, 0)), None, at(8, 0), &mut FakeNotifier::default()).unwrap();
    });
    let mut h = harness(app);
    assert!(seen(&h, "Acetaminophen: 1,000 mg in the last 24 h"));
    h.get_by_label("Settings").click();
    step(&mut h);
    type_into(&mut h, "Acetaminophen per 24 h (mg)", "abc");
    assert!(seen(&h, "Enter a number, or leave it empty."));
    assert!(rig.shared.lock().unwrap().core.limits.is_empty(), "nothing saved while the number is wrong");
    for _ in 0..3 {
        h.key_press(egui::Key::Backspace);
    }
    step(&mut h);
    h.get_by_label("Acetaminophen per 24 h (mg)").type_text("800");
    step(&mut h);
    assert_eq!(rig.shared.lock().unwrap().core.limits.len(), 1);
    esc(&mut h);
    assert!(seen(&h, "Acetaminophen: 1,000 mg in the last 24 h, over your limit of 800 mg"));
}

/// The card shows what is on hand, Taken takes one off, and Edit opens with what is left.
#[test]
fn the_supply_line_counts_down_on_taken_and_edit_opens_with_what_is_left() {
    let (app, _rig) = app_at(at(9, 0), |c| {
        let info = MedInfo { supply: Some(crate::domain::Supply { count: 20.0, at: None }), ..times("Med A", &[(8, 0), (20, 0)]) };
        c.add_med(&info, at(0, 0)).unwrap();
    });
    let mut h = harness(app);
    assert!(seen(&h, "20 on hand · about 10 days at this schedule, to Sat Dec 26"));
    h.get_by_label("Taken").click();
    step(&mut h);
    assert!(seen(&h, "19 on hand · about 9 days at this schedule, to Fri Dec 25"));
    h.get_by_label("Edit").click();
    step(&mut h);
    assert_eq!(h.get_by_label("On hand (optional)").value().as_deref(), Some("19"));
    esc(&mut h);
    assert!(seen(&h, "19 on hand · about 9 days at this schedule, to Fri Dec 25"), "leaving the form changes nothing");
}
