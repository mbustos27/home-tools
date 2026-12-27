//! Return and warranty deadlines, worked out from an order and its delivery. This is the gap
//! the open-source tools leave: none link delivery to the return clock.
//!
//! The rules (every guess errs early, so a reminder is never late):
//! - **Return window counted from delivery** (most stores): the delivery date + the window when
//!   a shipment for the order is delivered (the *earliest* delivery when there are several).
//!   Before that, the order date + the window, marked `estimated`; it moves later, and loses the
//!   mark, when the delivery date arrives.
//! - **Return window counted from the order**: the order date + the window, exact.
//! - **Holiday returns**: when the store has a dated holiday window for the day of the order (the
//!   table is `holidays`, inbox-ledger's own file), the later of that date and the one above, marked
//!   `estimated` when the holiday date is used. It also stands in when no window is stated. A
//!   final sale gets none, and an item that could be a store's exception gets its earlier date.
//! - **Warranty**: the order date + the months (clamped to month end), exact; the delivery date
//!   + the months, marked `estimated`, when the order date is unknown.
//! - A 0-day window (final sale) or nothing to count from gives no deadline, and a note says why.
//! - Recomputing keeps a deadline the user marked done, and deletes a computed deadline the
//!   order no longer gives (unless it was done).

use serde::Serialize;

use crate::date::{self, Ymd};
use crate::db::Db;
use crate::error::{Error, Result};
use crate::holidays;
use crate::model::{Deadline, DeadlineKind, Order, Shipment};
use crate::valid;

/// Longest item title used in a deadline's description, in characters.
const ITEM_IN_WHAT: usize = 80;

/// What [`for_order`] works out for one order.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct OrderDeadlines {
    /// The computed return and warranty deadlines (ids 0, not done).
    pub deadlines: Vec<Deadline>,
    /// Why a deadline could not be worked out, in plain words.
    pub notes: Vec<String>,
}

/// What [`refresh_for_order`] or [`refresh_all`] changed in the database.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Refreshed {
    /// Deadlines added or moved.
    pub changed: usize,
    /// Computed deadlines deleted because the order no longer gives them.
    pub removed: usize,
    pub notes: Vec<String>,
}

/// The earliest delivery date among `shipments` (unparseable dates are skipped).
pub fn earliest_delivery(shipments: &[Shipment]) -> Option<String> {
    shipments
        .iter()
        .filter_map(|s| s.delivered_on.as_deref())
        .filter_map(|d| Ymd::parse(d).ok())
        .min()
        .map(|d| d.to_string())
}

/// A short description of what an order holds: `Desk lamp`, `Desk lamp and 2 more`, or
/// `order 1001` when no items are listed.
pub fn items_summary(order: &Order) -> String {
    match order.items.as_slice() {
        [] => match &order.order_no {
            Some(no) => format!("order {no}"),
            None => "your order".to_string(),
        },
        [only] => valid::shorten(only.title.trim(), ITEM_IN_WHAT),
        [first, rest @ ..] => format!("{} and {} more", valid::shorten(first.title.trim(), ITEM_IN_WHAT), rest.len()),
    }
}

/// The return and warranty deadlines for `order`, given the delivery date when known.
pub fn for_order(order: &Order, delivered_on: Option<&str>) -> Result<OrderDeadlines> {
    let ordered = order.ordered_on.as_deref().map(Ymd::parse).transpose()?;
    let delivered = delivered_on.map(Ymd::parse).transpose()?;
    let what_items = items_summary(order);
    let merchant = order.merchant.trim();
    let mut out = OrderDeadlines::default();

    let holiday = order.ordered_on.as_deref().and_then(|bought| {
        let titles: Vec<&str> = order.items.iter().map(|i| i.title.as_str()).collect();
        let what = format!("{} {}", titles.join(" "), order.return_note);
        let received = delivered.map(|d| d.to_string());
        [Some(merchant), order.merchant_host.as_deref()]
            .into_iter()
            .flatten()
            .find_map(|store| holidays::find(store, &what, bought, received.as_deref()))
            .and_then(|m| m.until())
    });
    let holiday = holiday.map(Ymd::parse).transpose()?;
    let return_deadline = |due: Ymd, estimated: bool| Deadline {
        id: 0,
        order_key: Some(order.key.clone()),
        kind: DeadlineKind::Return,
        due_on: due.to_string(),
        estimated,
        what: valid::shorten(&format!("Return {what_items} to {merchant}"), valid::MAX_TITLE),
        done: false,
    };

    match order.return_days {
        None if holiday.is_some() => out.deadlines.extend(holiday.map(|h| return_deadline(h, true))),
        None => out.notes.push(format!("{}: no return window stated, so no return deadline.", order.key)),
        Some(0) => out.notes.push(format!("{}: final sale (0-day return window), so no return deadline.", order.key)),
        Some(days) => {
            let days = i64::from(days);
            let base = if order.return_from_delivery {
                match (delivered, ordered) {
                    (Some(d), _) => Some((d, false)),
                    (None, Some(o)) => Some((o, true)),
                    (None, None) => None,
                }
            } else {
                ordered.map(|o| (o, false))
            };
            match base {
                Some((from, estimated)) => {
                    let usual = from.add_days(days)?;
                    out.deadlines.push(match holiday {
                        Some(h) if h > usual => return_deadline(h, true),
                        _ => return_deadline(usual, estimated),
                    });
                }
                None => out.notes.push(format!(
                    "{}: the return window needs the order date{}, and neither is known.",
                    order.key,
                    if order.return_from_delivery { " or the delivery date" } else { "" }
                )),
            }
        }
    }

    match order.warranty_months {
        None | Some(0) => {}
        Some(months) => {
            let base = match (ordered, delivered) {
                (Some(o), _) => Some((o, false)),
                (None, Some(d)) => Some((d, true)),
                (None, None) => None,
            };
            match base {
                Some((from, estimated)) => out.deadlines.push(Deadline {
                    id: 0,
                    order_key: Some(order.key.clone()),
                    kind: DeadlineKind::Warranty,
                    due_on: from.add_months(i64::from(months))?.to_string(),
                    estimated,
                    what: valid::shorten(&format!("Warranty on {what_items} from {merchant} ends"), valid::MAX_TITLE),
                    done: false,
                }),
                None => out
                    .notes
                    .push(format!("{}: the warranty needs the order or delivery date, and neither is known.", order.key)),
            }
        }
    }
    Ok(out)
}

/// Recomputes one order's return and warranty deadlines from the stored order and its
/// shipments, and saves them. Run it after ingesting an order and whenever a shipment for it is
/// delivered.
pub fn refresh_for_order(db: &Db, order_key: &str) -> Result<Refreshed> {
    let order = db.order_by_key(order_key)?.ok_or_else(|| Error::NotFound(format!("order {order_key}")))?;
    let delivered = earliest_delivery(&db.shipments_for_order(order_key)?);
    let plan = for_order(&order, delivered.as_deref())?;
    db.atomic(|db| {
        let mut r = Refreshed { notes: plan.notes.clone(), ..Refreshed::default() };
        for d in &plan.deadlines {
            if db.upsert_order_deadline(d)?.changed() {
                r.changed += 1;
            }
        }
        for kind in [DeadlineKind::Return, DeadlineKind::Warranty] {
            if plan.deadlines.iter().any(|d| d.kind == kind) {
                continue;
            }
            let stale_open = db.deadlines_for_order(order_key)?.into_iter().any(|d| d.kind == kind && !d.done);
            if stale_open && db.remove_order_deadline(order_key, kind)? {
                r.removed += 1;
            }
        }
        Ok(r)
    })
}

/// [`refresh_for_order`] for every stored order.
pub fn refresh_all(db: &Db) -> Result<Refreshed> {
    let mut total = Refreshed::default();
    for order in db.list_orders()? {
        let r = refresh_for_order(db, &order.key)?;
        total.changed += r.changed;
        total.removed += r.removed;
        total.notes.extend(r.notes);
    }
    Ok(total)
}

/// Open deadlines due from `today` through `today + days`, soonest first.
pub fn upcoming(db: &Db, today: &str, days: u32) -> Result<Vec<Deadline>> {
    let through = date::add_days(today, i64::from(days))?;
    db.open_deadlines_between(today, &through)
}

/// Open deadlines that passed before `today`, soonest first.
pub fn overdue(db: &Db, today: &str) -> Result<Vec<Deadline>> {
    let yesterday = date::add_days(today, -1)?;
    db.open_deadlines_between(&format!("{:04}-01-01", date::MIN_YEAR), &yesterday)
}

/// Whole days from `today` to the deadline (0 = due today, negative = passed).
pub fn days_left(d: &Deadline, today: &str) -> Result<i64> {
    date::days_between(today, &d.due_on)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support;
    use crate::model::{OrderItem, ShipStatus};

    const KEY: &str = "order:example-store.com:1001";

    fn order() -> Order {
        test_support::order(KEY)
    }

    fn find(p: &OrderDeadlines, kind: DeadlineKind) -> Option<&Deadline> {
        p.deadlines.iter().find(|d| d.kind == kind)
    }

    #[test]
    fn return_from_delivery_is_estimated_until_delivered() {
        let o = order(); // ordered 2026-11-02, 30 days from delivery, 12-month warranty
        let est = for_order(&o, None).unwrap();
        let r = find(&est, DeadlineKind::Return).unwrap();
        assert_eq!((r.due_on.as_str(), r.estimated), ("2026-12-02", true));
        assert_eq!(r.what, "Return Desk lamp to Example Store");
        assert_eq!(r.order_key.as_deref(), Some(KEY));

        let real = for_order(&o, Some("2026-11-06")).unwrap();
        let r = find(&real, DeadlineKind::Return).unwrap();
        assert_eq!((r.due_on.as_str(), r.estimated), ("2026-12-06", false));
        assert!(est.notes.is_empty() && real.notes.is_empty());
    }

    #[test]
    fn holiday_returns_use_the_later_date() {
        let due = |merchant: &str, item: &str, ordered: &str, days: Option<u32>, delivered: Option<&str>| {
            let mut o = order();
            o.merchant = merchant.into();
            o.items[0].title = item.into();
            o.ordered_on = Some(ordered.into());
            o.return_days = days;
            find(&for_order(&o, delivered).unwrap(), DeadlineKind::Return).map(|d| (d.due_on.clone(), d.estimated))
        };
        let date = |d: &str, estimated: bool| Some((d.to_string(), estimated));
        assert_eq!(due("Best Buy", "Monitor", "2026-11-30", Some(15), Some("2026-12-02")), date("2027-01-15", true));
        assert_eq!(due("Best Buy", "Monitor", "2026-11-30", None, None), date("2027-01-15", true), "no window stated");
        assert_eq!(due("Amazon", "Apple AirPods", "2026-11-30", Some(15), None), date("2027-01-15", true), "the exception's date");
        assert_eq!(due("Amazon", "Desk lamp", "2026-11-30", Some(90), Some("2026-12-02")), date("2027-03-02", false), "the usual window is later");
        assert_eq!(due("Best Buy", "Monitor", "2026-11-30", Some(0), None), None, "final sale");
        assert_eq!(due("Best Buy", "Monitor", "2026-10-29", Some(15), Some("2026-10-30")), date("2026-11-14", false), "before the holiday dates");
        assert_eq!(due("Apple", "Case", "2026-11-03", Some(14), Some("2026-11-07")), date("2027-01-08", true), "Apple counts from receipt");
    }

    #[test]
    fn return_from_order_ignores_delivery() {
        let mut o = order();
        o.return_from_delivery = false;
        o.return_days = Some(14);
        let p = for_order(&o, Some("2026-11-20")).unwrap();
        let r = find(&p, DeadlineKind::Return).unwrap();
        assert_eq!((r.due_on.as_str(), r.estimated), ("2026-11-16", false));
        o.ordered_on = None;
        let p = for_order(&o, Some("2026-11-20")).unwrap();
        assert!(find(&p, DeadlineKind::Return).is_none());
        assert!(p.notes.iter().any(|n| n.contains("order date") && !n.contains("delivery date")), "{:?}", p.notes);
    }

    #[test]
    fn warranty_counts_months_from_the_order() {
        let mut o = order();
        o.ordered_on = Some("2024-02-29".into());
        let p = for_order(&o, None).unwrap();
        let w = find(&p, DeadlineKind::Warranty).unwrap();
        assert_eq!((w.due_on.as_str(), w.estimated), ("2025-02-28", false));
        assert_eq!(w.what, "Warranty on Desk lamp from Example Store ends");
        o.ordered_on = None;
        let p = for_order(&o, Some("2026-01-31")).unwrap();
        let w = find(&p, DeadlineKind::Warranty).unwrap();
        assert_eq!((w.due_on.as_str(), w.estimated), ("2027-01-31", true));
        o.warranty_months = Some(0);
        assert!(find(&for_order(&o, Some("2026-01-31")).unwrap(), DeadlineKind::Warranty).is_none());
    }

    #[test]
    fn missing_windows_and_dates_give_notes_not_deadlines() {
        let mut o = order();
        o.return_days = None;
        o.warranty_months = None;
        let p = for_order(&o, None).unwrap();
        assert!(p.deadlines.is_empty());
        assert!(p.notes[0].contains("no return window"));
        o.return_days = Some(0);
        assert!(for_order(&o, None).unwrap().notes[0].contains("final sale"));
        o.return_days = Some(30);
        o.warranty_months = Some(24);
        o.ordered_on = None;
        let p = for_order(&o, None).unwrap();
        assert!(p.deadlines.is_empty());
        assert_eq!(p.notes.len(), 2);
        assert!(for_order(&o, Some("2026-02-30")).is_err());
    }

    #[test]
    fn summaries_and_long_titles() {
        let mut o = order();
        o.items.push(OrderItem { title: "Bulb".into(), qty: 2, price_cents: None });
        o.items.push(OrderItem { title: "Shade".into(), qty: 1, price_cents: None });
        assert_eq!(items_summary(&o), "Desk lamp and 2 more");
        o.items.clear();
        assert_eq!(items_summary(&o), "order 1001");
        o.order_no = None;
        assert_eq!(items_summary(&o), "your order");
        o.items.push(OrderItem { title: "x".repeat(500), qty: 1, price_cents: None });
        assert_eq!(items_summary(&o).chars().count(), ITEM_IN_WHAT);
        o.merchant = "m".repeat(200);
        let p = for_order(&o, None).unwrap();
        assert!(p.deadlines.iter().all(|d| valid::deadline(d).is_ok()));
        assert_eq!(earliest_delivery(&[]), None);
    }

    #[test]
    fn refresh_follows_delivery_keeps_done_and_drops_stale() {
        let db = Db::open_in_memory().unwrap();
        db.upsert_order(&order()).unwrap();
        let r = refresh_for_order(&db, KEY).unwrap();
        assert_eq!((r.changed, r.removed), (2, 0));
        assert_eq!(refresh_for_order(&db, KEY).unwrap().changed, 0, "nothing new, nothing written");
        let ret = |db: &Db| db.deadlines_for_order(KEY).unwrap().into_iter().find(|d| d.kind == DeadlineKind::Return).unwrap();
        assert!(ret(&db).estimated);

        // Two packages: the earlier delivery starts the clock.
        let mut s1 = test_support::shipment("1Z999AA10123456784", Some(KEY));
        s1.status = ShipStatus::Delivered;
        s1.delivered_on = Some("2026-11-09".into());
        let mut s2 = test_support::shipment("1Z999AA10123456785", Some(KEY));
        s2.status = ShipStatus::Delivered;
        s2.delivered_on = Some("2026-11-07".into());
        db.save_shipment(&s1).unwrap();
        db.save_shipment(&s2).unwrap();
        assert_eq!(refresh_for_order(&db, KEY).unwrap().changed, 1);
        let r = ret(&db);
        assert_eq!((r.due_on.as_str(), r.estimated), ("2026-12-07", false));

        // Done stays done; a window the order no longer gives goes, unless done.
        db.set_deadline_done(r.id, true).unwrap();
        let mut o = order();
        o.return_days = None;
        o.warranty_months = None;
        db.upsert_order(&o).unwrap();
        let r2 = refresh_for_order(&db, KEY).unwrap();
        assert_eq!(r2.removed, 1, "the open warranty deadline goes");
        let left = db.deadlines_for_order(KEY).unwrap();
        assert_eq!(left.len(), 1);
        assert!(left[0].done && left[0].kind == DeadlineKind::Return);

        assert!(matches!(refresh_for_order(&db, "order:example-store.com:404"), Err(Error::NotFound(_))));
        let all = refresh_all(&db).unwrap();
        assert_eq!((all.changed, all.removed), (0, 0));
        assert!(!all.notes.is_empty());
    }

    #[test]
    fn upcoming_overdue_and_days_left() {
        let db = Db::open_in_memory().unwrap();
        db.upsert_order(&order()).unwrap(); // return estimated 2026-12-02, warranty 2027-11-02
        refresh_for_order(&db, KEY).unwrap();
        assert!(upcoming(&db, "2026-11-17", 14).unwrap().is_empty());
        let soon = upcoming(&db, "2026-11-17", 15).unwrap();
        assert_eq!(soon.len(), 1);
        assert_eq!(days_left(&soon[0], "2026-11-17").unwrap(), 15);
        assert_eq!(overdue(&db, "2026-12-03").unwrap().len(), 1);
        assert!(overdue(&db, "2026-12-02").unwrap().is_empty(), "due today is not overdue");
        assert_eq!(days_left(&soon[0], "2026-12-03").unwrap(), -1);
        assert!(upcoming(&db, "today", 3).is_err());
    }
}
