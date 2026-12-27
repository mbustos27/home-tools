//! When something becomes an alert. Every rule gives [`Alert`]s with a dedupe key, and storing
//! goes through [`Db::add_alert`], so the same key never alerts twice ("notify once per
//! crossing / per threshold", never daily repeats).
//!
//! Price rules, one alert per read at most, in this priority:
//! 1. **Below target**: at or below the user's target and not out of stock, when the previous
//!    priced read was not (once per crossing).
//! 2. **Back in stock**: in stock after the last read that said out of stock (when the item asks
//!    for restock alerts).
//! 3. **Real drop**: at least [`REAL_DROP_MIN_PCT`]% and [`REAL_DROP_MIN_CENTS`] below the
//!    previous priced read. The store's "was" price is never used: stores inflate it. Once per
//!    episode (the read it dropped from), so a repeated sale alerts again.
//!
//! Rules 1 and 3 compare money: they stay silent when the read's currency is not stated
//! ([`CURRENCY_NOT_STATED`]) or differs from the previous priced read's.
//!
//! Shipments alert once on delivery and once per new problem; deadlines remind
//! [`REMINDER_DAYS`] days before (each threshold once); a check that stopped on purpose (bot
//! check, robots.txt, 429) alerts once a day per item and tells the user to open the page in
//! their own browser.

use crate::date::{self, Ymd};
use crate::db::{Db, Upsert};
use crate::deadlines;
use crate::error::Result;
use crate::model::{
    Alert, AlertKind, Carrier, Cents, Deadline, DeadlineKind, Ms, PricePoint, ProductSnapshot, ShipStatus, Shipment,
    WatchItem, CURRENCY_NOT_STATED,
};
use crate::money::format_cents;
use crate::valid::{self, MAX_NAME, MAX_NOTE, MAX_TITLE};

/// A real drop is at least this many percent of the previous price...
pub const REAL_DROP_MIN_PCT: i64 = 5;
/// ...and at least this many cents.
pub const REAL_DROP_MIN_CENTS: Cents = 100;
/// Days before a deadline when a reminder goes out (each one once).
pub const REMINDER_DAYS: [i64; 2] = [7, 2];
/// How many earlier reads the price rules look back over.
pub const HISTORY_FOR_RULES: usize = 30;

/// Text safe for an alert: control characters and runs of spaces become one space, then cut.
fn clean(s: &str, max: usize) -> String {
    let joined = s.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    valid::shorten(&joined, max)
}

fn local_day(ms: Ms) -> String {
    date::local_date_of(ms).or_else(|_| date::utc_date_of(ms)).map(|d| d.to_string()).unwrap_or_else(|_| "unknown-day".into())
}

fn pretty_day(ms: Ms) -> String {
    date::local_date_of(ms).map(Ymd::pretty).unwrap_or_else(|_| "an unknown day".into())
}

fn make(kind: AlertKind, at: Ms, key: String, title: &str, body: &str, url: Option<&str>) -> Alert {
    Alert {
        id: 0,
        kind,
        at,
        title: clean(title, MAX_TITLE),
        body: clean(body, MAX_NOTE),
        key: clean(&key, MAX_TITLE),
        url: url.filter(|u| valid::https_url("url", u).is_ok()).map(str::to_string),
        seen: false,
    }
}

/// `Title (Variant)`.
fn item_name(item: &WatchItem) -> String {
    let title = if item.title.trim().is_empty() { item.url.as_str() } else { item.title.trim() };
    match item.variant.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => format!("{title} ({v})"),
        None => title.to_string(),
    }
}

fn eligible(p: &PricePoint, target: Cents) -> bool {
    p.price_cents.is_some_and(|c| c <= target) && p.in_stock != Some(false)
}

/// The smallest drop that counts as real from `old`: 5% (rounded up) and at least $1.00.
pub fn real_drop_threshold(old: Cents) -> Cents {
    let pct = (i128::from(old.max(0)) * i128::from(REAL_DROP_MIN_PCT) + 99) / 100;
    Cents::try_from(pct).unwrap_or(Cents::MAX).max(REAL_DROP_MIN_CENTS)
}

/// True when the read states its currency (anything but ISO 4217 `XXX`).
fn currency_stated(p: &PricePoint) -> bool {
    !p.currency.trim().eq_ignore_ascii_case(CURRENCY_NOT_STATED)
}

/// The alert (if any) a new read of `item` raises, given the earlier reads (oldest first).
///
/// The target and drop rules compare money, so they need the new read's currency stated and the
/// same as the previous priced read's (reads without a stated currency are skipped over, never
/// compared). Otherwise they raise nothing: no alert beats a wrong one.
pub fn price_alert(item: &WatchItem, before: &[PricePoint], new: &PricePoint) -> Option<Alert> {
    let name = item_name(item);
    let cur = new.currency.as_str();
    let prev = before.iter().rev().find(|p| p.price_cents.is_some() && currency_stated(p));
    let comparable = currency_stated(new) && prev.is_none_or(|p| p.currency.eq_ignore_ascii_case(cur));
    let last_stock = before.iter().rev().find_map(|p| p.in_stock);
    let restocked = last_stock == Some(false) && new.in_stock == Some(true);
    let when = pretty_day(new.at);
    let was = prev
        .filter(|_| comparable)
        .and_then(|p| p.price_cents)
        .map(|c| format!(" It was {} on the last read.", format_cents(c, cur)))
        .unwrap_or_default();

    if let (true, Some(target), Some(price)) = (comparable, item.target_cents, new.price_cents) {
        let before_ok = prev.is_some_and(|p| eligible(p, target));
        if eligible(new, target) && !before_ok {
            return Some(make(
                AlertKind::BelowTarget,
                new.at,
                format!("below-target:{}:{}", item.id, new.at),
                &format!("{name}: {}, at or below your {} target", format_cents(price, cur), format_cents(target, cur)),
                &format!(
                    "{} {} on {when}{}.{was}",
                    item.store_host,
                    if restocked { "has it back in stock" } else { "shows this price" },
                    if restocked { format!(" at {}", format_cents(price, cur)) } else { String::new() },
                ),
                Some(&item.url),
            ));
        }
    }

    if restocked && item.alert_on_restock {
        let at_price = new.price_cents.map(|c| format!(" at {}", format_cents(c, cur))).unwrap_or_default();
        return Some(make(
            AlertKind::BackInStock,
            new.at,
            format!("back-in-stock:{}:{}", item.id, new.at),
            &format!("{name} is back in stock"),
            &format!("{} shows it in stock{at_price} on {when}.", item.store_host),
            Some(&item.url),
        ));
    }

    let (true, Some(prev), Some(now_c)) = (comparable, prev, new.price_cents) else {
        return None;
    };
    let old = prev.price_cents?;
    let drop = old - now_c;
    if old <= 0 || new.in_stock == Some(false) || drop < real_drop_threshold(old) {
        return None;
    }
    let pct = i128::from(drop) * 100 / i128::from(old);
    Some(make(
        AlertKind::PriceDrop,
        new.at,
        // The read it dropped from marks the episode: the same $50 to $40 sale after the price
        // went back up is news again, while the same read recorded twice still alerts once.
        format!("price-drop:{}:{}:{old}:{now_c}", item.id, prev.at),
        &format!("{name} dropped to {}", format_cents(now_c, cur)),
        &format!(
            "{} on the last read, {} at {} on {when} ({pct}% less). The store's \"was\" price is not used.",
            format_cents(old, cur),
            format_cents(now_c, cur),
            item.store_host
        ),
        Some(&item.url),
    ))
}

/// The alert for a check that stopped on purpose (bot check, robots.txt, a second 429, ...).
/// `why` says what the store answered. Once per item per day.
pub fn check_stopped(item: &WatchItem, why: &str, now: Ms) -> Alert {
    make(
        AlertKind::CheckStopped,
        now,
        format!("check-stopped:{}:{}", item.id, local_day(now)),
        &format!("Checks paused for {}", item_name(item)),
        &format!(
            "{} shop-hub will not try to get around this. To see the price, open the page in your own browser.",
            why.trim()
        ),
        Some(&item.url),
    )
}

/// How a carrier is written for people.
pub fn carrier_name(c: &Carrier) -> String {
    match c {
        Carrier::Ups => "UPS".into(),
        Carrier::Usps => "USPS".into(),
        Carrier::Fedex => "FedEx".into(),
        Carrier::Dhl => "DHL".into(),
        Carrier::AmazonLogistics => "Amazon Logistics".into(),
        Carrier::Ontrac => "OnTrac".into(),
        Carrier::Other(n) => n.clone(),
    }
}

/// The alerts a shipment update raises: delivered (once per package) and a new problem
/// (exception or return to sender; once per status and event per day).
pub fn shipment_alerts(before: Option<&Shipment>, after: &Shipment, now: Ms) -> Vec<Alert> {
    let mut out = Vec::new();
    let name = format!("{} {}", carrier_name(&after.carrier), after.tracking_no);
    let link = Some(after.link.as_str()).filter(|l| !l.is_empty());
    let became = |s: ShipStatus| after.status == s && before.is_none_or(|b| b.status != s);

    if became(ShipStatus::Delivered) {
        let on = after.delivered_on.as_deref().map(date::pretty).unwrap_or_else(|| pretty_day(now));
        let clock = if after.order_key.is_some() { " The return clock for this order starts from this date." } else { "" };
        out.push(make(
            AlertKind::Delivered,
            now,
            format!("delivered:{}", after.tracking_no),
            &format!("Delivered: {name}"),
            &format!("Delivered on {on}.{clock}"),
            link,
        ));
    }

    let problem = matches!(after.status, ShipStatus::Exception | ShipStatus::ReturnToSender);
    let is_new = before.is_none_or(|b| b.status != after.status || b.last_event != after.last_event);
    if problem && is_new {
        let (title, status) = match after.status {
            ShipStatus::ReturnToSender => (format!("Going back to the sender: {name}"), "return-to-sender"),
            _ => (format!("Problem with {name}"), "exception"),
        };
        let event = match after.last_event.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
            Some(e) if e.ends_with(['.', '!', '?']) => e.to_string(),
            Some(e) => format!("{e}."),
            None => "The carrier reports a problem.".to_string(),
        };
        out.push(make(
            AlertKind::ShipmentProblem,
            now,
            format!("shipment-problem:{}:{status}:{}", after.tracking_no, local_day(now)),
            &title,
            &format!("{event} Check the carrier's page for what to do."),
            link,
        ));
    }
    out
}

fn kind_label(k: DeadlineKind) -> &'static str {
    match k {
        DeadlineKind::Return => "Return window",
        DeadlineKind::Warranty => "Warranty",
        DeadlineKind::PriceAdjust => "Price adjustment window",
        DeadlineKind::Custom => "Deadline",
    }
}

/// Reminders for open, stored deadlines: one at 7 days and one at 2 days before (only the
/// nearest threshold already reached, so a late first look never sends both). Passed deadlines
/// get none.
pub fn deadline_alerts(deadlines: &[Deadline], today: &str, now: Ms) -> Result<Vec<Alert>> {
    let mut out = Vec::new();
    for d in deadlines.iter().filter(|d| !d.done) {
        let left = date::days_between(today, &d.due_on)?;
        let Some(threshold) = REMINDER_DAYS.iter().copied().filter(|t| left >= 0 && left <= *t).min() else {
            continue;
        };
        let when = match left {
            0 => "closes today".to_string(),
            1 => "closes tomorrow".to_string(),
            n => format!("closes in {n} days"),
        };
        let estimate = if d.estimated {
            " This date is an estimate from the order date or the store's holiday return dates; it can move once the delivery date is known."
        } else {
            ""
        };
        out.push(make(
            AlertKind::DeadlineSoon,
            now,
            format!("deadline:{}:{}:{threshold}", d.id, d.due_on),
            &format!("{} {when}: {}", kind_label(d.kind), d.what),
            &format!("Due {}.{estimate}", date::pretty(&d.due_on)),
            None,
        ));
    }
    Ok(out)
}

/// Stores alerts, skipping keys that alerted before. Returns the new ones, with their ids.
pub fn save_new(db: &Db, alerts: Vec<Alert>) -> Result<Vec<Alert>> {
    db.atomic(|db| {
        let mut out = Vec::new();
        for a in alerts {
            if let Some(id) = db.add_alert(&a)? {
                out.push(Alert { id, ..a });
            }
        }
        Ok(out)
    })
}

/// What [`record_read`] stored.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadRecorded {
    pub point: PricePoint,
    /// The alert this read raised, if it was new.
    pub alert: Option<Alert>,
}

/// Stores a product read for a watch item and any alert it raises, all or nothing.
///
/// An item without a variant follows whichever option the read picked (e.g. the first in
/// stock). The first read that names its variant pins it into [`WatchItem::variant`], so later
/// reads follow the same variant and one history never mixes a sold-out variant with a cheaper
/// one.
pub fn record_read(db: &Db, item_id: i64, snap: &ProductSnapshot) -> Result<ReadRecorded> {
    db.atomic(|db| {
        let mut item = db.watch_item(item_id)?;
        let before = db.price_history_tail(item_id, HISTORY_FOR_RULES)?;
        let point = db.add_snapshot(item_id, snap)?;
        if item.variant.is_none() {
            let named = snap.variant.as_deref().map(|v| clean(v, MAX_NAME)).filter(|v| !v.is_empty());
            if let Some(v) = named {
                if db.pin_watch_variant(item_id, &v)? {
                    item.variant = Some(v);
                }
            }
        }
        let alert = match price_alert(&item, &before, &point) {
            Some(a) => save_new(db, vec![a])?.pop(),
            None => None,
        };
        Ok(ReadRecorded { point, alert })
    })
}

/// Stores the "checks paused" alert for an item (once a day). Returns it when new.
pub fn record_stop(db: &Db, item_id: i64, why: &str, now: Ms) -> Result<Option<Alert>> {
    let item = db.watch_item(item_id)?;
    Ok(save_new(db, vec![check_stopped(&item, why, now)])?.pop())
}

/// What [`record_shipment`] did.
#[derive(Debug, Clone, PartialEq)]
pub struct ShipmentRecorded {
    pub saved: Upsert,
    /// New alerts (delivered, problem).
    pub alerts: Vec<Alert>,
    /// True when a delivery moved the order's return deadline.
    pub deadlines_changed: bool,
}

/// Saves a shipment update, raises its alerts and, when it was just delivered, recomputes the
/// order's deadlines (the return clock starts at delivery). All or nothing.
pub fn record_shipment(db: &Db, s: &Shipment, now: Ms) -> Result<ShipmentRecorded> {
    db.atomic(|db| {
        let before = db.shipment_by_tracking(&s.tracking_no)?;
        let saved = db.save_shipment(s)?;
        let alerts = save_new(db, shipment_alerts(before.as_ref(), s, now))?;
        let mut deadlines_changed = false;
        if let Some(key) = s.order_key.as_deref() {
            let delivery_news = s.status == ShipStatus::Delivered
                && before.as_ref().is_none_or(|b| b.delivered_on != s.delivered_on || b.order_key != s.order_key);
            if delivery_news && db.order_by_key(key)?.is_some() {
                deadlines_changed = deadlines::refresh_for_order(db, key)?.changed > 0;
            }
        }
        Ok(ShipmentRecorded { saved, alerts, deadlines_changed })
    })
}

/// Stores the deadline reminders due `today`. Returns the new ones.
pub fn remind_deadlines(db: &Db, today: &str, now: Ms) -> Result<Vec<Alert>> {
    let horizon = REMINDER_DAYS.iter().copied().max().unwrap_or(0);
    let open = db.open_deadlines_between(today, &date::add_days(today, horizon)?)?;
    save_new(db, deadline_alerts(&open, today, now)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support;
    use crate::model::ReadSource;

    const T0: Ms = 1_794_916_800_000; // 2026-11-17T12:00Z

    fn item() -> WatchItem {
        WatchItem { id: 7, ..test_support::watch_item("https://example-store.com/products/lamp") } // target $45.00
    }

    fn pt(at: Ms, price: Option<Cents>, in_stock: Option<bool>) -> PricePoint {
        PricePoint { item_id: 7, at, price_cents: price, compare_at_cents: None, currency: "USD".into(), in_stock, source: ReadSource::ShopifyProductJs }
    }

    #[test]
    fn below_target_fires_once_per_crossing() {
        let it = item();
        let first = price_alert(&it, &[], &pt(T0, Some(4326), Some(true))).unwrap();
        assert_eq!(first.kind, AlertKind::BelowTarget);
        assert_eq!(first.title, "Sample Lamp 4-piece (Matte Black): $43.26, at or below your $45.00 target");
        assert_eq!(first.url.as_deref(), Some("https://example-store.com/products/lamp"));
        assert!(valid::alert(&first).is_ok());

        // Still below: nothing new (no daily repeats), not even a "drop".
        let hist = vec![pt(T0, Some(4326), Some(true))];
        assert_eq!(price_alert(&it, &hist, &pt(T0 + 1, Some(4300), Some(true))), None);
        // Up above the target, then back down: a new crossing.
        let hist = vec![pt(T0, Some(4326), Some(true)), pt(T0 + 1, Some(5089), Some(true))];
        let again = price_alert(&it, &hist, &pt(T0 + 2, Some(4500), Some(true))).unwrap();
        assert_eq!(again.kind, AlertKind::BelowTarget);
        assert_ne!(again.key, first.key);
        assert!(again.body.contains("It was $50.89 on the last read."), "{}", again.body);
    }

    #[test]
    fn out_of_stock_never_counts_as_below_target() {
        let it = item();
        assert_eq!(price_alert(&it, &[], &pt(T0, Some(4000), Some(false))), None);
        // It comes back in stock below target: one alert (below target), saying so.
        let hist = vec![pt(T0, Some(4000), Some(false))];
        let a = price_alert(&it, &hist, &pt(T0 + 1, Some(4000), Some(true))).unwrap();
        assert_eq!(a.kind, AlertKind::BelowTarget);
        assert!(a.body.contains("back in stock"), "{}", a.body);
    }

    #[test]
    fn back_in_stock_and_real_drops() {
        let mut it = item();
        it.target_cents = None;
        let hist = vec![pt(T0, Some(5089), Some(false)), pt(T0 + 1, None, None)];
        let a = price_alert(&it, &hist, &pt(T0 + 2, Some(5089), Some(true))).unwrap();
        assert_eq!(a.kind, AlertKind::BackInStock);
        assert!(a.body.contains("in stock at $50.89"), "{}", a.body);
        it.alert_on_restock = false;
        assert_eq!(price_alert(&it, &hist, &pt(T0 + 2, Some(5089), Some(true))), None);

        let hist = vec![pt(T0, Some(5000), Some(true))];
        // $2.49 off $50.00 is under 5%: not a real drop.
        assert_eq!(price_alert(&it, &hist, &pt(T0 + 1, Some(4751), Some(true))), None);
        let d = price_alert(&it, &hist, &pt(T0 + 1, Some(4750), Some(true))).unwrap();
        assert_eq!(d.kind, AlertKind::PriceDrop);
        assert_eq!(d.key, format!("price-drop:7:{T0}:5000:4750"), "the episode is the read it dropped from");
        assert!(d.body.contains("(5% less)") && d.body.contains("\"was\" price is not used"), "{}", d.body);
        // Cheap items need a whole dollar.
        let hist = vec![pt(T0, Some(900), Some(true))];
        assert_eq!(price_alert(&it, &hist, &pt(T0 + 1, Some(801), Some(true))), None);
        assert!(price_alert(&it, &hist, &pt(T0 + 1, Some(800), Some(true))).is_some());
        // Another currency, an unpriced read, or out of stock: no drop.
        let mut eur = pt(T0 + 1, Some(100), Some(true));
        eur.currency = "EUR".into();
        assert_eq!(price_alert(&it, &hist, &eur), None);
        assert_eq!(price_alert(&it, &hist, &pt(T0 + 1, None, Some(true))), None);
        assert_eq!(price_alert(&it, &hist, &pt(T0 + 1, Some(100), Some(false))), None);
        // The comparison skips unpriced reads to the last real price.
        let hist = vec![pt(T0, Some(5000), Some(true)), pt(T0 + 1, None, Some(true))];
        assert!(price_alert(&it, &hist, &pt(T0 + 2, Some(4000), Some(true))).is_some());
        assert_eq!(real_drop_threshold(5000), 250);
        assert_eq!(real_drop_threshold(5001), 251);
        assert_eq!(real_drop_threshold(0), 100);
    }

    fn in_currency(mut p: PricePoint, currency: &str) -> PricePoint {
        p.currency = currency.into();
        p
    }

    #[test]
    fn a_changed_or_unstated_currency_raises_no_price_alert() {
        let it = item(); // target $45.00
        let usd_50 = vec![pt(T0, Some(5000), Some(true))];
        // 43.00 CAD after $50.00 USD: neither "below your $45.00 target" nor a 14% drop.
        let cad = in_currency(pt(T0 + 1, Some(4300), Some(true)), "CAD");
        assert_eq!(price_alert(&it, &usd_50, &cad), None);
        // The page did not state its currency (ISO 4217 XXX): not comparable with anything.
        let xxx = in_currency(pt(T0 + 1, Some(4000), Some(true)), CURRENCY_NOT_STATED);
        assert_eq!(price_alert(&it, &usd_50, &xxx), None);
        assert_eq!(price_alert(&it, &[], &xxx), None, "a first read without a currency is not below a target");
        let mut no_target = item();
        no_target.target_cents = None;
        let xxx_50 = vec![in_currency(pt(T0, Some(5000), Some(true)), "XXX")];
        assert_eq!(price_alert(&no_target, &xxx_50, &xxx), None, "two unstated currencies are not a drop");
        // A stated read after an unstated one compares with the last stated price.
        let hist = vec![pt(T0, Some(5000), Some(true)), in_currency(pt(T0 + 1, Some(4000), Some(true)), "XXX")];
        let back = price_alert(&it, &hist, &pt(T0 + 2, Some(4000), Some(true))).unwrap();
        assert_eq!(back.kind, AlertKind::BelowTarget);
        assert!(back.body.contains("It was $50.00 on the last read."), "{}", back.body);
        let drop = price_alert(&no_target, &hist, &pt(T0 + 2, Some(4000), Some(true))).unwrap();
        assert_eq!(drop.kind, AlertKind::PriceDrop);
        assert!(drop.title.ends_with("dropped to $40.00"), "{}", drop.title);
        // CAD then CAD again is comparable: the currency is the same as the previous read's.
        let cad_hist = vec![cad.clone()];
        let cad_drop = price_alert(&no_target, &cad_hist, &in_currency(pt(T0 + 2, Some(3800), Some(true)), "cad")).unwrap();
        assert_eq!(cad_drop.kind, AlertKind::PriceDrop);
        // Back in stock is about stock, not money: it still alerts, and says the currency is unknown.
        let gone = vec![in_currency(pt(T0, Some(5000), Some(false)), "XXX")];
        let restock = price_alert(&no_target, &gone, &in_currency(pt(T0 + 1, Some(5000), Some(true)), "XXX")).unwrap();
        assert_eq!(restock.kind, AlertKind::BackInStock);
        assert!(restock.body.contains("50.00 (currency not stated)"), "{}", restock.body);
    }

    #[test]
    fn the_same_sale_in_a_later_episode_alerts_again() {
        let mut it = item();
        it.target_cents = None;
        let first = price_alert(&it, &[pt(T0, Some(5000), Some(true))], &pt(T0 + 1, Some(4000), Some(true))).unwrap();
        let hist = vec![
            pt(T0, Some(5000), Some(true)),
            pt(T0 + 1, Some(4000), Some(true)),
            pt(T0 + 2, Some(5000), Some(true)),
        ];
        let second = price_alert(&it, &hist, &pt(T0 + 3, Some(4000), Some(true))).unwrap();
        assert_eq!(second.kind, AlertKind::PriceDrop);
        assert_ne!(first.key, second.key, "$50 to $40 again after going back up is a new sale");

        // Through the database: both sales are stored, and the same read twice still alerts once.
        let db = Db::open_in_memory().unwrap();
        let mut w = test_support::watch_item("https://example-store.com/products/lamp");
        w.target_cents = None;
        let id = db.add_watch_item(&w).unwrap();
        let snap = |at: Ms, price: Cents| ProductSnapshot {
            title: "Sample Lamp".into(),
            variant: Some("Matte Black".into()),
            price_cents: Some(price),
            compare_at_cents: None,
            currency: "USD".into(),
            in_stock: Some(true),
            image_url: None,
            url: "https://example-store.com/products/lamp".into(),
            source: ReadSource::ShopifyProductJs,
            read_at: at,
        };
        let kinds: Vec<Option<AlertKind>> = [5000, 4000, 5000, 4000]
            .iter()
            .enumerate()
            .map(|(i, &c)| record_read(&db, id, &snap(T0 + i as Ms, c)).unwrap().alert.map(|a| a.kind))
            .collect();
        assert_eq!(kinds, vec![None, Some(AlertKind::PriceDrop), None, Some(AlertKind::PriceDrop)]);
        assert_eq!(db.list_alerts(false).unwrap().len(), 2);
    }

    #[test]
    fn a_watch_without_a_variant_pins_the_variant_its_first_read_followed() {
        let db = Db::open_in_memory().unwrap();
        let mut w = test_support::watch_item("https://example-store.com/products/lamp");
        w.variant = None;
        w.target_cents = None;
        let id = db.add_watch_item(&w).unwrap();
        let snap = |at: Ms, variant: Option<&str>, price: Cents, in_stock: bool| ProductSnapshot {
            title: "Sample Lamp".into(),
            variant: variant.map(str::to_string),
            price_cents: Some(price),
            compare_at_cents: None,
            currency: "USD".into(),
            in_stock: Some(in_stock),
            image_url: None,
            url: "https://example-store.com/products/lamp".into(),
            source: ReadSource::ShopifyProductJs,
            read_at: at,
        };
        // A blank variant name pins nothing.
        record_read(&db, id, &snap(T0 - 1, Some("  "), 5000, true)).unwrap();
        assert_eq!(db.watch_item(id).unwrap().variant, None);
        // The store has A ($50.00, in stock) and B ($40.00); the first read followed A.
        let r1 = record_read(&db, id, &snap(T0, Some("Matte Black"), 5000, true)).unwrap();
        assert_eq!(r1.alert, None);
        assert_eq!(db.watch_item(id).unwrap().variant.as_deref(), Some("Matte Black"), "later reads follow the same variant");
        // A sells out. The next read follows A (out of stock), not the cheaper B: no "drop".
        let r2 = record_read(&db, id, &snap(T0 + 1, Some("Matte Black"), 5000, false)).unwrap();
        assert_eq!(r2.alert, None);
        // A pinned variant is never replaced by a later read.
        record_read(&db, id, &snap(T0 + 2, Some("Ocean Blue"), 4000, true)).unwrap();
        assert_eq!(db.watch_item(id).unwrap().variant.as_deref(), Some("Matte Black"));
        // An item the user gave a variant keeps it.
        let other = db.add_watch_item(&test_support::watch_item("https://example-store.com/products/other")).unwrap();
        record_read(&db, other, &snap(T0, Some("Ocean Blue"), 4000, true)).unwrap();
        assert_eq!(db.watch_item(other).unwrap().variant.as_deref(), Some("Matte Black"));
    }

    #[test]
    fn check_stopped_once_a_day_with_safe_text() {
        let it = item();
        let a = check_stopped(&it, "The store answered with a bot check.\n(HTTP 403)", T0);
        assert_eq!(a.kind, AlertKind::CheckStopped);
        assert!(a.body.starts_with("The store answered with a bot check. (HTTP 403) shop-hub will not"), "{}", a.body);
        assert!(a.body.contains("open the page in your own browser"));
        assert!(valid::alert(&a).is_ok());
        assert_eq!(a.key, check_stopped(&it, "other", T0 + 1000).key, "same item, same day, same key");
    }

    #[test]
    fn shipments_alert_on_delivery_and_new_problems() {
        let mut s = test_support::shipment("1Z999AA10123456784", Some("order:example-store.com:1001"));
        s.link = "https://www.ups.com/track?tracknum=1Z999AA10123456784".into();
        assert!(shipment_alerts(None, &s, T0).is_empty(), "in transit is not news");
        let before = s.clone();
        s.status = ShipStatus::Delivered;
        s.delivered_on = Some("2026-11-16".into());
        let a = shipment_alerts(Some(&before), &s, T0);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].title, "Delivered: UPS 1Z999AA10123456784");
        assert!(a[0].body.contains("Nov 16, 2026") && a[0].body.contains("return clock"), "{}", a[0].body);
        assert_eq!(a[0].key, "delivered:1Z999AA10123456784");
        assert!(shipment_alerts(Some(&s), &s, T0).is_empty(), "already delivered");

        let mut p = before.clone();
        p.status = ShipStatus::Exception;
        p.last_event = Some("Delivery attempted; no access to the building".into());
        let a = shipment_alerts(Some(&before), &p, T0);
        assert_eq!(a[0].kind, AlertKind::ShipmentProblem);
        assert!(a[0].body.starts_with("Delivery attempted"));
        assert!(shipment_alerts(Some(&p), &p, T0).is_empty(), "same problem, nothing new");
        let mut r = p.clone();
        r.status = ShipStatus::ReturnToSender;
        assert!(shipment_alerts(Some(&p), &r, T0)[0].title.starts_with("Going back to the sender"));
        assert_eq!(carrier_name(&Carrier::Other("Regional Courier".into())), "Regional Courier");
    }

    fn dl(id: i64, due: &str, estimated: bool) -> Deadline {
        Deadline { id, order_key: None, kind: DeadlineKind::Return, due_on: due.into(), estimated, what: "Return Desk lamp to Example Store".into(), done: false }
    }

    #[test]
    fn deadline_reminders_at_seven_and_two_days_each_once() {
        let d = dl(3, "2026-11-24", true);
        let at = |today: &str| deadline_alerts(std::slice::from_ref(&d), today, T0).unwrap();
        assert!(at("2026-11-16").is_empty(), "8 days out");
        let seven = at("2026-11-17");
        assert_eq!(seven.len(), 1);
        assert_eq!(seven[0].title, "Return window closes in 7 days: Return Desk lamp to Example Store");
        assert!(seven[0].body.contains("Nov 24, 2026") && seven[0].body.contains("estimate"), "{}", seven[0].body);
        assert_eq!(at("2026-11-20")[0].key, seven[0].key, "days 7..3 share the 7-day key");
        let two = at("2026-11-22");
        assert_ne!(two[0].key, seven[0].key);
        assert_eq!(at("2026-11-23")[0].title, "Return window closes tomorrow: Return Desk lamp to Example Store");
        assert_eq!(at("2026-11-24")[0].key, two[0].key);
        assert!(at("2026-11-25").is_empty(), "passed");
        let mut done = d.clone();
        done.done = true;
        assert!(deadline_alerts(&[done], "2026-11-23", T0).unwrap().is_empty());
        assert!(deadline_alerts(&[dl(1, "bad", false)], "2026-11-23", T0).is_err());
    }

    #[test]
    fn recording_reads_stops_shipments_and_reminders_in_the_database() {
        let db = Db::open_in_memory().unwrap();
        let id = db.add_watch_item(&test_support::watch_item("https://example-store.com/products/lamp")).unwrap();
        let snap = |at: Ms, price: Cents| ProductSnapshot {
            title: "Sample Lamp".into(),
            variant: Some("Matte Black".into()),
            price_cents: Some(price),
            compare_at_cents: None,
            currency: "usd".into(),
            in_stock: Some(true),
            image_url: None,
            url: "https://example-store.com/products/lamp".into(),
            source: ReadSource::ShopifyProductJs,
            read_at: at,
        };
        let r1 = record_read(&db, id, &snap(T0, 5089)).unwrap();
        assert_eq!(r1.alert, None);
        let r2 = record_read(&db, id, &snap(T0 + 1, 4326)).unwrap();
        let a = r2.alert.unwrap();
        assert!(a.id > 0 && a.kind == AlertKind::BelowTarget);
        assert_eq!(db.price_history(id).unwrap().len(), 2);
        assert!(record_read(&db, 999, &snap(T0, 1)).is_err());

        assert!(record_stop(&db, id, "robots.txt disallows this page.", T0).unwrap().is_some());
        assert!(record_stop(&db, id, "robots.txt disallows this page.", T0 + 60_000).unwrap().is_none(), "once a day");

        // Delivery moves the return deadline and alerts once.
        let key = "order:example-store.com:1001";
        db.upsert_order(&test_support::order(key)).unwrap();
        deadlines::refresh_for_order(&db, key).unwrap();
        let mut s = test_support::shipment("1Z999AA10123456784", Some(key));
        let r = record_shipment(&db, &s, T0).unwrap();
        assert!(matches!(r.saved, Upsert::Inserted(_)) && r.alerts.is_empty() && !r.deadlines_changed);
        s.status = ShipStatus::Delivered;
        s.delivered_on = Some("2026-11-06".into());
        let r = record_shipment(&db, &s, T0).unwrap();
        assert_eq!(r.alerts.len(), 1);
        assert!(r.deadlines_changed);
        let ret = db.deadlines_for_order(key).unwrap().into_iter().find(|d| d.kind == DeadlineKind::Return).unwrap();
        assert_eq!((ret.due_on.as_str(), ret.estimated), ("2026-12-06", false));
        let r = record_shipment(&db, &s, T0).unwrap();
        assert!(r.alerts.is_empty() && !r.deadlines_changed && r.saved == Upsert::Unchanged(r.saved.id()));

        // Reminders: the return is due 2026-12-06.
        assert!(remind_deadlines(&db, "2026-11-28", T0).unwrap().is_empty());
        assert_eq!(remind_deadlines(&db, "2026-11-29", T0).unwrap().len(), 1);
        assert!(remind_deadlines(&db, "2026-11-30", T0).unwrap().is_empty(), "already reminded at 7 days");
        assert_eq!(remind_deadlines(&db, "2026-12-04", T0).unwrap().len(), 1);
        assert_eq!(db.list_alerts(true).unwrap().len(), 5);
    }
}
