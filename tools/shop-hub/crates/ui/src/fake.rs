//! A backend with invented data, for trying the window before the real one exists (feature
//! `demo`) and for the tests. Nothing here reads the network or a disk. Store names in the
//! comparison are real stores; their prices, codes, terms and every order, number and address
//! are invented for the demo.
//!
//! Dates are counted from today in UTC, so near midnight the page (which uses the local calendar)
//! may call a delivery "tomorrow".

use crate::{Backend, CatalogHit, CheckOutcome, FindHit, KeyStatus, MailChange, MailRow, MailRows, NewWatch, OfferGroup, ShipmentView, TrackingAdded, WatchRow};
use shop_core::model::*;
use std::sync::Mutex;

const HOUR: Ms = 3_600_000;
const DAY: Ms = 24 * HOUR;

pub struct FakeBackend {
    now: Ms,
    s: Mutex<State>,
}

struct State {
    items: Vec<WatchItem>,
    stopped: Vec<(i64, String)>,
    history: Vec<PricePoint>,
    groups: Vec<OfferGroup>,
    offers: Vec<Offer>,
    orders: Vec<Order>,
    shipments: Vec<ShipmentView>,
    deadlines: Vec<Deadline>,
    mail: Vec<MailRow>,
    alerts: Vec<Alert>,
    keys: Vec<KeyStatus>,
    next_id: i64,
}

impl Default for FakeBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeBackend {
    /// Invented data around the current time.
    pub fn new() -> FakeBackend {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as Ms).unwrap_or(0);
        FakeBackend::at(now)
    }

    /// Invented data around a fixed instant (tests).
    pub fn at(now: Ms) -> FakeBackend {
        FakeBackend { now, s: Mutex::new(State::build(now)) }
    }

    /// Today in UTC, `YYYY-MM-DD`, shifted by `days`.
    pub fn date(&self, days: i64) -> Date {
        date_from(self.now, days)
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, State>, String> {
        self.s.lock().map_err(|_| "The demo data is unavailable after an earlier failure.".to_string())
    }
}

fn date_from(now: Ms, days: i64) -> Date {
    let (y, m, d) = civil(now.div_euclid(DAY) + days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Days since 1970-01-01 to a calendar date (Howard Hinnant's algorithm).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

fn usd(c: Cents) -> String {
    let sign = if c < 0 { "-" } else { "" };
    format!("{sign}${}.{:02}", c.abs() / 100, c.abs() % 100)
}

fn host_of(url: &str) -> String {
    url.split("://").nth(1).unwrap_or(url).split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase()
}

pub fn carrier_link(carrier: &Carrier, no: &str) -> String {
    match carrier {
        Carrier::Ups => format!("https://www.ups.com/track?tracknum={no}"),
        Carrier::Usps => format!("https://tools.usps.com/go/TrackConfirmAction?tLabels={no}"),
        Carrier::Fedex => format!("https://www.fedex.com/fedextrack/?trknbr={no}"),
        Carrier::Dhl => format!("https://www.dhl.com/us-en/home/tracking/tracking-express.html?submit=1&tracking-id={no}"),
        Carrier::AmazonLogistics => "https://www.amazon.com/progress-tracker/package/".into(),
        Carrier::Ontrac => format!("https://www.ontrac.com/tracking/?number={no}"),
        Carrier::Other(_) => String::new(),
    }
}

/// A rough guess good enough for the demo; the real detection lives in `shop_track`.
fn detect(no: &str) -> Option<Carrier> {
    let digits = no.chars().all(|c| c.is_ascii_digit());
    if no.starts_with("1Z") && no.len() == 18 {
        Some(Carrier::Ups)
    } else if digits && (20..=22).contains(&no.len()) && (no.starts_with("9") || no.starts_with("82")) {
        Some(Carrier::Usps)
    } else if digits && (no.len() == 12 || no.len() == 15) {
        Some(Carrier::Fedex)
    } else if digits && no.len() == 10 {
        Some(Carrier::Dhl)
    } else if no.starts_with("TBA") {
        Some(Carrier::AmazonLogistics)
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn watch(id: i64, now: Ms, title: &str, url: &str, kind: StoreKind, variant: Option<&str>, target: Option<Cents>, every: u32) -> WatchItem {
    WatchItem {
        id,
        title: title.into(),
        url: url.into(),
        store_host: host_of(url),
        kind,
        variant: variant.map(str::to_string),
        target_cents: target,
        alert_on_restock: true,
        check_every_hours: every,
        next_check_at: Some(now + 5 * HOUR),
        added_at: now - 40 * DAY,
        notes: String::new(),
        active: true,
    }
}

fn point(item_id: i64, at: Ms, price: Cents, was: Option<Cents>, in_stock: Option<bool>, source: ReadSource) -> PricePoint {
    PricePoint { item_id, at, price_cents: Some(price), compare_at_cents: was, currency: "USD".into(), in_stock, source }
}

#[allow(clippy::too_many_arguments)]
fn offer(
    id: i64,
    group: &str,
    store: &str,
    url: &str,
    listing: &str,
    price: Cents,
    shipping: Option<Cents>,
    code: Option<(&str, u8)>,
    member: Option<Cents>,
    returns: Option<(u32, bool, &str)>,
    authorized: Authorized,
    seen_at: Ms,
) -> Offer {
    Offer {
        id,
        group: group.into(),
        store_name: store.into(),
        store_host: host_of(url),
        url: url.into(),
        listing: listing.into(),
        price_cents: price,
        currency: "USD".into(),
        shipping_cents: shipping,
        free_shipping_over_cents: None,
        code: code.map(|c| c.0.to_string()),
        code_pct_off: code.map(|c| c.1),
        member_price_cents: member,
        in_stock: Some(true),
        return_days: returns.map(|r| r.0),
        return_from_delivery: returns.is_some_and(|r| r.1),
        return_note: returns.map(|r| r.2.to_string()).unwrap_or_default(),
        authorized,
        seen_at,
        notes: String::new(),
    }
}

fn ev(at: Ms, status: ShipStatus, location: Option<&str>, description: &str) -> TrackingEvent {
    TrackingEvent { at, status, location: location.map(str::to_string), description: description.into() }
}

#[allow(clippy::too_many_arguments)]
fn order(key: &str, merchant: &str, host: &str, no: &str, on: Date, total: Cents, items: Vec<(&str, u32, Cents)>, warranty: Option<u32>) -> Order {
    Order {
        id: 0,
        key: key.into(),
        merchant: merchant.into(),
        merchant_host: Some(host.into()),
        order_no: Some(no.into()),
        ordered_on: Some(on),
        total_cents: Some(total),
        currency: "USD".into(),
        items: items.into_iter().map(|(t, q, p)| OrderItem { title: t.into(), qty: q, price_cents: Some(p) }).collect(),
        return_days: Some(30),
        return_from_delivery: true,
        return_note: String::new(),
        warranty_months: warranty,
        source: "demo".into(),
        email_ref: None,
    }
}

fn alert(id: i64, kind: AlertKind, at: Ms, title: &str, body: &str, url: Option<&str>, seen: bool) -> Alert {
    Alert { id, kind, at, title: title.into(), body: body.into(), key: format!("demo:{id}"), url: url.map(str::to_string), seen }
}

impl State {
    fn build(now: Ms) -> State {
        let date = |d: i64| date_from(now, d);
        let lamp9_url = "https://www.gearshop.test/products/acme-lamp9-v2-jar-body";
        let items = vec![
            watch(1, now, "ACME LAMP9 V2 Jar Body lamp", lamp9_url, StoreKind::Shopify, Some("Solid Black"), Some(4500), 12),
            watch(2, now, "Trail running shoe, men's 10", "https://shoes.example/products/trail-runner-2", StoreKind::Other, Some("Slate / 10"), Some(9000), 12),
            watch(3, now, "Cast iron skillet, 12 in", "https://kitchen.example/product/cast-iron-skillet-12", StoreKind::WooCommerce, None, None, 24),
            watch(4, now, "Mechanical keyboard, tactile switches", "https://keys.example/products/tkl-tactile", StoreKind::Other, None, Some(11000), 12),
            watch(5, now, "Wool blanket, queen", "https://home.example/products/wool-blanket-queen", StoreKind::Shopify, Some("Oatmeal"), None, 48),
        ];
        let mut history = Vec::new();
        for d in (0..=30).rev().step_by(3) {
            let at = now - i64::from(d) * DAY - 2 * HOUR;
            let (price, was) = if d > 7 { (5900, None) } else { (5089, Some(5900)) };
            history.push(point(1, at, price, was, Some(true), ReadSource::ShopifyProductJs));
            let shoe = if d > 20 { 11999 } else if d > 6 { 9999 } else { 8999 };
            history.push(point(2, at, shoe, (shoe < 11999).then_some(11999), Some(true), ReadSource::JsonLd));
            history.push(point(3, at + HOUR, 3499, None, Some(d > 9), ReadSource::WooStoreApi));
        }
        for d in [24, 18, 12] {
            history.push(point(4, now - d * DAY, 12900, None, Some(true), ReadSource::JsonLd));
        }
        history.sort_by_key(|p| p.at);

        let g = "lamp9-v2-solid-black";
        let seen = now - 6 * HOUR;
        let listing = "LAMP9 V2 with Jar Body, Solid Black";
        let offers = vec![
            offer(1, g, "Gearshop", lamp9_url, listing, 5089, None, Some(("BF2026", 15)), None, Some((30, false, "30 days from the order")), Authorized::Listed, seen),
            offer(2, g, "Harbor Supply", "https://www.harborsupply.test/products/acme-lamp9-v2-jar-body", listing, 5900, None, None, Some(4168), Some((2, true, "48 hours from delivery")), Authorized::Listed, seen),
            offer(3, g, "GadgetGeek", "https://www.gadgetgeek.test/products/acme-lamp9-v2-jar-body", listing, 5900, Some(0), None, None, Some((30, true, "")), Authorized::Listed, seen),
            offer(4, g, "ACME", "https://www.acme.test/products/lamp9-v2-jar-body", listing, 5900, None, None, None, None, Authorized::Maker, seen),
            offer(5, g, "LampStop", "https://www.lampstop.test/products/acme-lamp9-v2-jar-body", listing, 5900, None, None, None, Some((2, true, "48 hours from delivery")), Authorized::Unknown, seen),
            offer(6, "skillet-12in", "Kitchen Example", "https://kitchen.example/product/cast-iron-skillet-12", "Cast iron skillet, 12 in", 3499, Some(599), None, None, Some((30, true, "")), Authorized::Maker, seen),
            offer(7, "skillet-12in", "Bigbox Marketplace", "https://bigbox.example/item/889-skillet", "12\" skillet (third-party seller)", 2199, None, None, None, None, Authorized::Doubtful, seen),
        ];
        let groups = vec![
            OfferGroup { group: g.into(), title: "ACME LAMP9 V2 Jar Body, Solid Black".into(), offers: 5 },
            OfferGroup { group: "skillet-12in".into(), title: "Cast iron skillet, 12 in".into(), offers: 2 },
        ];

        let o1 = "order:www.gearshop.test:HS-10482";
        let o2 = "order:shoes.example:SE-55120";
        let o3 = "order:kitchen.example:K-2231";
        let o4 = "order:books.example:B-7781";
        let o5 = "order:home.example:H-310";
        let orders = vec![
            order(o4, "Books Example", "books.example", "B-7781", date(-1), 2450, vec![("Field guide to mushrooms", 1, 1450), ("Pocket notebook, 3-pack", 1, 1000)], None),
            order(o1, "Gearshop", "www.gearshop.test", "HS-10482", date(-4), 5025, vec![("ACME LAMP9 V2 Jar Body, Solid Black", 1, 4326)], Some(12)),
            order(o3, "Kitchen Example", "kitchen.example", "K-2231", date(-6), 4098, vec![("Cast iron skillet, 12 in", 1, 3499), ("Pan scraper", 1, 599)], None),
            order(o2, "Shoes Example", "shoes.example", "SE-55120", date(-9), 8999, vec![("Trail running shoe, men's 10", 1, 8999)], None),
            order(o5, "Home Example", "home.example", "H-310", date(-31), 12900, vec![("Wool blanket, queen", 1, 12900)], None),
        ];

        let ship = |id: i64, no: &str, carrier: Carrier, order: Option<&str>, status: ShipStatus, eta: Option<Date>, delivered: Option<Date>, events: Vec<TrackingEvent>| {
            let link = carrier_link(&carrier, no);
            ShipmentView {
                shipment: Shipment {
                    id,
                    tracking_no: no.into(),
                    carrier,
                    order_key: order.map(str::to_string),
                    status,
                    eta,
                    delivered_on: delivered,
                    last_event: events.first().map(|e| e.description.clone()),
                    last_checked_at: Some(now - 40 * 60_000),
                    link,
                },
                events,
            }
        };
        let shipments = vec![
            ship(1, "1Z999AA10123456784", Carrier::Ups, Some(o1), ShipStatus::OutForDelivery, Some(date(0)), None, vec![
                ev(now - 3 * HOUR, ShipStatus::OutForDelivery, Some("Springfield, IL"), "Out for delivery"),
                ev(now - 20 * HOUR, ShipStatus::InTransit, Some("Springfield, IL"), "Arrived at facility"),
                ev(now - 2 * DAY, ShipStatus::InTransit, Some("Louisville, KY"), "Departed facility"),
                ev(now - 3 * DAY, ShipStatus::InTransit, Some("Denver, CO"), "Picked up"),
                ev(now - 4 * DAY, ShipStatus::LabelCreated, None, "Label created; carrier waiting for the package"),
            ]),
            ship(2, "1234567890", Carrier::Dhl, None, ShipStatus::LabelCreated, None, None, vec![
                ev(now - 5 * HOUR, ShipStatus::LabelCreated, None, "Shipment information received"),
            ]),
            ship(3, "123456789012", Carrier::Fedex, Some(o3), ShipStatus::Exception, Some(date(1)), None, vec![
                ev(now - 6 * HOUR, ShipStatus::Exception, Some("Columbus, OH"), "Delivery exception: incorrect address, held at the local FedEx station"),
                ev(now - 30 * HOUR, ShipStatus::InTransit, Some("Columbus, OH"), "At local FedEx facility"),
                ev(now - 3 * DAY, ShipStatus::InTransit, Some("Memphis, TN"), "In transit"),
                ev(now - 5 * DAY, ShipStatus::LabelCreated, None, "Label created"),
            ]),
            ship(4, "9400100000000000000000", Carrier::Usps, Some(o2), ShipStatus::Delivered, Some(date(-3)), Some(date(-3)), vec![
                ev(now - 3 * DAY, ShipStatus::Delivered, Some("Springfield, IL"), "Delivered, front door"),
                ev(now - 3 * DAY - 4 * HOUR, ShipStatus::OutForDelivery, Some("Springfield, IL"), "Out for delivery"),
                ev(now - 6 * DAY, ShipStatus::InTransit, Some("Kansas City, MO"), "In transit to next facility"),
                ev(now - 8 * DAY, ShipStatus::LabelCreated, None, "Shipping label created"),
            ]),
        ];

        let dl = |id: i64, order: &str, kind: DeadlineKind, due: i64, estimated: bool, what: &str| Deadline {
            id,
            order_key: Some(order.into()),
            kind,
            due_on: date(due),
            estimated,
            what: what.into(),
            done: false,
        };
        let mail_row = |id, group: &str, text: String, deadline: Option<i64>| MailRow {
            id,
            group: group.into(),
            text,
            note: String::new(),
            link: String::new(),
            deadline: deadline.map(date),
            away: None,
            event_date: date(-3),
            estimated: false,
            soon: deadline.is_some_and(|d| (0..=7).contains(&d)),
            reopen: true,
        };
        let mail = vec![
            mail_row(1, "Now", "Cloud Example (monthly plan): payment failed · $12.00".into(), None),
            mail_row(2, "This week", "Video Example: trial ends · $15.99".into(), Some(4)),
            mail_row(3, "Return window not known", "Shoes Example: return sandals".into(), None),
            MailRow { away: Some("done".into()), ..mail_row(4, "Date passed", "Power Example: bill due · $84.10".into(), Some(-3)) },
        ];
        let deadlines = vec![
            dl(1, o5, DeadlineKind::Return, 2, false, "Wool blanket, queen"),
            dl(2, o2, DeadlineKind::PriceAdjust, 5, false, "Trail running shoe"),
            dl(3, o3, DeadlineKind::Return, 24, true, "Cast iron skillet and pan scraper"),
            dl(4, o1, DeadlineKind::Return, 26, true, "ACME LAMP9 V2 lamp"),
            dl(5, o2, DeadlineKind::Return, 27, false, "Trail running shoe"),
            dl(6, o4, DeadlineKind::Return, 29, true, "Field guide and notebooks"),
            dl(7, o1, DeadlineKind::Warranty, 361, true, "ACME LAMP9 V2 lamp (12 months)"),
        ];

        let stop_msg = "keys.example answered the last check with a bot check (HTTP 403 challenge). Checks for this item are stopped. Open the page in your own browser to see the price.";
        let alerts = vec![
            alert(1, AlertKind::BelowTarget, now - 2 * HOUR, "Trail running shoe: $89.99, at or below the $90.00 target", "Read from shoes.example. Was $119.99.", Some("https://shoes.example/products/trail-runner-2"), false),
            alert(2, AlertKind::ShipmentProblem, now - 6 * HOUR, "FedEx 123456789012: delivery exception", "Incorrect address; held at the local FedEx station. Kitchen Example order K-2231.", Some(&carrier_link(&Carrier::Fedex, "123456789012")), false),
            alert(3, AlertKind::CheckStopped, now - 12 * HOUR, "Checks stopped: Mechanical keyboard, tactile switches", stop_msg, Some("https://keys.example/products/tkl-tactile"), false),
            alert(4, AlertKind::PriceDrop, now - 7 * DAY, "ACME LAMP9 V2 lamp: $59.00 to $50.89 at Gearshop", "Down $8.11 (14%). The page also shows code BF2026 (15% off).", Some(lamp9_url), false),
            alert(5, AlertKind::DeadlineSoon, now - 20 * HOUR, "Return window closes in 2 days", "Wool blanket, queen from Home Example (order H-310).", None, false),
            alert(6, AlertKind::Delivered, now - 3 * DAY, "Delivered: Trail running shoe", "USPS 9400100000000000000000, front door.", None, true),
            alert(7, AlertKind::BackInStock, now - 9 * DAY, "Back in stock: Cast iron skillet, 12 in", "kitchen.example lists it in stock at $34.99.", Some("https://kitchen.example/product/cast-iron-skillet-12"), true),
        ];

        let keys = ["ups", "usps", "fedex", "dhl", "ebay"]
            .iter()
            .map(|s| KeyStatus { service: s.to_string(), configured: *s == "usps" })
            .collect();

        State {
            items,
            stopped: vec![(4, stop_msg.into())],
            history,
            groups,
            offers,
            orders,
            shipments,
            deadlines,
            mail,
            alerts,
            keys,
            next_id: 100,
        }
    }

    fn id(&mut self) -> i64 {
        self.next_id += 1;
        self.next_id
    }
}

/// The demo's ranking: price after a visible code, plus shipping when known; offers with unknown
/// shipping rank after every known delivered total. The real ranking lives in `shop_core`.
fn rank(offers: Vec<Offer>) -> Vec<RankedOffer> {
    let mut out: Vec<RankedOffer> = offers
        .into_iter()
        .map(|o| {
            let after_code = match o.code_pct_off {
                Some(p) if o.code.is_some() => (o.price_cents * (100 - i64::from(p)) + 50) / 100,
                _ => o.price_cents,
            };
            let total = after_code + o.shipping_cents.unwrap_or(0);
            let mut reasons = Vec::new();
            if let (Some(code), Some(p)) = (&o.code, o.code_pct_off) {
                reasons.push(format!("Code {code} is shown on the page: {p}% off brings {} to {}.", usd(o.price_cents), usd(after_code)));
            }
            match o.shipping_cents {
                None => reasons.push("Shipping is not stated, so the real total is higher.".into()),
                Some(0) => reasons.push(format!("Free shipping: {} is the whole total.", usd(total))),
                Some(s) => reasons.push(format!("Shipping {}.", usd(s))),
            }
            if let Some(m) = o.member_price_cents {
                reasons.push(format!("Member price {} needs an account with {}; not counted in the total.", usd(m), o.store_name));
            }
            match o.return_days {
                Some(d) if d <= 3 => reasons.push(format!("Short return window: {}.", if o.return_note.is_empty() { format!("{d} days") } else { o.return_note.clone() })),
                Some(d) => reasons.push(format!("{d}-day returns{}.", if o.return_from_delivery { " from delivery" } else { " from the order" })),
                None => reasons.push("Return window not stated.".into()),
            }
            reasons.push(
                match o.authorized {
                    Authorized::Maker => "The maker's own store.",
                    Authorized::Listed => "On the maker's dealer list.",
                    Authorized::Unknown => "Not on the dealer list the research found.",
                    Authorized::Doubtful => "Signs of a grey-market seller: third-party listing, price far below the others.",
                }
                .to_string(),
            );
            RankedOffer { plus_shipping: o.shipping_cents.is_none(), total_cents: total, offer: o, reasons }
        })
        .collect();
    out.sort_by_key(|r| (r.offer.authorized == Authorized::Doubtful, r.plus_shipping, r.total_cents, r.offer.authorized != Authorized::Maker));
    out
}

impl Backend for FakeBackend {
    fn watchlist(&self) -> Result<Vec<WatchRow>, String> {
        let s = self.lock()?;
        Ok(s.items
            .iter()
            .filter(|i| i.active)
            .map(|i| WatchRow {
                item: i.clone(),
                latest: s.history.iter().filter(|p| p.item_id == i.id).max_by_key(|p| p.at).cloned(),
                stopped: s.stopped.iter().find(|(id, _)| *id == i.id).map(|(_, m)| m.clone()),
            })
            .collect())
    }

    fn price_history(&self, item_id: i64) -> Result<Vec<PricePoint>, String> {
        let s = self.lock()?;
        if !s.items.iter().any(|i| i.id == item_id) {
            return Err(format!("No watched item has id {item_id}."));
        }
        Ok(s.history.iter().filter(|p| p.item_id == item_id).cloned().collect())
    }

    fn add_watch(&self, w: &NewWatch) -> Result<WatchItem, String> {
        let mut s = self.lock()?;
        if s.items.iter().any(|i| i.active && i.url == w.url && i.variant == w.variant) {
            return Err("That page (and variant) is already on the watchlist.".into());
        }
        let id = s.id();
        let slug = w.url.trim_end_matches('/').rsplit('/').next().unwrap_or("").split(['?', '#']).next().unwrap_or("").replace(['-', '_'], " ");
        let title = if slug.trim().is_empty() { host_of(&w.url) } else { slug };
        let mut item = watch(id, self.now, &title, &w.url, StoreKind::Other, w.variant.as_deref(), w.target_cents, w.every_hours);
        item.added_at = self.now;
        item.next_check_at = Some(self.now + 10 * 60_000);
        s.items.insert(0, item.clone());
        Ok(item)
    }

    fn deactivate_watch(&self, item_id: i64) -> Result<(), String> {
        let mut s = self.lock()?;
        let item = s.items.iter_mut().find(|i| i.id == item_id && i.active).ok_or_else(|| format!("No watched item has id {item_id}."))?;
        item.active = false;
        Ok(())
    }

    fn check_now(&self, item_id: i64) -> Result<CheckOutcome, String> {
        let mut s = self.lock()?;
        let item = s.items.iter().find(|i| i.id == item_id && i.active).cloned().ok_or_else(|| format!("No watched item has id {item_id}."))?;
        if let Some((_, m)) = s.stopped.iter().find(|(id, _)| *id == item_id) {
            return Ok(CheckOutcome::Stopped { message: m.clone() });
        }
        let last = s.history.iter().filter(|p| p.item_id == item_id).max_by_key(|p| p.at).cloned();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as Ms).unwrap_or(self.now).max(self.now);
        let p = match last {
            Some(mut p) => {
                p.at = now;
                p
            }
            None => point(item_id, now, 8900, None, Some(true), ReadSource::ShopifyProductJs),
        };
        s.history.push(p.clone());
        Ok(CheckOutcome::Snapshot {
            snapshot: ProductSnapshot {
                title: item.title,
                variant: item.variant,
                price_cents: p.price_cents,
                compare_at_cents: p.compare_at_cents,
                currency: p.currency,
                in_stock: p.in_stock,
                image_url: None,
                url: item.url,
                source: p.source,
                read_at: now,
            },
        })
    }

    fn offer_groups(&self) -> Result<Vec<OfferGroup>, String> {
        Ok(self.lock()?.groups.clone())
    }

    fn ranked_offers(&self, group: &str) -> Result<Vec<RankedOffer>, String> {
        let s = self.lock()?;
        if !s.groups.iter().any(|g| g.group == group) {
            return Err(format!("No comparison group is called {group:?}."));
        }
        Ok(rank(s.offers.iter().filter(|o| o.group == group).cloned().collect()))
    }

    fn orders(&self) -> Result<Vec<Order>, String> {
        Ok(self.lock()?.orders.clone())
    }

    fn shipments(&self) -> Result<Vec<ShipmentView>, String> {
        Ok(self.lock()?.shipments.clone())
    }

    fn add_tracking(&self, number: &str, order_key: Option<&str>) -> Result<TrackingAdded, String> {
        // The window passes the number as typed; the real backend normalises it with
        // `shop_track`, this demo roughly so.
        let number: String = number.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_uppercase();
        let number = number.as_str();
        let mut s = self.lock()?;
        if s.shipments.iter().any(|v| v.shipment.tracking_no == number) {
            return Err(format!("{number} is already tracked."));
        }
        if let Some(k) = order_key {
            if !s.orders.iter().any(|o| o.key == k) {
                return Err("That order is not in the list.".into());
            }
        }
        let carrier = detect(number).ok_or_else(|| format!("{number} does not match a UPS, USPS, FedEx, DHL or Amazon number format."))?;
        let link = carrier_link(&carrier, number);
        let id = s.id();
        s.shipments.insert(
            0,
            ShipmentView {
                shipment: Shipment {
                    id,
                    tracking_no: number.into(),
                    carrier: carrier.clone(),
                    order_key: order_key.map(str::to_string),
                    status: ShipStatus::Unknown,
                    eta: None,
                    delivered_on: None,
                    last_event: None,
                    last_checked_at: None,
                    link: link.clone(),
                },
                events: vec![],
            },
        );
        Ok(TrackingAdded { tracking_no: number.into(), carrier, link, order_key: order_key.map(str::to_string) })
    }

    fn deadlines(&self, days: u32) -> Result<Vec<Deadline>, String> {
        let (from, to) = (self.date(0), self.date(i64::from(days)));
        let mut out: Vec<Deadline> = self.lock()?.deadlines.iter().filter(|d| !d.done && d.due_on >= from && d.due_on <= to).cloned().collect();
        out.sort_by(|a, b| a.due_on.cmp(&b.due_on));
        Ok(out)
    }

    fn mark_deadline_done(&self, id: i64) -> Result<(), String> {
        let mut s = self.lock()?;
        let d = s.deadlines.iter_mut().find(|d| d.id == id).ok_or_else(|| format!("No deadline has id {id}."))?;
        d.done = true;
        Ok(())
    }

    fn mail_rows(&self) -> Result<MailRows, String> {
        let (open, away) = self.lock()?.mail.iter().cloned().partition(|r| r.away.is_none());
        Ok(MailRows { open, away })
    }

    fn mail_change(&self, id: u32, change: &MailChange) -> Result<(), String> {
        let mut s = self.lock()?;
        let r = s.mail.iter_mut().find(|r| r.id == id).ok_or_else(|| format!("there is no row {id}"))?;
        r.away = match change {
            MailChange::Done => Some("done".into()),
            MailChange::Dismiss => Some("dismissed".into()),
            MailChange::Reopen => None,
            MailChange::Snooze { until } => Some(format!("hidden until {until}")),
        };
        Ok(())
    }

    fn alerts(&self, unseen_only: bool) -> Result<Vec<Alert>, String> {
        let mut out: Vec<Alert> = self.lock()?.alerts.iter().filter(|a| !unseen_only || !a.seen).cloned().collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.at));
        Ok(out)
    }

    fn mark_alert_seen(&self, id: i64) -> Result<(), String> {
        let mut s = self.lock()?;
        let a = s.alerts.iter_mut().find(|a| a.id == id).ok_or_else(|| format!("No alert has id {id}."))?;
        a.seen = true;
        Ok(())
    }

    fn find(&self, query: &str) -> Result<Vec<FindHit>, String> {
        if query.eq_ignore_ascii_case("error") {
            return Err("The catalog search did not answer (HTTP 503).".into());
        }
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let catalog = [
            ("Gearshop", "ACME LAMP9 V2 Jar Body lamp", Some("Solid Black"), 5089, true, "https://www.gearshop.test/products/acme-lamp9-v2-jar-body"),
            ("GadgetGeek", "ACME LAMP9 V2 Jar Body lamp", Some("Solid Black"), 5900, true, "https://www.gadgetgeek.test/products/acme-lamp9-v2-jar-body"),
            ("Home Example", "Wool blanket, queen", Some("Oatmeal"), 12900, false, "https://home.example/products/wool-blanket-queen"),
            ("Kitchen Example", "Cast iron skillet, 12 in", None, 3499, true, "https://kitchen.example/product/cast-iron-skillet-12"),
            ("Shoes Example", "Trail running shoe, men's", Some("Slate / 10"), 8999, true, "https://shoes.example/products/trail-runner-2"),
        ];
        Ok(catalog
            .iter()
            .filter(|(store, title, ..)| {
                let hay = format!("{store} {title}").to_lowercase();
                words.iter().all(|w| hay.contains(w.as_str()))
            })
            .map(|(store, title, variant, price, stock, url)| FindHit {
                store_name: store.to_string(),
                product: CatalogHit {
                    title: title.to_string(),
                    variant: variant.map(str::to_string),
                    price_cents: Some(*price),
                    currency: Some("USD".into()),
                    in_stock: Some(*stock),
                    url: url.to_string(),
                    live_until_ms: self.now + 10 * 60_000,
                },
            })
            .collect())
    }

    fn keys_status(&self) -> Result<Vec<KeyStatus>, String> {
        Ok(self.lock()?.keys.clone())
    }
}
