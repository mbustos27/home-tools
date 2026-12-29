use super::*;
use crate::domain::local;
use crate::store::crypto::Dpapi;
use crate::store::{Opened, Store};
use jiff::civil::{date, time};

pub fn pacific() -> TimeZone {
    TimeZone::posix("PST8PDT,M3.2.0,M11.1.0").unwrap()
}

pub fn at(h: i8, m: i8) -> Timestamp {
    local(&pacific(), date(2026, 12, 16), time(h, m, 0, 0))
}

pub fn core() -> Core {
    let Opened::Ready { store, .. } = Store::open_in_memory(&Dpapi).unwrap() else { panic!() };
    Core::new(store, pacific()).unwrap()
}

pub fn times(name: &str, ts: &[(i8, i8)]) -> MedInfo {
    MedInfo {
        name: name.into(),
        dose: "1 tablet".into(),
        schedule: Schedule::Times(ts.iter().map(|(h, m)| time(*h, *m, 0, 0)).collect()),
        note: String::new(),
        ..Default::default()
    }
}

fn titles(n: &FakeNotifier) -> Vec<String> {
    n.shown.iter().map(|t| t.title.clone()).collect()
}

#[test]
fn a_due_dose_shows_one_toast_with_three_buttons_then_repeats_and_stops() {
    let mut c = core();
    let mut n = FakeNotifier::default();
    let id = c.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
    c.tick(at(7, 59), &mut n);
    c.tick(at(7, 59), &mut n);
    assert!(n.shown.is_empty());
    for m in 0..80 {
        c.tick(domain::add_secs(at(8, 0), m * 60 + 1), &mut n);
    }
    // default: the first, then 6 repeats 10 minutes apart, then quiet
    assert_eq!(n.shown.len(), 7);
    assert_eq!(n.shown[0].title, "Med A, due 8:00 AM");
    assert_eq!(n.shown[0].lines, ["1 tablet"]);
    let labels: Vec<&str> = n.shown[0].buttons.iter().map(|b| b.0.as_str()).collect();
    assert_eq!(labels, ["Taken", "Snooze 10 min", "Skip"]);
    assert_eq!(n.shown[0].buttons[0].1, format!("taken:{id}:{}", at(8, 0).as_second()));
    assert_eq!(n.shown[1].title, "Med A, still open since 8:00 AM");
    assert!(n.shown.iter().all(|t| t.tag == format!("m{id}")));
}

/// Taken pressed on the toast and in the window, in both orders: exactly one dose logged, and the toast goes away.
#[test]
fn toast_and_window_both_pressed_log_one_dose_in_either_order() {
    for toast_first in [true, false] {
        let mut c = core();
        let mut n = FakeNotifier::default();
        let id = c.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
        c.tick(at(8, 0), &mut n);
        let seen_by_window = c.status_of(id, at(8, 1)).unwrap();
        let toast_arg = n.shown[0].buttons[0].1.clone();
        let from_toast = |c: &mut Core, n: &mut FakeNotifier| c.apply(parse_activation(&toast_arg).unwrap(), at(8, 2), n).unwrap();
        let from_window = |c: &mut Core, n: &mut FakeNotifier| c.log(id, Kind::Taken, None, Some(seen_by_window), at(8, 2), n);
        let (first, second) = if toast_first {
            let a = from_toast(&mut c, &mut n);
            let b = from_window(&mut c, &mut n).unwrap_err().to_string();
            (a, b)
        } else {
            let a = from_window(&mut c, &mut n).unwrap().text;
            let b = from_toast(&mut c, &mut n);
            (a, b)
        };
        assert_eq!(first, "Logged Med A, 8:02 AM. Next: Tomorrow 8:00 AM.", "toast first: {toast_first}");
        assert_eq!(second, "Med A was already logged.", "toast first: {toast_first}");
        assert_eq!(c.events_since(at(0, 0)).len(), 1);
        assert_eq!(n.removed, ["m1"]);
        for m in 0..30 {
            c.tick(domain::add_secs(at(8, 3), m * 60), &mut n);
        }
        assert_eq!(n.shown.len(), 1, "no toast after the dose is logged");
    }
}

#[test]
fn a_dose_logged_the_evening_before_leaves_the_day_after_at_its_own_time() {
    let mut c = core();
    let id = c.add_med(&times("Med A", &[(8, 0)]), at(9, 0)).unwrap();
    let l = c.log(id, Kind::Taken, None, None, at(23, 0), &mut FakeNotifier::default()).unwrap();
    assert!(l.text.starts_with("Logged Med A, 11:00 PM. Next: ") && l.text.ends_with(" 8:00 AM."), "{}", l.text);
}

#[test]
fn snooze_then_taken_and_taken_then_a_late_snooze() {
    // snooze first: the toast leaves, comes back after 10 minutes, then Taken closes it
    let mut c = core();
    let mut n = FakeNotifier::default();
    let id = c.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
    c.tick(at(8, 0), &mut n);
    c.apply(Action::Snooze { med: id }, at(8, 1), &mut n);
    assert_eq!(c.snoozed_until(id, at(8, 2)), Some(at(8, 11)));
    c.tick(at(8, 5), &mut n);
    assert_eq!(n.shown.len(), 1, "snoozed: nothing new before 8:11");
    c.tick(at(8, 11), &mut n);
    assert_eq!(titles(&n)[1], "Med A, still open since 8:00 AM");
    let msg = c.apply(Action::Taken { med: id, due: at(8, 0) }, at(8, 12), &mut n).unwrap();
    assert_eq!(msg, "Logged Med A, 8:12 AM. Next: Tomorrow 8:00 AM.");

    // Taken first, then the old toast's Snooze pressed: nothing comes back
    let mut c = core();
    let mut n = FakeNotifier::default();
    let id = c.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
    c.tick(at(8, 0), &mut n);
    c.apply(Action::Taken { med: id, due: at(8, 0) }, at(8, 1), &mut n);
    c.apply(Action::Snooze { med: id }, at(8, 2), &mut n);
    for m in 0..30 {
        c.tick(domain::add_secs(at(8, 3), m * 60), &mut n);
    }
    assert_eq!(n.shown.len(), 1);
    assert_eq!(c.snoozed_until(id, at(8, 5)), None);
}

#[test]
fn doses_that_came_due_while_asleep_arrive_as_one_toast() {
    let mut c = core();
    let mut n = FakeNotifier::default();
    c.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
    c.add_med(&times("Med C", &[(9, 0)]), at(0, 0)).unwrap();
    c.tick(at(1, 0), &mut n);
    // the PC sleeps from 1:00 AM to 9:30 AM
    c.tick(at(9, 30), &mut n);
    assert_eq!(titles(&n), ["2 reminders came due while the PC was off or asleep"]);
    assert_eq!(n.shown[0].lines, ["Med A, due 8:00 AM", "Med C, due 9:00 AM"]);
    // each repeats on its own after the repeat interval
    c.tick(at(9, 40), &mut n);
    assert_eq!(titles(&n)[1..], ["Med A, still open since 8:00 AM", "Med C, still open since 9:00 AM"]);
}

#[test]
fn every_n_hours_starts_at_the_first_dose_and_says_when_the_next_is() {
    let mut c = core();
    let mut n = FakeNotifier::default();
    let id = c
        .add_med(
            &MedInfo { name: "Med D".into(), dose: String::new(), schedule: Schedule::Every { minutes: 240 }, note: String::new(), ..Default::default() },
            at(0, 0),
        )
        .unwrap();
    c.tick(at(9, 0), &mut n);
    assert!(n.shown.is_empty(), "nothing to remind before the first dose");
    let l = c.log(id, Kind::Taken, Some(at(11, 40)), None, at(11, 45), &mut n).unwrap();
    assert_eq!(l.text, "Logged Med D, 11:40 AM. Next: 3:40 PM.");
    c.tick(at(15, 40), &mut n);
    assert_eq!(titles(&n), ["Med D, due 3:40 PM"]);
    assert!(n.shown[0].lines.is_empty());
}

#[test]
fn undo_reopens_the_dose_and_the_reminder_returns() {
    let mut c = core();
    let mut n = FakeNotifier::default();
    let id = c.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
    c.tick(at(8, 0), &mut n);
    let l = c.log(id, Kind::Taken, None, c.status_of(id, at(8, 1)), at(8, 1), &mut n).unwrap();
    assert!(c.undo(l.seq, at(8, 2)).unwrap());
    assert_eq!(c.status_of(id, at(8, 3)), Some(Status::Due { due: at(8, 0) }));
    c.tick(at(8, 3), &mut n);
    assert_eq!(n.shown.len(), 2);
}

#[test]
fn stopping_a_med_removes_its_reminder() {
    let mut c = core();
    let mut n = FakeNotifier::default();
    let id = c.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
    c.tick(at(8, 0), &mut n);
    c.archive_med(id, at(8, 1), &mut n).unwrap();
    c.tick(at(8, 20), &mut n);
    assert_eq!(n.shown.len(), 1);
    assert_eq!(n.removed, ["m1"]);
    assert!(c.rows(at(8, 20)).is_empty());
}

#[test]
fn activation_arguments_parse_strictly() {
    assert_eq!(parse_activation("taken:3:1800000000"), Some(Action::Taken { med: 3, due: Timestamp::from_second(1_800_000_000).unwrap() }));
    assert_eq!(parse_activation("snooze:3"), Some(Action::Snooze { med: 3 }));
    assert_eq!(parse_activation("open"), Some(Action::Open));
    for junk in ["", "taken", "taken:x:1", "taken:1", "snooze:1:2", "delete:1", "taken:1:2:3"] {
        assert_eq!(parse_activation(junk), None, "{junk}");
    }
}

/// App copy states facts. No instructions about dosing, no judgement, no streaks.
#[test]
fn reminder_and_log_text_never_advises_or_judges() {
    let mut c = core();
    let mut n = FakeNotifier::default();
    let a = c.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
    c.add_med(&times("Med C", &[(9, 0)]), at(0, 0)).unwrap();
    c.tick(at(9, 30), &mut n);
    for m in 0..90 {
        c.tick(domain::add_secs(at(9, 31), m * 60), &mut n);
    }
    let mut texts: Vec<String> = n.shown.iter().flat_map(|t| std::iter::once(t.title.clone()).chain(t.lines.clone())).collect();
    texts.push(c.log(a, Kind::Skipped, None, None, at(11, 0), &mut n).unwrap().text);
    texts.push(c.summary(at(11, 0)));
    let banned = ["take now", "take it", "skip it", "double", "missed!", "forgot", "don't forget", "streak", "great job", "oops", "should"];
    for t in &texts {
        let low = t.to_lowercase();
        for b in banned {
            assert!(!low.contains(b), "{t:?} contains {b:?}");
        }
    }
    assert!(texts.iter().any(|t| t == "Skipped Med A, 11:00 AM. Next: Tomorrow 8:00 AM."));
}

/// The reminder process and the window are two processes on one data file. Both opened on a temp file here.
fn two_cores() -> (tempfile::TempDir, Core, Core) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("meds.db");
    let open = || {
        let Opened::Ready { store, .. } = Store::open(&path, &Dpapi).unwrap() else { panic!() };
        Core::new(store, pacific()).unwrap()
    };
    let a = open();
    let b = open();
    (dir, a, b)
}

/// Taken in the window removes the reminder in the other process, and Taken on the reminder shows in the window: both directions.
#[test]
fn a_dose_logged_in_one_process_shows_in_the_other_in_either_direction() {
    for window_first in [true, false] {
        let (_dir, mut reminders, mut window) = two_cores();
        let (mut rn, mut wn) = (FakeNotifier::default(), FakeNotifier::default());
        let id = reminders.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
        assert!(window.sync(&mut wn).unwrap(), "the window sees the new medication");
        assert_eq!(window.meds().len(), 1);
        reminders.tick(at(8, 0), &mut rn);
        assert_eq!(rn.shown.len(), 1);
        let (writer, writer_n, reader, reader_n) =
            if window_first { (&mut window, &mut wn, &mut reminders, &mut rn) } else { (&mut reminders, &mut rn, &mut window, &mut wn) };
        let seen = writer.status_of(id, at(8, 1));
        writer.log(id, Kind::Taken, None, seen, at(8, 2), writer_n).unwrap();
        assert!(reader.sync(reader_n).unwrap());
        assert!(matches!(reader.status_of(id, at(8, 3)), Some(Status::Upcoming { .. })), "window first: {window_first}");
        assert!(!reader.sync(reader_n).unwrap(), "nothing new the second time");
        for m in 0..30 {
            reminders.tick(domain::add_secs(at(8, 3), m * 60), &mut rn);
        }
        assert_eq!(rn.shown.len(), 1, "no repeat after the dose is logged (window first: {window_first})");
        assert_eq!(rn.removed, [format!("m{id}")], "the reminder is taken down (window first: {window_first})");
    }
}

/// Snooze in the window holds the other process's repeats until the snooze ends, whether or not it already showed the reminder.
#[test]
fn snooze_in_the_window_holds_the_reminders_in_the_other_process() {
    for shown_before in [true, false] {
        let (_dir, mut reminders, mut window) = two_cores();
        let (mut rn, mut wn) = (FakeNotifier::default(), FakeNotifier::default());
        let id = reminders.add_med(&times("Med A", &[(8, 0)]), at(0, 0)).unwrap();
        window.sync(&mut wn).unwrap();
        if shown_before {
            reminders.tick(at(8, 0), &mut rn);
        }
        window.snooze(id, at(8, 1), &mut wn);
        reminders.sync(&mut rn).unwrap();
        // ticks every minute until 8:10: nothing new shows
        for m in 1..10 {
            reminders.tick(domain::add_secs(at(8, 1), m * 60), &mut rn);
        }
        assert_eq!(rn.shown.len(), usize::from(shown_before), "held during the snooze (shown before: {shown_before})");
        assert_eq!(reminders.snoozed_until(id, at(8, 5)), Some(at(8, 11)));
        reminders.tick(at(8, 11), &mut rn);
        assert_eq!(rn.shown.len(), usize::from(shown_before) + 1, "shows again when the snooze ends (shown before: {shown_before})");
    }
}

/// A paused every-N-hours medication takes its reminder down and shows no more, and a logged dose brings reminders back.
#[test]
fn a_paused_course_stops_reminding_until_the_next_dose() {
    let mut c = core();
    let mut n = FakeNotifier::default();
    let id = c.add_med(&MedInfo { name: "Med A".into(), schedule: Schedule::Every { minutes: 360 }, ..Default::default() }, at(0, 0)).unwrap();
    c.log(id, Kind::Taken, Some(at(8, 0)), None, at(8, 0), &mut n).unwrap();
    c.tick(at(14, 0), &mut n);
    assert_eq!(n.shown.len(), 1);
    let next_day = domain::add_secs(at(14, 0), domain::DAY);
    c.tick(next_day, &mut n);
    assert_eq!(n.removed, [format!("m{id}")], "the open reminder is taken down");
    for h in 1..48 {
        c.tick(domain::add_secs(next_day, h * 3600), &mut n);
    }
    assert_eq!(n.shown.len(), 1, "no reminders while paused");
    let later = domain::add_secs(next_day, 48 * 3600);
    c.log(id, Kind::Taken, None, c.status_of(id, later), later, &mut n).unwrap();
    c.tick(domain::add_secs(later, 6 * 3600), &mut n);
    assert_eq!(n.shown.len(), 2, "reminders come back after the next dose");
}

/// A count entered without a time gets the time of saving, and undoing a dose puts it back on the count.
#[test]
fn a_supply_count_is_stamped_when_saved_and_undo_puts_a_dose_back() {
    let mut c = core();
    let mut n = FakeNotifier::default();
    let info = MedInfo {
        name: "Med A".into(),
        schedule: Schedule::Every { minutes: 360 },
        supply: Some(domain::Supply { count: 10.0, at: None }),
        ..Default::default()
    };
    let id = c.add_med(&info, at(7, 0)).unwrap();
    assert_eq!(c.med(id).unwrap().info.supply.as_ref().unwrap().at, Some(at(7, 0)));
    let logged = c.log(id, Kind::Taken, Some(at(8, 0)), None, at(8, 0), &mut n).unwrap();
    assert_eq!(c.supply_left(id, at(9, 0)).unwrap().left, 9.0);
    c.undo(logged.seq, at(9, 0)).unwrap();
    assert_eq!(c.supply_left(id, at(9, 0)).unwrap().left, 10.0);
    // a later edit that keeps the count keeps its time
    let kept = c.med(id).unwrap().info.clone();
    c.update_med(id, &kept, at(10, 0)).unwrap();
    assert_eq!(c.med(id).unwrap().info.supply.as_ref().unwrap().at, Some(at(7, 0)));
}
