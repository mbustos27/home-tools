use super::*;
use jiff::civil::{date, time};

/// US Pacific rules as a POSIX TZ string: the same rules the app builds from Windows' own zone settings.
pub fn pacific() -> TimeZone {
    TimeZone::posix("PST8PDT,M3.2.0,M11.1.0").unwrap()
}

fn at(tz: &TimeZone, y: i16, mo: i8, d: i8, h: i8, mi: i8) -> Timestamp {
    local(tz, date(y, mo, d), time(h, mi, 0, 0))
}

fn med(schedule: Schedule, created: Timestamp) -> Med {
    Med { id: 1, created, info: MedInfo { name: "Med A".into(), dose: "1 tablet".into(), schedule, note: String::new(), ..Default::default() } }
}

fn taken(seq: i64, at: Timestamp, slot: Option<Timestamp>) -> Event {
    Event { seq, med_id: 1, kind: Kind::Taken, at, slot }
}

fn shown(tz: &TimeZone, s: Status, now: Timestamp) -> String {
    match s {
        Status::Upcoming { due } => format!("upcoming {}", fmt::when(due, now, tz)),
        Status::Due { due } => format!("due {}", fmt::when(due, now, tz)),
        Status::NotStarted => "not started".into(),
        Status::Paused { last } => format!("paused since {}", fmt::when(last, now, tz)),
        Status::AsNeeded { from, used, max } => format!("as needed {used}/{max} from {:?}", from.map(|f| fmt::when(f, now, tz))),
    }
}

#[test]
fn clock_times_come_due_and_a_late_dose_does_not_move_the_next() {
    let tz = pacific();
    let m = med(Schedule::Times(vec![time(8, 0, 0, 0), time(20, 0, 0, 0)]), at(&tz, 2026, 12, 16, 0, 0));
    let now = at(&tz, 2026, 12, 16, 7, 59);
    assert_eq!(shown(&tz, status(&m, &[], now, &tz), now), "upcoming 8:00 AM");
    let now = at(&tz, 2026, 12, 16, 9, 30);
    assert_eq!(shown(&tz, status(&m, &[], now, &tz), now), "due 8:00 AM");
    // logged 90 minutes late: answered the 8 AM slot; the next is still 8 PM
    let slot = slot_for(&m, &[], now, &tz);
    assert_eq!(slot, Some(at(&tz, 2026, 12, 16, 8, 0)));
    let ev = [taken(1, now, slot)];
    assert_eq!(shown(&tz, status(&m, &ev, now, &tz), now), "upcoming 8:00 PM");
}

/// A time nobody logged stays open until the next scheduled time arrives; then it counts as not logged.
#[test]
fn an_unlogged_dose_stays_open_until_the_next_time_comes() {
    let tz = pacific();
    let m = med(Schedule::Times(vec![time(8, 0, 0, 0), time(20, 0, 0, 0)]), at(&tz, 2026, 12, 1, 7, 0));
    let now = at(&tz, 2026, 12, 16, 7, 59);
    assert_eq!(shown(&tz, status(&m, &[], now, &tz), now), "due Yesterday 8:00 PM");
    let now = at(&tz, 2026, 12, 16, 8, 1);
    assert_eq!(shown(&tz, status(&m, &[], now, &tz), now), "due 8:00 AM");
}

#[test]
fn a_med_added_after_todays_time_is_not_due_until_the_next_one() {
    let tz = pacific();
    let m = med(Schedule::Times(vec![time(8, 0, 0, 0)]), at(&tz, 2026, 12, 16, 10, 0));
    let now = at(&tz, 2026, 12, 16, 10, 5);
    assert_eq!(shown(&tz, status(&m, &[], now, &tz), now), "upcoming Tomorrow 8:00 AM");
}

#[test]
fn an_early_dose_answers_the_coming_time_and_a_late_evening_dose_is_not_filed_under_tomorrow() {
    let tz = pacific();
    let m = med(Schedule::Times(vec![time(8, 0, 0, 0)]), at(&tz, 2026, 12, 16, 0, 0));
    let early = at(&tz, 2026, 12, 16, 7, 30);
    let slot = slot_for(&m, &[], early, &tz);
    assert_eq!(slot, Some(at(&tz, 2026, 12, 16, 8, 0)));
    let ev = [taken(1, early, slot)];
    assert_eq!(shown(&tz, status(&m, &ev, early, &tz), early), "upcoming Tomorrow 8:00 AM");
    // once a day: anything within 12 h of 8 AM belongs to it; 11 PM is 9 h from tomorrow's 8 AM, but today's is logged
    let late = at(&tz, 2026, 12, 16, 23, 0);
    assert_eq!(slot_for(&m, &ev, late, &tz), Some(at(&tz, 2026, 12, 17, 8, 0)));
    // twice a day: 2:01 PM is past the midpoint, so it answers 8 PM, never 8 AM tomorrow
    let m2 = med(Schedule::Times(vec![time(8, 0, 0, 0), time(20, 0, 0, 0)]), at(&tz, 2026, 12, 1, 7, 0));
    assert_eq!(slot_for(&m2, &[], at(&tz, 2026, 12, 16, 14, 1), &tz), Some(at(&tz, 2026, 12, 16, 20, 0)));
}

#[test]
fn every_n_hours_counts_from_the_last_dose() {
    let tz = pacific();
    let m = med(Schedule::Every { minutes: 8 * 60 }, at(&tz, 2026, 12, 1, 7, 0));
    let now = at(&tz, 2026, 12, 16, 9, 0);
    assert_eq!(status(&m, &[], now, &tz), Status::NotStarted);
    let ev = [taken(1, at(&tz, 2026, 12, 16, 7, 40), None)];
    assert_eq!(shown(&tz, status(&m, &ev, now, &tz), now), "upcoming 3:40 PM");
    let later = at(&tz, 2026, 12, 16, 16, 0);
    assert_eq!(shown(&tz, status(&m, &ev, later, &tz), later), "due 3:40 PM");
}

/// An every-N-hours dose left unlogged for a full day stops asking (a course that ended), like a clock-time dose does,
/// and the next logged dose starts the timer again.
#[test]
fn every_n_hours_pauses_a_day_after_the_missed_dose_and_restarts_at_the_next() {
    let tz = pacific();
    let m = med(Schedule::Every { minutes: 6 * 60 }, at(&tz, 2026, 12, 1, 7, 0));
    let ev = vec![taken(1, at(&tz, 2026, 12, 18, 14, 15), None)];
    let still = at(&tz, 2026, 12, 19, 20, 14);
    assert_eq!(shown(&tz, status(&m, &ev, still, &tz), still), "due Yesterday 8:15 PM");
    let day = at(&tz, 2026, 12, 19, 20, 15);
    assert_eq!(shown(&tz, status(&m, &ev, day, &tz), day), "paused since Yesterday 2:15 PM");
    let week = at(&tz, 2026, 12, 25, 23, 0);
    assert!(matches!(status(&m, &ev, week, &tz), Status::Paused { .. }));
    let mut ev = ev;
    ev.push(taken(2, at(&tz, 2026, 12, 25, 22, 0), None));
    assert_eq!(shown(&tz, status(&m, &ev, week, &tz), week), "upcoming Tomorrow 4:00 AM");
}

#[test]
fn as_needed_shows_the_entered_gap_and_the_rolling_24_hour_count() {
    let tz = pacific();
    let m = med(Schedule::AsNeeded { min_gap_minutes: 240, max_per_24h: 2 }, at(&tz, 2026, 12, 1, 7, 0));
    let ev = [taken(1, at(&tz, 2026, 12, 15, 22, 0), None), taken(2, at(&tz, 2026, 12, 16, 10, 0), None)];
    let now = at(&tz, 2026, 12, 16, 11, 0);
    // 2 of 2 used: the first leaves the window at 10:00 PM today, later than the 4-hour gap (2:00 PM)
    assert_eq!(shown(&tz, status(&m, &ev, now, &tz), now), "as needed 2/2 from Some(\"10:00 PM\")");
    let next_day = at(&tz, 2026, 12, 16, 22, 30);
    assert_eq!(shown(&tz, status(&m, &ev, next_day, &tz), next_day), "as needed 1/2 from None");
}

#[test]
fn as_needed_never_allows_more_than_the_cap_in_any_24_hours() {
    // property: log a dose every time the rules allow it, minute by minute for 3 days; no 24-hour window ever holds more than the cap
    let tz = pacific();
    let m = med(Schedule::AsNeeded { min_gap_minutes: 30, max_per_24h: 3 }, at(&tz, 2026, 12, 1, 0, 0));
    let mut ev: Vec<Event> = Vec::new();
    let start = at(&tz, 2026, 12, 2, 0, 0);
    for minute in 0..(3 * 24 * 60) {
        let now = add_secs(start, minute * 60);
        if let Status::AsNeeded { from: None, used, max } = status(&m, &ev, now, &tz) {
            assert!(used < max || max == 0);
            ev.push(taken(ev.len() as i64, now, None));
        }
    }
    for e in &ev {
        let in_window = ev.iter().filter(|o| o.at >= e.at && o.at.as_second() < e.at.as_second() + DAY).count();
        assert!(in_window <= 3, "window starting {} holds {in_window}", e.at);
    }
    assert!(ev.len() >= 9);
}

#[test]
fn dst_2027_clock_times_keep_their_local_time_and_intervals_keep_elapsed_hours() {
    let tz = pacific();
    // spring forward, Sun Mar 14 2027: 2:00 AM -> 3:00 AM
    let m = med(Schedule::Times(vec![time(2, 30, 0, 0), time(8, 0, 0, 0)]), at(&tz, 2027, 3, 1, 0, 0));
    let slots = slots_near(&[time(2, 30, 0, 0), time(8, 0, 0, 0)], &tz, at(&tz, 2027, 3, 14, 12, 0));
    let day: Vec<String> = slots.iter().filter(|s| local_date(&tz, **s) == date(2027, 3, 14)).map(|s| timeparse::fmt_time(tz.to_datetime(*s).time())).collect();
    // the 2:30 AM that does not exist fires once, at 3:30 AM; 8:00 AM is still 8:00 AM
    assert_eq!(day, ["3:30 AM", "8:00 AM"]);
    let morning = at(&tz, 2027, 3, 14, 7, 0);
    assert_eq!(shown(&tz, status(&m, &[], morning, &tz), morning), "due 3:30 AM");

    // fall back, Sun Nov 7 2027: 1:30 AM happens twice; the dose fires once, at the first
    let slots = slots_near(&[time(1, 30, 0, 0)], &tz, at(&tz, 2027, 11, 7, 12, 0));
    assert_eq!(slots.iter().filter(|s| local_date(&tz, **s) == date(2027, 11, 7)).count(), 1);

    // every 8 h across the change is 8 elapsed hours: 10:00 PM + 8 h = 7:00 AM PDT on Mar 14
    let e = med(Schedule::Every { minutes: 480 }, at(&tz, 2027, 3, 1, 0, 0));
    let ev = [taken(1, at(&tz, 2027, 3, 13, 22, 0), None)];
    let now = at(&tz, 2027, 3, 14, 1, 0);
    let Status::Upcoming { due } = status(&e, &ev, now, &tz) else { panic!() };
    assert_eq!(due.as_second() - ev[0].at.as_second(), 8 * 3600);
    assert_eq!(fmt::when(due, now, &tz), "7:00 AM");
}

#[test]
fn history_lists_the_clock_times_that_were_never_logged() {
    let tz = pacific();
    let m = med(Schedule::Times(vec![time(8, 0, 0, 0), time(20, 0, 0, 0)]), at(&tz, 2026, 12, 15, 7, 0));
    let s = at(&tz, 2026, 12, 15, 8, 0);
    let ev = [taken(1, add_secs(s, 300), Some(s))];
    let missing = not_logged(&m, &ev, at(&tz, 2026, 12, 15, 0, 0), at(&tz, 2026, 12, 16, 9, 0), &tz);
    let now = at(&tz, 2026, 12, 16, 9, 0);
    let words: Vec<String> = missing.iter().map(|t| fmt::when(*t, now, &tz)).collect();
    assert_eq!(words, ["Yesterday 8:00 PM", "8:00 AM"]);
}

#[test]
fn spans_and_schedules_read_plainly() {
    assert_eq!(fmt::span(45), "45 s");
    assert_eq!(fmt::span(12 * 60 + 5), "12 min");
    assert_eq!(fmt::span(3600 + 5 * 60), "1 h 05 min");
    assert_eq!(fmt::schedule(&Schedule::Times(vec![time(8, 0, 0, 0), time(20, 30, 0, 0)])), "8:00 AM, 8:30 PM");
    assert_eq!(fmt::schedule(&Schedule::Every { minutes: 480 }), "Every 8 h from the last dose");
    assert_eq!(fmt::schedule(&Schedule::AsNeeded { min_gap_minutes: 240, max_per_24h: 4 }), "As needed, 4 h apart, up to 4 in 24 h");
    assert_eq!(fmt::schedule(&Schedule::AsNeeded { min_gap_minutes: 0, max_per_24h: 0 }), "As needed");
}

/// Taken doses logged after the count come off it (skips and doses before the count do not), and the schedule says how long it lasts.
#[test]
fn supply_counts_down_from_the_count_and_reads_as_days_at_this_schedule() {
    let tz = pacific();
    let mut m = med(Schedule::Every { minutes: 6 * 60 }, at(&tz, 2026, 12, 1, 7, 0));
    m.info.per_dose = Some(2.0);
    m.info.supply = Some(Supply { count: 30.0, at: Some(at(&tz, 2026, 12, 16, 7, 0)) });
    let mut skip = taken(3, at(&tz, 2026, 12, 16, 14, 0), None);
    skip.kind = Kind::Skipped;
    let ev = [taken(1, at(&tz, 2026, 12, 16, 6, 0), None), taken(2, at(&tz, 2026, 12, 16, 8, 0), None), skip, taken(4, at(&tz, 2026, 12, 16, 15, 0), None)];
    let now = at(&tz, 2026, 12, 16, 16, 0);
    let l = supply_left(&m, &ev, now).unwrap();
    assert_eq!(l.left, 26.0);
    assert_eq!(fmt::supply(&l, now, &tz), ("26 on hand · about 3 days at this schedule, to Sat Dec 19".into(), true));
    m.info.schedule = Schedule::Times(vec![time(8, 0, 0, 0)]);
    let l = supply_left(&m, &ev, now).unwrap();
    assert_eq!(fmt::supply(&l, now, &tz), ("26 on hand · about 13 days at this schedule, to Tue Dec 29".into(), false));
    // as needed with nothing taken in the last week: no rate to go by
    m.info.schedule = Schedule::AsNeeded { min_gap_minutes: 0, max_per_24h: 0 };
    let later = at(&tz, 2026, 12, 25, 9, 0);
    assert_eq!(fmt::supply(&supply_left(&m, &ev, later).unwrap(), later, &tz), ("26 on hand".into(), false));
    m.info.supply = Some(Supply { count: 2.0, at: Some(at(&tz, 2026, 12, 16, 7, 0)) });
    assert_eq!(fmt::supply(&supply_left(&m, &ev, now).unwrap(), now, &tz), ("None on hand by your count".into(), true));
    m.info.supply = None;
    assert_eq!(supply_left(&m, &ev, now), None);
}
