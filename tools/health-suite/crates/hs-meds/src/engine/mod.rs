//! The app's state and the reminder rules. One `Core` sits behind a mutex; the window and the scheduler thread both call it.
//! Nothing here touches Windows: toasts go through `Notifier`, time comes in as `now`, so tests drive it with a fake clock and a fake notifier.
use crate::domain::{self, Event, Kind, Med, MedInfo, Schedule, Status, fmt};
use crate::store::{Settings, Store, StoreError};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use std::collections::HashMap;

pub const GROUP: &str = "hs-meds";
/// A gap this long between two ticks means the PC slept or the app was not running.
const AWAY_SECS: i64 = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub tag: String,
    pub title: String,
    pub lines: Vec<String>,
    /// (label, argument) pairs; the argument comes back through `parse_activation`.
    pub buttons: Vec<(String, String)>,
    /// What clicking the toast body sends.
    pub launch: String,
}

pub trait Notifier: Send {
    fn show(&mut self, t: &Toast);
    fn remove(&mut self, tag: &str);
    /// Why toasts cannot appear, if they cannot (notifications off in Windows).
    fn blocked(&self) -> Option<String> {
        None
    }
}

/// Records toasts instead of showing them.
#[derive(Default, Debug)]
pub struct FakeNotifier {
    pub shown: Vec<Toast>,
    pub removed: Vec<String>,
}

impl Notifier for FakeNotifier {
    fn show(&mut self, t: &Toast) {
        self.shown.push(t.clone());
    }
    fn remove(&mut self, tag: &str) {
        self.removed.push(tag.to_string());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Taken { med: i64, due: Timestamp },
    Skip { med: i64, due: Timestamp },
    Snooze { med: i64 },
    Open,
}

/// Toast button arguments: `taken:<med>:<due seconds>`, `skip:<med>:<due>`, `snooze:<med>`, `open`.
pub fn parse_activation(arg: &str) -> Option<Action> {
    let mut p = arg.trim().split(':');
    let verb = p.next()?;
    let num = |s: Option<&str>| s.and_then(|v| v.parse::<i64>().ok());
    let a = match verb {
        "open" => Action::Open,
        "snooze" => Action::Snooze { med: num(p.next())? },
        "taken" | "skip" => {
            let med = num(p.next())?;
            let due = Timestamp::from_second(num(p.next())?).ok()?;
            if verb == "taken" { Action::Taken { med, due } } else { Action::Skip { med, due } }
        }
        _ => return None,
    };
    if p.next().is_some() {
        return None;
    }
    Some(a)
}

fn tag(med: i64) -> String {
    format!("m{med}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Track {
    due: Timestamp,
    shown: u32,
    next_at: Timestamp,
    snoozed: bool,
}

/// What a log did, for the line under the list ("Logged Med A, 8:12 AM. Next: 8:00 PM.").
#[derive(Debug, Clone, PartialEq)]
pub struct Logged {
    pub seq: i64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LogError {
    #[error("{0} was already logged.")]
    Changed(String),
    #[error("No medication with that id.")]
    NoSuchMed,
    #[error("{0}")]
    Store(String),
}

impl From<StoreError> for LogError {
    fn from(e: StoreError) -> Self {
        LogError::Store(e.to_string())
    }
}

/// One medication as the Today list shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub med: Med,
    pub status: Status,
    pub last: Option<Event>,
}

/// One line of the history: a logged dose, or a clock-time dose nobody logged (`seq` None).
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryItem {
    pub at: Timestamp,
    pub med: i64,
    pub name: String,
    /// "Taken · for 8:00 AM", "Skipped", "Not logged".
    pub what: String,
    /// What `undo` takes.
    pub seq: Option<i64>,
}

pub const NOT_LOGGED: &str = "Not logged";

pub struct Core {
    store: Store,
    pub tz: TimeZone,
    meds: Vec<Med>,
    all_meds: Vec<Med>,
    events: Vec<Event>,
    pub settings: Settings,
    tracks: HashMap<i64, Track>,
    last_tick: Option<Timestamp>,
    /// Bumped on every change, so the window knows to redraw.
    pub version: u64,
    /// The store's data version when last read: it changes when the other process (window or reminders) writes.
    data_version: i64,
    /// Snoozes, shared with the other process through the store: medication -> (due it belongs to, until).
    snoozes: HashMap<i64, (Timestamp, Timestamp)>,
    /// Your own ingredient limits.
    pub limits: Vec<domain::Limit>,
}

impl Core {
    pub fn new(store: Store, tz: TimeZone) -> Result<Core, StoreError> {
        let settings = store.settings();
        let data_version = store.data_version();
        let mut c = Core {
            store,
            tz,
            meds: Vec::new(),
            all_meds: Vec::new(),
            events: Vec::new(),
            settings,
            tracks: HashMap::new(),
            last_tick: None,
            version: 0,
            data_version,
            snoozes: HashMap::new(),
            limits: Vec::new(),
        };
        c.reload()?;
        c.load_snoozes();
        Ok(c)
    }

    fn load_snoozes(&mut self) {
        self.snoozes =
            self.store.snoozes().into_iter().filter_map(|(m, d, u)| Some((m, (Timestamp::from_second(d).ok()?, Timestamp::from_second(u).ok()?)))).collect();
    }

    /// Reads what the other process wrote (doses, edits, settings, snoozes), if anything. Returns true when something changed.
    pub fn sync(&mut self, n: &mut dyn Notifier) -> Result<bool, StoreError> {
        let v = self.store.data_version();
        if v == self.data_version {
            return Ok(false);
        }
        self.data_version = v;
        self.settings = self.store.settings();
        self.reload()?;
        self.load_snoozes();
        let mut quiet = Vec::new();
        for (id, t) in self.tracks.iter_mut() {
            if let Some((due, until)) = self.snoozes.get(id)
                && *due == t.due
                && (!t.snoozed || t.next_at != *until)
            {
                t.next_at = *until;
                t.snoozed = true;
                quiet.push(*id);
            }
        }
        for id in quiet {
            n.remove(&tag(id));
        }
        Ok(true)
    }

    fn reload(&mut self) -> Result<(), StoreError> {
        self.limits = self.store.limits();
        self.meds = self.store.meds()?;
        self.all_meds = self.store.all_meds()?;
        self.events = self.store.events()?;
        self.version += 1;
        Ok(())
    }

    pub fn save_limits(&mut self, limits: Vec<domain::Limit>) -> Result<(), StoreError> {
        self.store.save_limits(&limits)?;
        self.limits = limits;
        self.version += 1;
        Ok(())
    }

    /// Each ingredient taken in the 24 hours before `now`, with your limit for it if you set one.
    pub fn ingredient_totals(&self, now: Timestamp) -> Vec<(String, String, f64, Option<f64>)> {
        domain::ingredient_totals(&self.all_meds, &self.events, domain::add_secs(now, -domain::DAY))
            .into_iter()
            .map(|(name, unit, total)| {
                let limit = self.limits.iter().find(|l| l.ingredient == name && l.unit == unit).map(|l| l.amount);
                (name, unit, total, limit)
            })
            .collect()
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn meds(&self) -> &[Med] {
        &self.meds
    }

    /// Every medication, the ones no longer tracked too.
    pub fn all_meds(&self) -> &[Med] {
        &self.all_meds
    }

    pub fn med(&self, id: i64) -> Option<&Med> {
        self.all_meds.iter().find(|m| m.id == id)
    }

    /// What is left of the supply counted for `id`, if one was entered.
    pub fn supply_left(&self, id: i64, now: Timestamp) -> Option<domain::SupplyLeft> {
        domain::supply_left(self.med(id)?, &self.events, now)
    }

    fn events_of(&self, id: i64) -> Vec<Event> {
        self.events.iter().filter(|e| e.med_id == id).cloned().collect()
    }

    pub fn status_of(&self, id: i64, now: Timestamp) -> Option<Status> {
        let m = self.meds.iter().find(|m| m.id == id)?;
        Some(domain::status(m, &self.events_of(id), now, &self.tz))
    }

    /// Whether a plain "Taken" now answers a scheduled dose. False for a clock-time med whose next time is far off (just logged):
    /// the window then offers only "Taken at…", so one press cannot log a second dose by accident.
    pub fn taken_now_fits(&self, id: i64, now: Timestamp) -> bool {
        let Some(m) = self.meds.iter().find(|m| m.id == id) else { return false };
        match (&m.info.schedule, self.status_of(id, now)) {
            (Schedule::Times(_), Some(Status::Upcoming { .. })) => domain::slot_for(m, &self.events_of(id), now, &self.tz).is_some(),
            _ => true,
        }
    }

    /// Due first (longest waiting first), then the next ones by time, then the rest in the order added.
    pub fn rows(&self, now: Timestamp) -> Vec<Row> {
        let mut rows: Vec<Row> = self
            .meds
            .iter()
            .map(|m| {
                let ev = self.events_of(m.id);
                Row { status: domain::status(m, &ev, now, &self.tz), last: domain::last_event(&ev).cloned(), med: m.clone() }
            })
            .collect();
        let key = |r: &Row| match r.status {
            Status::Due { due } => (0, due.as_second()),
            Status::Upcoming { due } => (1, due.as_second()),
            Status::NotStarted => (2, r.med.id),
            Status::AsNeeded { .. } => (3, r.med.id),
            Status::Paused { .. } => (4, r.med.id),
        };
        rows.sort_by_key(key);
        rows
    }

    /// Live events from `since` on, newest first, for the history list.
    pub fn events_since(&self, since: Timestamp) -> Vec<Event> {
        let mut v: Vec<Event> = self.events.iter().filter(|e| e.at >= since).cloned().collect();
        v.sort_by_key(|e| std::cmp::Reverse((e.at, e.seq)));
        v
    }

    /// A live event by its number.
    pub fn event(&self, seq: i64) -> Option<&Event> {
        self.events.iter().find(|e| e.seq == seq)
    }

    /// The entry made last (whatever time it is for), of one medication or of all.
    pub fn last_entry(&self, med: Option<i64>) -> Option<&Event> {
        self.events.iter().filter(|e| med.is_none_or(|m| e.med_id == m)).max_by_key(|e| e.seq)
    }

    /// The history since `since`, newest first: every logged dose, and the clock-time doses that never were.
    pub fn history(&self, since: Timestamp, now: Timestamp) -> Vec<HistoryItem> {
        let mut items = Vec::new();
        for e in self.events_since(since) {
            let name = self.med(e.med_id).map(|m| m.info.name.clone()).unwrap_or_else(|| "(removed)".into());
            let what = match (e.kind, e.slot) {
                (Kind::Taken, Some(s)) => format!("Taken · for {}", fmt::when(s, now, &self.tz)),
                (Kind::Taken, None) => "Taken".to_string(),
                (Kind::Skipped, Some(s)) => format!("Skipped · {}", fmt::when(s, now, &self.tz)),
                (Kind::Skipped, None) => "Skipped".to_string(),
            };
            items.push(HistoryItem { at: e.at, med: e.med_id, name, what, seq: Some(e.seq) });
        }
        for (med, at) in self.not_logged(since, now) {
            let name = self.med(med).map(|m| m.info.name.clone()).unwrap_or_default();
            items.push(HistoryItem { at, med, name, what: NOT_LOGGED.into(), seq: None });
        }
        items.sort_by_key(|i| std::cmp::Reverse(i.at));
        items
    }

    /// The ingredients a limit can be set for, (name, unit): those of the medications tracked now, in solid units.
    pub fn limit_ingredients(&self) -> Vec<(String, String)> {
        let mut names: Vec<(String, String)> = Vec::new();
        for i in self.meds.iter().flat_map(|m| &m.info.ingredients).filter(|i| !i.unit.contains('/')) {
            let k = (i.name.to_lowercase(), i.unit.clone());
            if !names.contains(&k) {
                names.push(k);
            }
        }
        names.sort();
        names
    }

    /// Clock-time doses between `from` and `to` that nobody logged, per med.
    pub fn not_logged(&self, from: Timestamp, to: Timestamp) -> Vec<(i64, Timestamp)> {
        let mut out = Vec::new();
        for m in &self.meds {
            for t in domain::not_logged(m, &self.events_of(m.id), from, to, &self.tz) {
                out.push((m.id, t));
            }
        }
        out
    }

    pub fn add_med(&mut self, info: &MedInfo, now: Timestamp) -> Result<i64, StoreError> {
        let id = self.store.add_med(&stamped(info, now), now)?;
        self.reload()?;
        Ok(id)
    }

    /// `now` stamps a supply count that was just entered.
    pub fn update_med(&mut self, id: i64, info: &MedInfo, now: Timestamp) -> Result<(), StoreError> {
        self.store.update_med(id, &stamped(info, now))?;
        self.reload()
    }

    pub fn archive_med(&mut self, id: i64, now: Timestamp, n: &mut dyn Notifier) -> Result<(), StoreError> {
        self.store.archive_med(id, now)?;
        if self.tracks.remove(&id).is_some() {
            n.remove(&tag(id));
        }
        self.reload()
    }

    pub fn save_settings(&mut self, s: Settings) -> Result<(), StoreError> {
        self.store.save_settings(&s)?;
        self.settings = s;
        self.version += 1;
        Ok(())
    }

    /// Log a dose. `seen` is the status the person was looking at: if it changed meanwhile (the toast and the window both pressed),
    /// nothing is logged twice. `at` None means now; `seen` None means "log at this time regardless" (the Taken-at entry).
    pub fn log(&mut self, med: i64, kind: Kind, at: Option<Timestamp>, seen: Option<Status>, now: Timestamp, n: &mut dyn Notifier) -> Result<Logged, LogError> {
        let m = self.meds.iter().find(|m| m.id == med).cloned().ok_or(LogError::NoSuchMed)?;
        let ev = self.events_of(med);
        let current = domain::status(&m, &ev, now, &self.tz);
        if let Some(seen) = seen
            && seen != current
        {
            return Err(LogError::Changed(m.info.name.clone()));
        }
        let at = at.unwrap_or(now);
        let slot = match (kind, current, seen) {
            // skipping or answering the dose that is due: it is that dose, whatever the time
            (_, Status::Due { due }, Some(_)) if matches!(m.info.schedule, Schedule::Times(_)) => Some(due),
            _ => domain::slot_for(&m, &ev, at, &self.tz),
        };
        let seq = self.store.log(med, kind, at, slot, now)?;
        self.reload()?;
        if self.tracks.remove(&med).is_some() {
            n.remove(&tag(med));
        }
        let verb = if kind == Kind::Taken { "Logged" } else { "Skipped" };
        let mut text = format!("{verb} {}, {}.", m.info.name, fmt::when(at, now, &self.tz));
        match self.status_of(med, now) {
            Some(Status::Upcoming { due }) => text.push_str(&format!(" Next: {}.", fmt::when(due, now, &self.tz))),
            Some(Status::Due { due }) => text.push_str(&format!(" Still open: {}.", fmt::when(due, now, &self.tz))),
            Some(Status::AsNeeded { used, max, .. }) if max > 0 => text.push_str(&format!(" {used} of {max} in the last 24 h.")),
            _ => {}
        }
        Ok(Logged { seq, text })
    }

    pub fn undo(&mut self, seq: i64, now: Timestamp) -> Result<bool, StoreError> {
        let done = self.store.void(seq, now)?;
        self.reload()?;
        Ok(done)
    }

    pub fn snooze(&mut self, med: i64, now: Timestamp, n: &mut dyn Notifier) {
        let mins = i64::from(self.settings.snooze_minutes.max(1));
        if let Some(Status::Due { due }) = self.status_of(med, now) {
            let t = self.tracks.entry(med).or_insert(Track { due, shown: 0, next_at: now, snoozed: false });
            t.next_at = domain::add_secs(now, mins * 60);
            t.snoozed = true;
            let until = t.next_at;
            n.remove(&tag(med));
            self.snoozes.retain(|_, (_, u)| u.as_second() > now.as_second() - domain::DAY);
            self.snoozes.insert(med, (due, until));
            let list: Vec<(i64, i64, i64)> = self.snoozes.iter().map(|(m, (d, u))| (*m, d.as_second(), u.as_second())).collect();
            // a failed write only means the other process does not see this snooze
            let _ = self.store.save_snoozes(&list);
            self.version += 1;
        }
    }

    /// When a snoozed dose shows again, if it is snoozed.
    pub fn snoozed_until(&self, med: i64, now: Timestamp) -> Option<Timestamp> {
        if let Some(t) = self.tracks.get(&med) {
            return (t.snoozed && t.next_at > now).then_some(t.next_at);
        }
        // snoozed in another process: this one has not tracked the dose itself
        let (due, until) = *self.snoozes.get(&med)?;
        (until > now && self.status_of(med, now) == Some(Status::Due { due })).then_some(until)
    }

    /// A toast button or a click on a toast.
    pub fn apply(&mut self, a: Action, now: Timestamp, n: &mut dyn Notifier) -> Option<String> {
        match a {
            Action::Taken { med, due } => Some(match self.log(med, Kind::Taken, None, Some(Status::Due { due }), now, n) {
                Ok(l) => l.text,
                Err(e) => e.to_string(),
            }),
            Action::Skip { med, due } => Some(match self.log(med, Kind::Skipped, None, Some(Status::Due { due }), now, n) {
                Ok(l) => l.text,
                Err(e) => e.to_string(),
            }),
            Action::Snooze { med } => {
                self.snooze(med, now, n);
                None
            }
            Action::Open => None,
        }
    }

    fn toast_for(&self, m: &Med, due: Timestamp, repeat: bool, now: Timestamp) -> Toast {
        let when = fmt::when(due, now, &self.tz);
        let title = if repeat { format!("{}, still open since {when}", m.info.name) } else { format!("{}, due {when}", m.info.name) };
        let mut lines = Vec::new();
        if !m.info.dose.trim().is_empty() {
            lines.push(m.info.dose.trim().to_string());
        }
        if !m.info.note.trim().is_empty() {
            lines.push(m.info.note.trim().to_string());
        }
        let d = due.as_second();
        Toast {
            tag: tag(m.id),
            title,
            lines,
            buttons: vec![
                ("Taken".into(), format!("taken:{}:{d}", m.id)),
                (format!("Snooze {} min", self.settings.snooze_minutes.max(1)), format!("snooze:{}", m.id)),
                ("Skip".into(), format!("skip:{}:{d}", m.id)),
            ],
            launch: "open".into(),
        }
    }

    /// Run the reminder rules for `now`. Call it every few seconds; it shows each toast once per repeat.
    pub fn tick(&mut self, now: Timestamp, n: &mut dyn Notifier) {
        let away = self.last_tick.is_none_or(|l| now.as_second() - l.as_second() > AWAY_SECS);
        self.last_tick = Some(now);
        let due: Vec<(Med, Timestamp)> = self
            .meds
            .iter()
            .filter_map(|m| match domain::status(m, &self.events_of(m.id), now, &self.tz) {
                Status::Due { due } => Some((m.clone(), due)),
                _ => None,
            })
            .collect();
        // forget doses that are no longer due (logged elsewhere, schedule edited)
        let still: Vec<i64> = due.iter().map(|(m, _)| m.id).collect();
        let gone: Vec<i64> = self.tracks.keys().copied().filter(|id| !still.contains(id)).collect();
        for id in gone {
            self.tracks.remove(&id);
            n.remove(&tag(id));
        }
        let repeat = i64::from(self.settings.repeat_minutes.max(1)) * 60;
        let mut fresh: Vec<(Med, Timestamp)> = Vec::new();
        for (m, d) in &due {
            match self.tracks.get(&m.id) {
                Some(t) if t.due == *d => {}
                _ => fresh.push((m.clone(), *d)),
            }
        }
        if away && fresh.len() >= 2 {
            // one toast for everything that came due while away, never a flood
            let lines: Vec<String> = fresh.iter().map(|(m, d)| format!("{}, due {}", m.info.name, fmt::when(*d, now, &self.tz))).collect();
            n.show(&Toast {
                tag: "away".into(),
                title: format!("{} reminders came due while the PC was off or asleep", fresh.len()),
                lines,
                buttons: vec![("Open".into(), "open".into())],
                launch: "open".into(),
            });
            for (m, d) in fresh {
                self.tracks.insert(m.id, Track { due: d, shown: 1, next_at: domain::add_secs(now, repeat), snoozed: false });
            }
            self.version += 1;
        } else {
            for (m, d) in fresh {
                // snoozed in the other process before this one showed it
                let t = match self.snoozes.get(&m.id) {
                    Some((due, until)) if *due == d && *until > now => Track { due: d, shown: 0, next_at: *until, snoozed: true },
                    _ => Track { due: d, shown: 0, next_at: now, snoozed: false },
                };
                self.tracks.insert(m.id, t);
            }
        }
        let limit = 1 + self.settings.max_repeats;
        let mut show = Vec::new();
        for (m, d) in &due {
            if let Some(t) = self.tracks.get_mut(&m.id)
                && t.next_at <= now
                && t.shown < limit
            {
                show.push((m.clone(), *d, t.shown > 0));
                t.shown += 1;
                t.next_at = domain::add_secs(now, repeat);
                t.snoozed = false;
            }
        }
        for (m, d, again) in show {
            let toast = self.toast_for(&m, d, again, now);
            n.show(&toast);
            self.version += 1;
        }
    }

    /// One line for the tray tooltip: what is open, else what is next.
    pub fn summary(&self, now: Timestamp) -> String {
        let rows = self.rows(now);
        let open: Vec<&Row> = rows.iter().filter(|r| matches!(r.status, Status::Due { .. })).collect();
        if !open.is_empty() {
            let names: Vec<&str> = open.iter().map(|r| r.med.info.name.as_str()).collect();
            return format!("Open: {}", names.join(", "));
        }
        match rows.iter().find_map(|r| if let Status::Upcoming { due } = r.status { Some((r, due)) } else { None }) {
            Some((r, due)) => format!("Next: {} {}", r.med.info.name, fmt::when(due, now, &self.tz)),
            None => "Nothing scheduled".into(),
        }
    }
}

#[cfg(test)]
pub mod tests;

/// A supply count entered without a time gets the time of saving.
fn stamped(info: &MedInfo, now: Timestamp) -> MedInfo {
    let mut info = info.clone();
    if let Some(s) = &mut info.supply {
        s.at.get_or_insert(now);
    }
    info
}
