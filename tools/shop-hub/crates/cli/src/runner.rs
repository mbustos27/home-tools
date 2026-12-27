//! The check runner behind `shop watch check`, `shop track refresh` and `shop check`.
//!
//! Everything it touches from outside is injected ([`Net`]: the web, the clock and the tracking
//! clients; the random source for schedule jitter), so tests run it against fake stores and a
//! fake clock with no network.
//!
//! Per watched item: **one product read** through [`Polite`] (robots.txt first, 5 s per host,
//! one 429 waited out, a full stop at a bot check). A read is stored with
//! `shop_core::alerts::record_read`; a stop on purpose with `record_stop` (one `CheckStopped`
//! alert a day) and never retried in the run. The next check is scheduled with jitter, and never
//! before a store's remembered "wait until" or bot-check cool-down.

use serde::Serialize;
use shop_core::alerts::{self, record_read, record_stop};
use shop_core::jitter::Rng;
use shop_core::model::{Alert, Ms, ProductSnapshot, ShipStatus, Shipment, TrackingEvent, WatchItem};
use shop_core::valid::{self, MAX_TITLE};
use shop_core::{date, Db, HostStateStore};
use shop_sources::{Clock, Polite, Web};
use shop_track::{TrackError, Trackers};

use crate::adapters::DbHostState;
use crate::ops::{self, title_from_url};
use crate::show;

/// A shipment is looked up again by `shop check` after this many hours (`shop track refresh`
/// does it now).
pub const REFRESH_HOURS: u32 = 6;

/// What the runner reaches outside the database through.
pub struct Net<'a> {
    pub web: &'a dyn Web,
    pub clock: &'a dyn Clock,
    pub trackers: &'a Trackers,
}

impl Net<'_> {
    pub fn now(&self) -> Ms {
        i64::try_from(self.clock.now_ms()).unwrap_or(i64::MAX)
    }
}

/// How one item's check went.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "result", rename_all = "kebab-case")]
pub enum ItemOutcome {
    /// Read and stored.
    Read { snapshot: ProductSnapshot, notes: Vec<String> },
    /// The store (or its robots.txt) said no or slow down. Not retried.
    Stopped { message: String },
    /// Anything else (not found, no product data, a variant name that fits nothing, ...).
    Failed { message: String },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItemCheck {
    pub item_id: i64,
    pub name: String,
    pub outcome: ItemOutcome,
    /// The alert this check raised, when it was new.
    pub alert: Option<Alert>,
    pub next_check_at: Option<Ms>,
}

/// One run over watched items.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct WatchRun {
    pub checks: Vec<ItemCheck>,
    /// Requests sent, robots.txt included.
    pub requests: u32,
    /// What was requested, line by line (URLs and decisions only).
    pub log: Vec<String>,
}

fn item_name(item: &WatchItem) -> String {
    match item.variant.as_deref() {
        Some(v) => format!("{} ({v})", item.title),
        None => item.title.clone(),
    }
}

/// When a stopped or failed item is next checked: its usual schedule, but never before the
/// host's remembered wait or bot-check cool-down ends.
#[cfg(test)]
pub(crate) fn next_after_stop_for_tests(db: &Db, item: &WatchItem, scheduled: Ms) -> Ms {
    next_after_stop(db, item, scheduled)
}

fn next_after_stop(db: &Db, item: &WatchItem, scheduled: Ms) -> Ms {
    // Pauses are kept per site (www. and the bare host share one), as shop_sources stores them.
    let host = shop_sources::site_key_of(&item.url).unwrap_or_else(|| item.store_host.clone());
    let Ok(h) = db.load_host_state(&host) else { return scheduled };
    [Some(scheduled), h.blocked_until_ms, h.retry_not_before_ms].into_iter().flatten().max().unwrap_or(scheduled)
}

/// A product title from a store as a watch item's name: tabs, newlines and other control
/// characters become spaces, runs of spaces one, and it is cut to [`MAX_TITLE`] (as core cleans
/// a pinned variant name).
fn store_title(raw: &str) -> String {
    let words: Vec<&str> = raw.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect();
    valid::shorten(&words.join(" "), MAX_TITLE)
}

fn rename_item(db: &Db, id: i64, title: &str) -> Result<WatchItem, String> {
    let mut item = db.watch_item(id).map_err(|e| e.to_string())?;
    item.title = title.to_string();
    db.update_watch_item(&item).map_err(|e| e.to_string())?;
    Ok(item)
}

/// Checks `items`, one product read each, in order. Errors only when the database fails.
pub fn check_items(db: &Db, net: &Net, items: &[WatchItem], rng: &mut dyn Rng) -> Result<WatchRun, String> {
    let hosts = DbHostState::new(db);
    let mut polite = Polite::new(net.web, net.clock, &hosts);
    let mut run = WatchRun::default();
    for item in items {
        // The currency of the item's latest price point: Shopify's product data doesn't name one.
        let currency = db.latest_price_point(item.id).map_err(|e| e.to_string())?.map(|p| p.currency);
        let result = polite.read_product_full(&item.url, item.variant.as_deref(), Some(item.kind), currency.as_deref(), Some(&shop_sources::DbCurrencyProbes::new(db, item.id)));
        let now = net.now();
        let scheduled_from = |db: &Db, rng: &mut dyn Rng| db.schedule_next_check(item.id, now, rng).map_err(|e| e.to_string());
        let check = match result {
            Ok(read) => {
                let recorded = record_read(db, item.id, &read.snapshot).map_err(|e| e.to_string())?;
                let mut named = item.clone();
                let mut notes = read.notes;
                // The store's own title replaces the stand-in made from the link. Saving it is
                // not part of the check: a title that can't be saved leaves the stand-in, never
                // stops the run, and the item is still scheduled.
                let title = store_title(&read.snapshot.title);
                if item.title == title_from_url(&item.url) && !title.is_empty() {
                    match rename_item(db, item.id, &title) {
                        Ok(renamed) => named = renamed,
                        Err(e) => notes.push(format!("The store's title was not saved ({e}); the item keeps its name.")),
                    }
                }
                let next = scheduled_from(db, rng)?;
                ItemCheck {
                    item_id: item.id,
                    name: item_name(&named),
                    outcome: ItemOutcome::Read { snapshot: read.snapshot, notes },
                    alert: recorded.alert,
                    next_check_at: Some(next),
                }
            }
            Err(stop) => {
                let message = stop.to_string();
                let (outcome, alert) = if stop.is_check_stopped() {
                    let alert = record_stop(db, item.id, &message, now).map_err(|e| e.to_string())?;
                    (ItemOutcome::Stopped { message }, alert)
                } else {
                    (ItemOutcome::Failed { message }, None)
                };
                let next = next_after_stop(db, item, scheduled_from(db, rng)?);
                db.set_next_check_at(item.id, Some(next)).map_err(|e| e.to_string())?;
                ItemCheck { item_id: item.id, name: item_name(item), outcome, alert, next_check_at: Some(next) }
            }
        };
        run.checks.push(check);
    }
    run.requests = polite.requests;
    run.log = std::mem::take(&mut polite.log);
    Ok(run)
}

// ---------------------------------------------------------------------------------------------
// Tracking
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "result", rename_all = "kebab-case")]
pub enum TrackOutcome {
    /// The service answered; the shipment was saved.
    Updated { status: ShipStatus, carrier_says: String, events_added: usize },
    /// No key for this carrier: only its public page shows the status. Nothing was sent.
    LinkOnly { link: String, reason: String },
    /// Not looked up in this run (and why).
    Skipped { why: String },
    Failed { message: String },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShipmentCheck {
    pub tracking_no: String,
    pub carrier: String,
    pub outcome: TrackOutcome,
    pub alerts: Vec<Alert>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TrackRun {
    pub checks: Vec<ShipmentCheck>,
    /// Shipments delivered or returned, so not looked up.
    pub finished: usize,
    /// Shipments looked up within the last [`REFRESH_HOURS`] hours, so not looked up again.
    pub recent: usize,
}

fn status_words(s: ShipStatus) -> String {
    let w = show::status(s);
    let mut c = w.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// Events the database accepts (an event without words gets its status as words).
fn storable(events: Vec<TrackingEvent>) -> Vec<TrackingEvent> {
    events
        .into_iter()
        .filter(|e| e.at >= 0)
        .map(|mut e| {
            if e.description.trim().is_empty() {
                e.description = status_words(e.status);
            }
            e.description = valid::shorten(e.description.trim(), valid::MAX_NOTE);
            e.location = e.location.map(|l| valid::shorten(l.trim(), valid::MAX_NAME)).filter(|l| !l.is_empty());
            e
        })
        .filter(|e| valid::tracking_event(e).is_ok())
        .collect()
}

/// Looks up shipments with the tracking clients the user has keys for. `only` picks one number
/// (looked up whatever its status); otherwise every shipment not yet delivered or returned, and,
/// unless `force`, not looked up in the last [`REFRESH_HOURS`] hours. Without a key nothing is
/// sent: the shipment keeps its carrier link.
pub fn refresh_shipments(db: &Db, trackers: &Trackers, now: Ms, force: bool, only: Option<&str>) -> Result<TrackRun, String> {
    let mut run = TrackRun::default();
    // A number as typed is found by the form packages are stored in (the carrier's own, however
    // it is grouped), or exactly as stored.
    let wanted: Option<[String; 2]> = match only {
        Some(n) => {
            let typed = valid::tracking_no("number", n).map_err(|e| e.message().to_string())?;
            Some([ops::stored_number(n, ops::detect_written(n).as_ref()), typed])
        }
        None => None,
    };
    let is_wanted = |s: &Shipment| wanted.as_ref().is_none_or(|w| w.contains(&s.tracking_no));
    let shipments = db.list_shipments().map_err(|e| e.to_string())?;
    if let Some([_, typed]) = &wanted {
        if !shipments.iter().any(is_wanted) {
            return Err(format!("{typed} is not tracked; add it with: shop track add {typed}"));
        }
    }
    let mut slowed: Vec<&'static str> = Vec::new();
    for s in shipments.into_iter().rev() {
        if !is_wanted(&s) {
            continue;
        }
        if wanted.is_none() {
            if matches!(s.status, ShipStatus::Delivered | ShipStatus::ReturnToSender) {
                run.finished += 1;
                continue;
            }
            if !force && s.last_checked_at.is_some_and(|t| now - t < date::hours_ms(REFRESH_HOURS)) {
                run.recent += 1;
                continue;
            }
        }
        let carrier = alerts::carrier_name(&s.carrier);
        let check = |outcome: TrackOutcome, alerts: Vec<Alert>| ShipmentCheck { tracking_no: s.tracking_no.clone(), carrier: carrier.clone(), outcome, alerts };
        let from = shop_track::CarrierFrom::stored(&s.carrier, &s.tracking_no);
        let Some(tracker) = trackers.pick(&s.carrier, &s.tracking_no, from) else {
            let reason = trackers.link_only_reason(&s.carrier, &s.tracking_no, from);
            run.checks.push(check(TrackOutcome::LinkOnly { link: s.link.clone(), reason }, Vec::new()));
            continue;
        };
        if slowed.contains(&tracker.name()) {
            run.checks.push(check(TrackOutcome::Skipped { why: format!("{} asked to slow down earlier in this run", tracker.name()) }, Vec::new()));
            continue;
        }
        let number = shop_track::detect_best(&s.tracking_no).filter(|m| m.carrier == s.carrier).map(|m| m.normalized).unwrap_or_else(|| s.tracking_no.clone());
        match tracker.track(&s.carrier, &number) {
            Ok(r) => {
                let delivered = r.status == ShipStatus::Delivered;
                let updated = Shipment {
                    status: r.status,
                    eta: r.eta.clone().filter(|d| date::is_valid(d)).or(s.eta.clone()),
                    delivered_on: if delivered { r.delivered_on.clone().filter(|d| date::is_valid(d)).or(s.delivered_on.clone()) } else { s.delivered_on.clone() },
                    last_event: Some(valid::shorten(r.carrier_says.trim(), MAX_TITLE)).filter(|e| !e.is_empty()).or(s.last_event.clone()),
                    last_checked_at: Some(now),
                    ..s.clone()
                };
                let recorded = alerts::record_shipment(db, &updated, now).map_err(|e| e.to_string())?;
                let added = db.add_tracking_events(recorded.saved.id(), &storable(r.events)).map_err(|e| e.to_string())?;
                run.checks.push(check(TrackOutcome::Updated { status: r.status, carrier_says: r.carrier_says, events_added: added }, recorded.alerts));
            }
            Err(TrackError::LinkOnly { url, reason }) => {
                run.checks.push(check(TrackOutcome::LinkOnly { link: url.unwrap_or_else(|| s.link.clone()), reason }, Vec::new()));
            }
            Err(e) => {
                if matches!(e, TrackError::RateLimited { .. } | TrackError::Quota { .. }) {
                    slowed.push(tracker.name());
                }
                // Not asked again before the next refresh time.
                let marked = Shipment { last_checked_at: Some(now), ..s.clone() };
                db.save_shipment(&marked).map_err(|e| e.to_string())?;
                run.checks.push(check(TrackOutcome::Failed { message: e.to_string() }, Vec::new()));
            }
        }
    }
    Ok(run)
}

// ---------------------------------------------------------------------------------------------
// Everything due
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CheckReport {
    pub today: String,
    pub watch: WatchRun,
    pub tracking: TrackRun,
    /// Deadline reminders raised now.
    pub reminders: Vec<Alert>,
    /// Every alert this run raised, in order.
    pub new_alerts: Vec<Alert>,
}

/// `shop check`: due watch items, shipments due a lookup (where keys exist), deadline
/// reminders. Toasts are the caller's.
pub fn run_check(db: &Db, net: &Net, rng: &mut dyn Rng) -> Result<CheckReport, String> {
    let now = net.now();
    let due = db.due_watch_items(now).map_err(|e| e.to_string())?;
    let watch = check_items(db, net, &due, rng)?;
    let now = net.now();
    let tracking = refresh_shipments(db, net.trackers, now, false, None)?;
    let today = show::local_day(now);
    let reminders = alerts::remind_deadlines(db, &today, now).map_err(|e| e.to_string())?;
    let mut new_alerts: Vec<Alert> = watch.checks.iter().filter_map(|c| c.alert.clone()).collect();
    new_alerts.extend(tracking.checks.iter().flat_map(|c| c.alerts.iter().cloned()));
    new_alerts.extend(reminders.iter().cloned());
    Ok(CheckReport { today, watch, tracking, reminders, new_alerts })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Review 2, #10: a store's title is cleaned and capped before it becomes an item's name.
    #[test]
    fn store_titles_lose_control_characters_and_are_capped() {
        assert_eq!(store_title("  Kestrel\tSolid\nLamp\u{7}\r\n"), "Kestrel Solid Lamp");
        assert_eq!(store_title("\u{0}\t\n"), "");
        let long = store_title(&"x".repeat(MAX_TITLE + 50));
        assert_eq!(long.chars().count(), MAX_TITLE);
        assert!(long.ends_with('…'));
        assert!(valid::text("title", &store_title("a\u{1b}[31mb\u{85}c"), MAX_TITLE).is_ok());
    }
}
