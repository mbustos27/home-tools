//! Pure dose rules: no clock, no disk, no Windows. Every function takes `now` and the time zone, so tests can stand anywhere in time.
pub mod drugs;
pub mod fmt;
pub mod timeparse;

use jiff::Timestamp;
use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};

pub const DAY: i64 = 24 * 3600;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Schedule {
    /// The same clock times every day ("8:00 AM and 8:00 PM"). A late dose never moves the next one.
    Times(Vec<Time>),
    /// Every N minutes, counted from the last logged dose (taken or skipped).
    Every { minutes: u32 },
    /// No reminders. `min_gap_minutes` and `max_per_24h` (0 = none) are the limits the person entered; the app only shows them.
    AsNeeded { min_gap_minutes: u32, max_per_24h: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MedInfo {
    pub name: String,
    /// Free text as the person writes it ("1 tablet", "5 ml").
    pub dose: String,
    pub schedule: Schedule,
    #[serde(default)]
    pub note: String,
    /// Active ingredients of one unit (one tablet, one ml), when picked from the medication list. Empty when typed by hand.
    #[serde(default)]
    pub ingredients: Vec<Ingredient>,
    /// Units per dose (2 tablets = 2). None means 1.
    #[serde(default)]
    pub per_dose: Option<f64>,
    /// The RxNorm code it was picked from, if any.
    #[serde(default)]
    pub rxcui: Option<u32>,
    /// How many units were on hand, and when they were counted. Taken doses logged after that count come off it.
    #[serde(default)]
    pub supply: Option<Supply>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Supply {
    pub count: f64,
    /// When it was counted. None until saved: the store stamps it with the time of saving.
    pub at: Option<Timestamp>,
}

/// What is left of a counted supply, and how fast the schedule uses it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SupplyLeft {
    pub left: f64,
    /// Units a day at this schedule: from the times or hours set, or for as-needed the last 7 days' average. None when unknown.
    pub per_day: Option<f64>,
}

impl SupplyLeft {
    /// Whole days the supply lasts at this schedule.
    pub fn days(&self) -> Option<i64> {
        self.per_day.filter(|d| *d > 0.0).map(|d| (self.left.max(0.0) / d).floor() as i64)
    }
}

pub fn supply_left(med: &Med, events: &[Event], now: Timestamp) -> Option<SupplyLeft> {
    let s = med.info.supply.as_ref()?;
    let per_dose = med.info.per_dose.unwrap_or(1.0);
    let taken = |since: Timestamp| events.iter().filter(|e| e.med_id == med.id && e.kind == Kind::Taken && e.at > since && e.at <= now).count() as f64;
    let used = s.at.map_or(0.0, taken) * per_dose;
    let per_day = match &med.info.schedule {
        Schedule::Times(ts) if !ts.is_empty() => Some(ts.len() as f64 * per_dose),
        Schedule::Every { minutes } if *minutes > 0 => Some(24.0 * 60.0 / f64::from(*minutes) * per_dose),
        Schedule::AsNeeded { .. } => Some(taken(add_secs(now, -7 * DAY)) / 7.0 * per_dose).filter(|d| *d > 0.0),
        _ => None,
    };
    Some(SupplyLeft { left: s.count - used, per_day })
}

impl Default for MedInfo {
    fn default() -> MedInfo {
        MedInfo {
            name: String::new(),
            dose: String::new(),
            schedule: Schedule::Times(Vec::new()),
            note: String::new(),
            ingredients: Vec::new(),
            per_dose: None,
            rxcui: None,
            supply: None,
        }
    }
}

/// Your own limit for one ingredient over any 24 hours (the app only compares; it suggests no number).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Limit {
    /// Lowercase ingredient name, as in `Ingredient::name`.
    pub ingredient: String,
    pub unit: String,
    pub amount: f64,
}

/// A limit as typed: "3,000", or empty for none.
pub fn limit_amount(text: &str) -> Result<Option<f64>, String> {
    let t = text.trim().replace(',', "");
    if t.is_empty() {
        return Ok(None);
    }
    match t.parse::<f64>() {
        Ok(v) if v > 0.0 && v.is_finite() => Ok(Some(v)),
        _ => Err("Enter a number, or leave it empty.".into()),
    }
}

/// Total of each ingredient taken since `since`, across every medication that contains it (archived ones too),
/// for solid units only (mg, units, mEq; not mg/ml, which needs the volume). Sorted by name.
pub fn ingredient_totals(meds: &[Med], events: &[Event], since: Timestamp) -> Vec<(String, String, f64)> {
    let mut out: Vec<(String, String, f64)> = Vec::new();
    for e in events.iter().filter(|e| e.kind == Kind::Taken && e.at >= since) {
        let Some(m) = meds.iter().find(|m| m.id == e.med_id) else { continue };
        let n = m.info.per_dose.unwrap_or(1.0);
        for i in m.info.ingredients.iter().filter(|i| !i.unit.contains('/')) {
            let key = i.name.to_lowercase();
            match out.iter_mut().find(|(k, u, _)| *k == key && *u == i.unit) {
                Some(t) => t.2 += i.amount * n,
                None => out.push((key, i.unit.clone(), i.amount * n)),
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ingredient {
    pub name: String,
    pub amount: f64,
    /// As RxNorm writes it: MG, MG/ML, UNT, MEQ...
    pub unit: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Med {
    pub id: i64,
    pub created: Timestamp,
    pub info: MedInfo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Taken,
    Skipped,
}

/// A logged dose. Undo hides an event (the store keeps it, marked void); the rules only ever see live events.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub seq: i64,
    pub med_id: i64,
    pub kind: Kind,
    pub at: Timestamp,
    /// For clock-time schedules: the scheduled time this dose answers.
    pub slot: Option<Timestamp>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Due at `due`, in the future.
    Upcoming { due: Timestamp },
    /// Came due at `due` and has not been logged.
    Due { due: Timestamp },
    /// Every-N-hours with nothing logged yet: the timer starts at the first logged dose.
    NotStarted,
    /// Every-N-hours whose dose came due over 24 hours ago with nothing logged since (a course that ended, a break).
    /// No reminders; the timer starts again at the next logged dose. `last` is the last logged dose.
    Paused { last: Timestamp },
    /// As needed. `from` is when the entered limits allow the next one (None: now). `used` doses in the last 24 hours.
    AsNeeded { from: Option<Timestamp>, used: u32, max: u32 },
}

pub fn add_secs(t: Timestamp, secs: i64) -> Timestamp {
    Timestamp::from_second(t.as_second() + secs).unwrap_or(t)
}

/// The instant a local date and time names. A time skipped by a DST change moves forward by the gap (2:30 AM becomes 3:30 AM);
/// a time that happens twice takes the first.
pub fn local(tz: &TimeZone, date: Date, time: Time) -> Timestamp {
    tz.to_ambiguous_timestamp(date.to_datetime(time)).compatible().expect("dates near today are in range")
}

pub fn local_date(tz: &TimeZone, t: Timestamp) -> Date {
    tz.to_datetime(t).date()
}

/// Scheduled instants from the day before `around` to the day after, sorted, without repeats.
pub fn slots_near(times: &[Time], tz: &TimeZone, around: Timestamp) -> Vec<Timestamp> {
    let today = local_date(tz, around);
    let mut out = Vec::new();
    for d in [today.yesterday(), Ok(today), today.tomorrow()].into_iter().flatten() {
        for &t in times {
            out.push(local(tz, d, t));
        }
    }
    out.sort();
    out.dedup();
    out
}

fn handled(events: &[Event], slot: Timestamp) -> bool {
    events.iter().any(|e| e.slot == Some(slot))
}

/// `events`: this med's live events, any order.
pub fn status(med: &Med, events: &[Event], now: Timestamp, tz: &TimeZone) -> Status {
    match &med.info.schedule {
        Schedule::Times(times) => {
            let slots = slots_near(times, tz, now);
            // the latest scheduled time that has passed, if it came after the med was added and is not logged
            if let Some(&open) = slots.iter().rev().find(|s| **s <= now)
                && open >= med.created
                && now.as_second() - open.as_second() < DAY
                && !handled(events, open)
            {
                return Status::Due { due: open };
            }
            match slots.into_iter().find(|s| *s > now && !handled(events, *s)) {
                Some(due) => Status::Upcoming { due },
                // every slot in reach is logged ahead: the next day's first slot
                None => {
                    let further = slots_near(times, tz, add_secs(now, DAY)).into_iter().find(|s| *s > now && !handled(events, *s));
                    Status::Upcoming { due: further.unwrap_or(add_secs(now, DAY)) }
                }
            }
        }
        Schedule::Every { minutes } => match events.iter().filter(|e| e.at <= now).map(|e| e.at).max() {
            None => Status::NotStarted,
            Some(last) => {
                let due = add_secs(last, i64::from(*minutes) * 60);
                if now.as_second() - due.as_second() >= DAY {
                    // same reach as a clock-time dose: open for 24 hours, then it stops asking
                    Status::Paused { last }
                } else if due <= now {
                    Status::Due { due }
                } else {
                    Status::Upcoming { due }
                }
            }
        },
        Schedule::AsNeeded { min_gap_minutes, max_per_24h } => {
            let since = add_secs(now, -DAY);
            let mut taken: Vec<Timestamp> = events.iter().filter(|e| e.kind == Kind::Taken && e.at > since && e.at <= now).map(|e| e.at).collect();
            taken.sort();
            let used = taken.len() as u32;
            let mut from: Option<Timestamp> = None;
            if let Some(&last) = taken.last()
                && *min_gap_minutes > 0
            {
                from = Some(add_secs(last, i64::from(*min_gap_minutes) * 60));
            }
            if *max_per_24h > 0 && used >= *max_per_24h {
                // the window frees one dose when the oldest counted one is 24 hours old
                let oldest_that_must_leave = taken[(used - *max_per_24h) as usize];
                let free = add_secs(oldest_that_must_leave, DAY);
                from = Some(from.map_or(free, |f| f.max(free)));
            }
            Status::AsNeeded { from: from.filter(|f| *f > now), used, max: *max_per_24h }
        }
    }
}

/// The scheduled time a dose logged at `at` answers, for clock-time schedules: the nearest unlogged one, if it is closer than
/// half the gap to its neighbours (so an evening dose is never filed under tomorrow morning). None for other schedules.
pub fn slot_for(med: &Med, events: &[Event], at: Timestamp, tz: &TimeZone) -> Option<Timestamp> {
    let Schedule::Times(times) = &med.info.schedule else { return None };
    let slots = slots_near(times, tz, at);
    let mut best: Option<(i64, Timestamp)> = None;
    for (i, &s) in slots.iter().enumerate() {
        if handled(events, s) {
            continue;
        }
        let prev_gap = if i > 0 { s.as_second() - slots[i - 1].as_second() } else { DAY };
        let next_gap = slots.get(i + 1).map_or(DAY, |n| n.as_second() - s.as_second());
        let reach = prev_gap.min(next_gap) / 2;
        let dist = (at.as_second() - s.as_second()).abs();
        if dist <= reach && best.is_none_or(|(d, _)| dist < d) {
            best = Some((dist, s));
        }
    }
    best.map(|(_, s)| s)
}

/// The latest live event, for "Last: 8:12 AM".
pub fn last_event(events: &[Event]) -> Option<&Event> {
    events.iter().max_by_key(|e| (e.at, e.seq))
}

/// Clock-time doses between `from` and `to` that were never logged, for the history list.
pub fn not_logged(med: &Med, events: &[Event], from: Timestamp, to: Timestamp, tz: &TimeZone) -> Vec<Timestamp> {
    let Schedule::Times(times) = &med.info.schedule else { return Vec::new() };
    let mut out = Vec::new();
    let mut day = local_date(tz, from);
    let last = local_date(tz, to);
    while day <= last {
        for &t in times {
            let s = local(tz, day, t);
            if s >= from && s < to && s >= med.created && !handled(events, s) {
                out.push(s);
            }
        }
        match day.tomorrow() {
            Ok(d) => day = d,
            Err(_) => break,
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests;
