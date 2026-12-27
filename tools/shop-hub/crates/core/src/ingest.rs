//! Bringing data in: `orders.json` (written by Claude from the user's own receipt emails,
//! following `docs/SCAN.md`) and `offers.json` (written by a research agent or by hand).
//!
//! Rules for both:
//! - **All or nothing.** Every entry is checked and written inside one transaction; any problem
//!   refuses the whole file with a list of what to fix, and nothing is saved.
//! - **Unknown fields are refused.** That catches typos, and keeps email text (a `body`,
//!   `snippet` or `html` field) from ever reaching storage.
//! - **Idempotent.** Orders are keyed by `order:<store>:<order-no>` (made from the merchant's
//!   host and order number when the file gives no `key`), offers by (group, store, URL). The
//!   same file twice changes nothing.
//! - **Fill and update, never erase.** A field the file leaves out keeps its stored value, so a
//!   shipping email that only names the order and a tracking number does not wipe the items.
//!
//! `orders.json`:
//! ```json
//! { "version": 1, "source": "gmail-scan", "orders": [ {
//!     "merchant": "Example Store", "merchant_host": "example-store.com", "order_no": "1001",
//!     "ordered_on": "2026-11-02", "total_cents": 4999, "currency": "USD",
//!     "items": [ { "title": "Desk lamp", "qty": 1, "price_cents": 4999 } ],
//!     "return_days": 30, "return_from_delivery": true, "warranty_months": 12,
//!     "email_ref": "<message id>",
//!     "tracking": [ { "number": "1Z999AA10123456784", "carrier": "ups", "delivered_on": "2026-11-06" } ]
//! } ] }
//! ```
//!
//! `offers.json`:
//! ```json
//! { "version": 1, "group": "sample-lamp-black", "offers": [ {
//!     "store_name": "Example Store", "url": "https://example-store.com/products/lamp",
//!     "price_cents": 5089, "shipping_cents": 0, "code": "SAVE15", "code_pct_off": 15,
//!     "return_days": 30, "authorized": "maker"
//! } ] }
//! ```

use std::collections::BTreeSet;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::db::{Db, Upsert};
use crate::deadlines;
use crate::error::{invalid, Error, Result};
use crate::model::{Authorized, Carrier, Cents, Ms, Offer, Order, OrderItem, ShipStatus, Shipment};
use crate::valid;

/// The file format version this build reads.
pub const FORMAT_VERSION: u32 = 1;
/// Largest file accepted.
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Most orders in one file.
pub const MAX_ORDERS: usize = 5_000;
/// Most offers in one file.
pub const MAX_OFFERS: usize = 2_000;
/// Most tracking numbers on one order.
pub const MAX_TRACKING_PER_ORDER: usize = 50;
/// Most problems listed in one refusal.
pub const MAX_PROBLEMS_SHOWN: usize = 20;
/// The `source` orders get when the file names none.
pub const DEFAULT_ORDER_SOURCE: &str = "gmail-scan";
/// The carrier name used when neither the email nor the number says which carrier it is.
pub const UNKNOWN_CARRIER: &str = "Unknown carrier";

// ---------------------------------------------------------------------------------------------
// Carrier detection (shop_track provides the real one)
// ---------------------------------------------------------------------------------------------

/// What a [`CarrierDetect`] makes of a tracking number as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detected {
    /// The number in the form it is stored and looked up in: the carrier's own form when
    /// recognised (no spaces or grouping dashes; a dash the format needs, like LaserShip's `-1`,
    /// kept), otherwise the detector's plain tidying. One package, one stored form, however an
    /// email wrote it.
    pub number: String,
    /// The carrier and its `https://` tracking page, when recognised.
    pub carrier: Option<(Carrier, String)>,
}

/// Recognises a tracking number: its carrier, the carrier's public tracking page, and the form
/// the carrier tracks it in. `shop_track` implements this; core keeps no carrier tables of its
/// own.
pub trait CarrierDetect {
    /// Reads `written` exactly as the email wrote it (trimmed): spaces and dashes are part of what
    /// tells a phone or order number from a tracking number, so they are never removed first.
    fn detect(&self, written: &str) -> Detected;
}

impl<F: Fn(&str) -> Detected> CarrierDetect for F {
    fn detect(&self, written: &str) -> Detected {
        self(written)
    }
}

/// Recognises nothing: carriers come only from the file, and numbers are only tidied
/// ([`valid::tracking_no`]: spaces dropped, upper case, dashes kept).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoDetect;

impl CarrierDetect for NoDetect {
    fn detect(&self, written: &str) -> Detected {
        let number = valid::tracking_no("number", written).unwrap_or_else(|_| written.trim().to_string());
        Detected { number, carrier: None }
    }
}

/// A carrier from how an email or a person writes it (`UPS`, `fedex`, `U.S. Postal Service`,
/// `Amazon`...). Anything else is `Carrier::Other` with the name as given.
pub fn carrier_from_name(name: &str) -> Result<Carrier> {
    let squashed: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect();
    Ok(match squashed.as_str() {
        "" => return invalid(format!("carrier: {name:?} is not a carrier name")),
        "ups" | "unitedparcelservice" => Carrier::Ups,
        "usps" | "uspostalservice" | "unitedstatespostalservice" | "postalservice" => Carrier::Usps,
        "fedex" | "federalexpress" => Carrier::Fedex,
        "dhl" | "dhlexpress" | "dhlecommerce" => Carrier::Dhl,
        "amazon" | "amazonlogistics" | "amzl" | "amazonshipping" => Carrier::AmazonLogistics,
        "ontrac" => Carrier::Ontrac,
        _ => {
            let n = name.trim();
            valid::required_text("carrier", n, 60)?;
            Carrier::Other(n.to_string())
        }
    })
}

// ---------------------------------------------------------------------------------------------
// File shapes
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OrdersFile {
    #[serde(default)]
    version: Option<u32>,
    #[serde(default)]
    source: Option<String>,
    orders: Vec<OrderIn>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OrderIn {
    #[serde(default)]
    key: Option<String>,
    merchant: String,
    #[serde(default)]
    merchant_host: Option<String>,
    #[serde(default)]
    order_no: Option<String>,
    #[serde(default)]
    ordered_on: Option<String>,
    #[serde(default)]
    total_cents: Option<Cents>,
    #[serde(default)]
    currency: Option<String>,
    #[serde(default)]
    items: Vec<ItemIn>,
    #[serde(default)]
    return_days: Option<u32>,
    #[serde(default)]
    return_from_delivery: Option<bool>,
    #[serde(default)]
    return_note: Option<String>,
    #[serde(default)]
    warranty_months: Option<u32>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    email_ref: Option<String>,
    #[serde(default)]
    tracking: Vec<TrackingIn>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ItemIn {
    title: String,
    #[serde(default = "one")]
    qty: u32,
    #[serde(default)]
    price_cents: Option<Cents>,
}

fn one() -> u32 {
    1
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TrackingIn {
    number: String,
    #[serde(default)]
    carrier: Option<String>,
    #[serde(default)]
    status: Option<ShipStatus>,
    #[serde(default)]
    eta: Option<String>,
    #[serde(default)]
    delivered_on: Option<String>,
    #[serde(default)]
    last_event: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OffersFile {
    #[serde(default)]
    version: Option<u32>,
    #[serde(default)]
    group: Option<String>,
    #[serde(default)]
    seen_at: Option<Ms>,
    offers: Vec<OfferIn>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OfferIn {
    #[serde(default)]
    group: Option<String>,
    store_name: String,
    #[serde(default)]
    store_host: Option<String>,
    url: String,
    #[serde(default)]
    listing: String,
    price_cents: Cents,
    #[serde(default)]
    currency: Option<String>,
    #[serde(default)]
    shipping_cents: Option<Cents>,
    #[serde(default)]
    free_shipping_over_cents: Option<Cents>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    code_pct_off: Option<u8>,
    #[serde(default)]
    member_price_cents: Option<Cents>,
    #[serde(default)]
    in_stock: Option<bool>,
    #[serde(default)]
    return_days: Option<u32>,
    #[serde(default)]
    return_from_delivery: bool,
    #[serde(default)]
    return_note: String,
    #[serde(default)]
    authorized: Option<Authorized>,
    #[serde(default)]
    seen_at: Option<Ms>,
    #[serde(default)]
    notes: String,
}

// ---------------------------------------------------------------------------------------------
// Reports
// ---------------------------------------------------------------------------------------------

/// What an orders ingest did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct OrdersReport {
    pub orders_added: usize,
    pub orders_updated: usize,
    pub orders_unchanged: usize,
    pub shipments_added: usize,
    pub shipments_updated: usize,
    /// Return and warranty deadlines added or moved.
    pub deadlines_changed: usize,
    /// Things worth knowing that did not stop the ingest (no return window stated, ...).
    pub notes: Vec<String>,
}

/// What an offers ingest did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct OffersReport {
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    /// Offers skipped because the stored one was seen more recently.
    pub older: usize,
    /// The groups the file touched, by name.
    pub groups: Vec<String>,
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

/// Reads a file to ingest, refusing anything over [`MAX_FILE_BYTES`].
pub fn read_file(path: &Path) -> Result<String> {
    let meta = std::fs::metadata(path).map_err(|e| Error::Invalid(format!("cannot read {}: {e}", path.display())))?;
    if meta.len() > MAX_FILE_BYTES {
        return invalid(format!("{} is {} bytes; the limit is {MAX_FILE_BYTES}", path.display(), meta.len()));
    }
    std::fs::read_to_string(path).map_err(|e| Error::Invalid(format!("cannot read {} as UTF-8 text: {e}", path.display())))
}

fn parse<T: DeserializeOwned>(what: &str, json: &str) -> Result<T> {
    if json.len() as u64 > MAX_FILE_BYTES {
        return invalid(format!("{what}: {} bytes is over the {MAX_FILE_BYTES}-byte limit", json.len()));
    }
    let json = json.strip_prefix('\u{feff}').unwrap_or(json);
    serde_json::from_str(json).map_err(|e| Error::Invalid(format!("{what}: {e}")))
}

fn check_version(what: &str, v: Option<u32>) -> Result<()> {
    match v {
        None | Some(FORMAT_VERSION) => Ok(()),
        Some(v) => invalid(format!("{what}: version {v}, but this shop-hub reads version {FORMAT_VERSION}")),
    }
}

fn refuse(what: &str, problems: &[String]) -> Error {
    let mut msg = format!(
        "{what} has {} problem{}; nothing was saved. Fix these and run it again:",
        problems.len(),
        if problems.len() == 1 { "" } else { "s" }
    );
    for p in problems.iter().take(MAX_PROBLEMS_SHOWN) {
        msg.push_str("\n- ");
        msg.push_str(p);
    }
    if problems.len() > MAX_PROBLEMS_SHOWN {
        msg.push_str(&format!("\n- ... and {} more", problems.len() - MAX_PROBLEMS_SHOWN));
    }
    Error::Invalid(msg)
}

/// A lower-case host with any `www.` dropped, or a slug of the merchant name (`Example Store`
/// becomes `example-store`).
fn store_part(merchant: &str, merchant_host: Option<&str>) -> Result<String> {
    if let Some(h) = merchant_host {
        let h = h.trim().to_ascii_lowercase();
        let h = h.strip_prefix("www.").unwrap_or(&h).to_string();
        valid::host("merchant_host", &h)?;
        return Ok(h);
    }
    let mut slug = String::new();
    for c in merchant.trim().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_end_matches('-').chars().take(100).collect();
    let slug = slug.trim_end_matches('-').to_string();
    if slug.is_empty() {
        return invalid(format!("merchant: {merchant:?} has no letters or digits to make an order key from; add merchant_host"));
    }
    Ok(slug)
}

/// The order key for an order without one: `order:<store>:<order-no>`, or
/// `order:<store>:<date>:<total-cents>` when the receipt has no number.
pub fn order_key_for(
    merchant: &str,
    merchant_host: Option<&str>,
    order_no: Option<&str>,
    ordered_on: Option<&str>,
    total_cents: Option<Cents>,
) -> Result<String> {
    let store = store_part(merchant, merchant_host)?;
    let no: String = order_no
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '#'))
        .take(64)
        .collect();
    let key = if !no.is_empty() {
        format!("order:{store}:{no}")
    } else {
        match (ordered_on, total_cents) {
            (Some(d), Some(t)) if t >= 0 => format!("order:{store}:{d}:{t}"),
            _ => return invalid("key: the order needs an order number, or its date and total, to be told apart from others"),
        }
    };
    valid::order_key("key", &key)?;
    Ok(key)
}

fn some_text(s: Option<String>) -> Option<String> {
    s.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// `stored` with every field the file gives replaced (fill and update, never erase).
fn merge_order(stored: Option<Order>, key: String, o: OrderIn, file_source: &str) -> Order {
    let mut out = stored.unwrap_or_else(|| Order {
        id: 0,
        key: key.clone(),
        merchant: String::new(),
        merchant_host: None,
        order_no: None,
        ordered_on: None,
        total_cents: None,
        currency: "USD".into(),
        items: Vec::new(),
        return_days: None,
        return_from_delivery: true,
        return_note: String::new(),
        warranty_months: None,
        source: file_source.to_string(),
        email_ref: None,
    });
    out.key = key;
    out.merchant = o.merchant.trim().to_string();
    if let Some(h) = some_text(o.merchant_host) {
        out.merchant_host = Some(h.to_ascii_lowercase());
    }
    if let Some(n) = some_text(o.order_no) {
        out.order_no = Some(n);
    }
    if let Some(d) = some_text(o.ordered_on) {
        out.ordered_on = Some(d);
    }
    if o.total_cents.is_some() {
        out.total_cents = o.total_cents;
    }
    if let Some(c) = some_text(o.currency) {
        out.currency = c.to_ascii_uppercase();
    }
    if !o.items.is_empty() {
        out.items = o
            .items
            .into_iter()
            .map(|i| OrderItem { title: i.title.trim().to_string(), qty: i.qty, price_cents: i.price_cents })
            .collect();
    }
    if o.return_days.is_some() {
        out.return_days = o.return_days;
    }
    if let Some(b) = o.return_from_delivery {
        out.return_from_delivery = b;
    }
    if let Some(n) = some_text(o.return_note) {
        out.return_note = n;
    }
    if o.warranty_months.is_some() {
        out.warranty_months = o.warranty_months;
    }
    if let Some(s) = some_text(o.source) {
        out.source = s;
    }
    if let Some(r) = some_text(o.email_ref) {
        out.email_ref = Some(r);
    }
    out
}

/// The shipment to store for one tracking entry, merged with what is stored: the carrier's own
/// answers (status, events) win over an email's, except that an email's delivery date fills a
/// gap. `number` is the stored form; `detected` is what detection made of the number as written.
fn merge_shipment(
    stored: Option<Shipment>,
    t: TrackingIn,
    number: String,
    order_key: &str,
    detected: Option<(Carrier, String)>,
    notes: &mut Vec<String>,
) -> Result<Shipment> {
    let unknown = Carrier::Other(UNKNOWN_CARRIER.into());
    let detected = detected.filter(|(_, link)| valid::https_url("link", link).is_ok());
    let named = some_text(t.carrier).map(|n| carrier_from_name(&n)).transpose()?;
    let carrier_known = stored.as_ref().is_some_and(|s| s.carrier != unknown);
    let carrier = match (named, &detected) {
        (Some(c), _) => c,
        (None, Some((c, _))) => c.clone(),
        (None, None) => {
            if !carrier_known {
                notes.push(format!("{number}: carrier not recognised, so there is no tracking link."));
            }
            unknown.clone()
        }
    };
    let link = detected.filter(|(c, _)| *c == carrier).map(|(_, l)| l).unwrap_or_default();
    let delivered_on = some_text(t.delivered_on);
    let status = if delivered_on.is_some() { ShipStatus::Delivered } else { t.status.unwrap_or(ShipStatus::Unknown) };
    let eta = some_text(t.eta);
    let last_event = some_text(t.last_event).map(|e| valid::shorten(&e, valid::MAX_TITLE));

    let Some(mut s) = stored else {
        return Ok(Shipment {
            id: 0,
            tracking_no: number,
            carrier,
            order_key: Some(order_key.to_string()),
            status,
            eta,
            delivered_on,
            last_event,
            last_checked_at: None,
            link,
        });
    };
    if s.order_key.is_none() {
        s.order_key = Some(order_key.to_string());
    } else if s.order_key.as_deref() != Some(order_key) {
        notes.push(format!(
            "{}: already linked to {}; left there, not moved to {order_key}.",
            s.tracking_no,
            s.order_key.as_deref().unwrap_or("")
        ));
    }
    if s.carrier == unknown && carrier != unknown {
        s.carrier = carrier;
        s.link = link;
    } else if s.link.is_empty() && s.carrier == carrier {
        s.link = link;
    }
    if s.delivered_on.is_none() && delivered_on.is_some() {
        s.status = ShipStatus::Delivered;
        s.delivered_on = delivered_on;
        s.last_event = last_event.or(s.last_event);
    } else if s.status == ShipStatus::Unknown && status != ShipStatus::Unknown {
        s.status = status;
        s.last_event = last_event.or(s.last_event);
    }
    if s.eta.is_none() {
        s.eta = eta;
    }
    Ok(s)
}

// ---------------------------------------------------------------------------------------------
// Orders
// ---------------------------------------------------------------------------------------------

/// Ingests `orders.json` text (see the module docs). `detect` reads each tracking number as
/// written and gives the form it is stored in, its carrier (unless the file names the carrier)
/// and the carrier's link. Deadlines are recomputed for every order the file touches. No alerts
/// are raised: receipts are history, not news.
pub fn ingest_orders(db: &Db, json: &str, detect: &dyn CarrierDetect) -> Result<OrdersReport> {
    let file: OrdersFile = parse("orders.json", json)?;
    check_version("orders.json", file.version)?;
    if file.orders.len() > MAX_ORDERS {
        return invalid(format!("orders.json: {} orders is over the {MAX_ORDERS}-order limit", file.orders.len()));
    }
    let file_source = some_text(file.source).unwrap_or_else(|| DEFAULT_ORDER_SOURCE.to_string());

    db.atomic(|db| {
        let mut report = OrdersReport::default();
        let mut problems = Vec::new();
        let mut touched = BTreeSet::new();

        for (i, o) in file.orders.into_iter().enumerate() {
            let label = format!(
                "orders[{}] ({}{})",
                i + 1,
                valid::shorten(o.merchant.trim(), 40),
                o.order_no.as_deref().map(|n| format!(" {}", valid::shorten(n.trim(), 30))).unwrap_or_default()
            );
            let key = match some_text(o.key.clone()) {
                Some(k) => valid::order_key("key", &k).map(|_| k),
                None => order_key_for(
                    &o.merchant,
                    o.merchant_host.as_deref().map(str::trim).filter(|h| !h.is_empty()),
                    o.order_no.as_deref(),
                    o.ordered_on.as_deref().map(str::trim),
                    o.total_cents,
                ),
            };
            let key = match key {
                Ok(k) => k,
                Err(e) => {
                    problems.push(format!("{label}: {}", e.message()));
                    continue;
                }
            };
            if o.tracking.len() > MAX_TRACKING_PER_ORDER {
                problems.push(format!("{label}: more than {MAX_TRACKING_PER_ORDER} tracking numbers"));
                continue;
            }
            let mut o = o;
            let tracking = std::mem::take(&mut o.tracking);
            let order = merge_order(db.order_by_key(&key)?, key.clone(), o, &file_source);
            match db.upsert_order(&order) {
                Ok(Upsert::Inserted(_)) => report.orders_added += 1,
                Ok(Upsert::Updated(_)) => report.orders_updated += 1,
                Ok(Upsert::Unchanged(_) | Upsert::Older(_)) => report.orders_unchanged += 1,
                Err(Error::Invalid(m)) => {
                    problems.push(format!("{label}: {m}"));
                    continue;
                }
                Err(e) => return Err(e),
            }
            touched.insert(key.clone());

            for (j, t) in tracking.into_iter().enumerate() {
                let tlabel = format!("{label} tracking[{}]", j + 1);
                if let Err(e) = valid::tracking_no("number", &t.number) {
                    problems.push(format!("{tlabel}: {}", e.message()));
                    continue;
                }
                // Detection reads the number as written (a phone number's layout is part of what
                // gives it away); the package is stored in the form detection gives back.
                let Detected { number, carrier: found } = detect.detect(t.number.trim());
                let number = match valid::tracking_no("number", &number) {
                    Ok(n) => n,
                    Err(e) => {
                        problems.push(format!("{tlabel}: {}", e.message()));
                        continue;
                    }
                };
                let stored = db.shipment_by_tracking(&number)?;
                let s = match merge_shipment(stored, t, number, &key, found, &mut report.notes) {
                    Ok(s) => s,
                    Err(e) => {
                        problems.push(format!("{tlabel}: {}", e.message()));
                        continue;
                    }
                };
                if let Some(k) = &s.order_key {
                    touched.insert(k.clone());
                }
                match db.save_shipment(&s) {
                    Ok(Upsert::Inserted(_)) => report.shipments_added += 1,
                    Ok(Upsert::Updated(_)) => report.shipments_updated += 1,
                    Ok(_) => {}
                    Err(Error::Invalid(m)) => problems.push(format!("{tlabel}: {m}")),
                    Err(e) => return Err(e),
                }
            }
        }

        if !problems.is_empty() {
            return Err(refuse("orders.json", &problems));
        }
        for key in &touched {
            if db.order_by_key(key)?.is_none() {
                continue; // a shipment already linked to an order not stored yet
            }
            let r = deadlines::refresh_for_order(db, key)?;
            report.deadlines_changed += r.changed;
            report.notes.extend(r.notes);
        }
        Ok(report)
    })
}

/// [`ingest_orders`] from a file.
pub fn ingest_orders_file(db: &Db, path: &Path, detect: &dyn CarrierDetect) -> Result<OrdersReport> {
    ingest_orders(db, &read_file(path)?, detect)
}

// ---------------------------------------------------------------------------------------------
// Offers
// ---------------------------------------------------------------------------------------------

/// Ingests `offers.json` text (see the module docs). Each offer's group is its own `group` or
/// the file's; `seen_at` is the offer's, the file's, or `now`, and more than 5 minutes after
/// `now` is refused; `store_host` defaults to the URL's host; `authorized` defaults to `unknown`.
pub fn ingest_offers(db: &Db, json: &str, now: Ms) -> Result<OffersReport> {
    let file: OffersFile = parse("offers.json", json)?;
    check_version("offers.json", file.version)?;
    if file.offers.len() > MAX_OFFERS {
        return invalid(format!("offers.json: {} offers is over the {MAX_OFFERS}-offer limit", file.offers.len()));
    }
    let file_group = some_text(file.group);
    let file_seen = file.seen_at;

    db.atomic(|db| {
        let mut report = OffersReport::default();
        let mut problems = Vec::new();
        let mut groups = BTreeSet::new();
        for (i, o) in file.offers.into_iter().enumerate() {
            let label = format!("offers[{}] ({})", i + 1, valid::shorten(o.store_name.trim(), 40));
            let Some(group) = some_text(o.group).or_else(|| file_group.clone()) else {
                problems.push(format!("{label}: group: no group here or at the top of the file"));
                continue;
            };
            let url = o.url.trim().to_string();
            let store_host = match some_text(o.store_host) {
                Some(h) => h.to_ascii_lowercase(),
                None => match valid::https_url("url", &url) {
                    Ok(h) => h,
                    Err(e) => {
                        problems.push(format!("{label}: {}", e.message()));
                        continue;
                    }
                },
            };
            let offer = Offer {
                id: 0,
                group: group.clone(),
                store_name: o.store_name.trim().to_string(),
                store_host,
                url,
                listing: o.listing.trim().to_string(),
                price_cents: o.price_cents,
                currency: some_text(o.currency).unwrap_or_else(|| "USD".into()),
                shipping_cents: o.shipping_cents,
                free_shipping_over_cents: o.free_shipping_over_cents,
                code: some_text(o.code),
                code_pct_off: o.code_pct_off,
                member_price_cents: o.member_price_cents,
                in_stock: o.in_stock,
                return_days: o.return_days,
                return_from_delivery: o.return_from_delivery,
                return_note: o.return_note.trim().to_string(),
                authorized: o.authorized.unwrap_or(Authorized::Unknown),
                seen_at: o.seen_at.or(file_seen).unwrap_or(now),
                notes: o.notes.trim().to_string(),
            };
            // A future `seen_at` would outrank (and so freeze) every real later reading.
            if let Err(e) = valid::not_ahead("seen_at", offer.seen_at, now) {
                problems.push(format!("{label}: {}", e.message()));
                continue;
            }
            match db.upsert_offer(&offer) {
                Ok(Upsert::Inserted(_)) => report.added += 1,
                Ok(Upsert::Updated(_)) => report.updated += 1,
                Ok(Upsert::Unchanged(_)) => report.unchanged += 1,
                Ok(Upsert::Older(_)) => report.older += 1,
                Err(Error::Invalid(m)) => {
                    problems.push(format!("{label}: {m}"));
                    continue;
                }
                Err(e) => return Err(e),
            }
            groups.insert(group);
        }
        if !problems.is_empty() {
            return Err(refuse("offers.json", &problems));
        }
        report.groups = groups.into_iter().collect();
        Ok(report)
    })
}

/// [`ingest_offers`] from a file.
pub fn ingest_offers_file(db: &Db, path: &Path, now: Ms) -> Result<OffersReport> {
    ingest_offers(db, &read_file(path)?, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DeadlineKind;

    /// A stand-in for shop_track's detection: spaces and dashes are not part of a number, and UPS
    /// numbers start with 1Z.
    fn detect(written: &str) -> Detected {
        let number: String = written.chars().filter(|c| *c != ' ' && *c != '-').map(|c| c.to_ascii_uppercase()).collect();
        let carrier = number.starts_with("1Z").then(|| (Carrier::Ups, format!("https://www.ups.com/track?tracknum={number}")));
        Detected { number, carrier }
    }

    const ORDERS: &str = r##"{
      "version": 1,
      "source": "gmail-scan",
      "orders": [
        {
          "merchant": "Example Store", "merchant_host": "www.Example-Store.com", "order_no": "#1001",
          "ordered_on": "2026-11-02", "total_cents": 4999, "currency": "usd",
          "items": [ { "title": "Desk lamp", "price_cents": 4999 } ],
          "return_days": 30, "return_from_delivery": true, "warranty_months": 12,
          "email_ref": "<invented-1@example.com>",
          "tracking": [ { "number": "1z 999 aa1 0123456784", "delivered_on": "2026-11-06" } ]
        },
        {
          "merchant": "Sample Outfitters", "ordered_on": "2026-11-10", "total_cents": 12000,
          "items": [ { "title": "Rain jacket", "qty": 1 }, { "title": "Socks", "qty": 3 } ],
          "return_days": 60,
          "tracking": [ { "number": "9400100000000000000000", "carrier": "USPS", "status": "in-transit" } ]
        }
      ]
    }"##;

    #[test]
    fn orders_ingest_keys_links_and_deadlines() {
        let db = Db::open_in_memory().unwrap();
        let r = ingest_orders(&db, ORDERS, &detect).unwrap();
        assert_eq!((r.orders_added, r.shipments_added), (2, 2));
        assert_eq!(r.deadlines_changed, 3, "two returns and one warranty");

        let a = db.order_by_key("order:example-store.com:#1001").unwrap().unwrap();
        assert_eq!(a.merchant_host.as_deref(), Some("www.example-store.com"));
        assert_eq!((a.currency.as_str(), a.items[0].qty, a.source.as_str()), ("USD", 1, "gmail-scan"));
        let b = db.order_by_key("order:sample-outfitters:2026-11-10:12000").unwrap().unwrap();
        assert_eq!(b.items.len(), 2);
        assert!(b.return_from_delivery, "the default: most stores count from delivery");

        let ups = db.shipment_by_tracking("1Z999AA10123456784").unwrap().unwrap();
        assert_eq!(ups.carrier, Carrier::Ups);
        assert_eq!(ups.link, "https://www.ups.com/track?tracknum=1Z999AA10123456784");
        assert_eq!((ups.status, ups.delivered_on.as_deref()), (ShipStatus::Delivered, Some("2026-11-06")));
        assert_eq!(ups.order_key.as_deref(), Some(a.key.as_str()));
        let usps = db.shipment_by_tracking("9400100000000000000000").unwrap().unwrap();
        assert_eq!((usps.carrier, usps.status, usps.link.as_str()), (Carrier::Usps, ShipStatus::InTransit, ""));

        let ret = db.deadlines_for_order(&a.key).unwrap().into_iter().find(|d| d.kind == DeadlineKind::Return).unwrap();
        assert_eq!((ret.due_on.as_str(), ret.estimated), ("2026-12-06", false), "counted from delivery");
        let ret_b = db.deadlines_for_order(&b.key).unwrap();
        assert_eq!(ret_b.len(), 1);
        assert_eq!((ret_b[0].due_on.as_str(), ret_b[0].estimated), ("2027-01-09", true), "estimated from the order");

        // The same file again changes nothing.
        let again = ingest_orders(&db, ORDERS, &detect).unwrap();
        assert_eq!((again.orders_unchanged, again.orders_added, again.orders_updated), (2, 0, 0));
        assert_eq!((again.shipments_added, again.shipments_updated, again.deadlines_changed), (0, 0, 0));
    }

    #[test]
    fn a_later_email_fills_in_and_never_erases() {
        let db = Db::open_in_memory().unwrap();
        ingest_orders(&db, ORDERS, &detect).unwrap();
        // A delivery email for order B: only the key facts and the delivery date.
        let later = r#"{ "orders": [ {
            "merchant": "Sample Outfitters", "ordered_on": "2026-11-10", "total_cents": 12000,
            "tracking": [ { "number": "9400100000000000000000", "delivered_on": "2026-11-14", "last_event": "Delivered, front porch" } ]
        } ] }"#;
        let r = ingest_orders(&db, later, &detect).unwrap();
        assert_eq!((r.orders_unchanged, r.shipments_updated, r.deadlines_changed), (1, 1, 1));
        let b = db.order_by_key("order:sample-outfitters:2026-11-10:12000").unwrap().unwrap();
        assert_eq!(b.items.len(), 2, "items kept");
        assert_eq!(b.return_days, Some(60), "return window kept");
        let s = db.shipment_by_tracking("9400100000000000000000").unwrap().unwrap();
        assert_eq!((s.status, s.delivered_on.as_deref(), s.carrier.clone()), (ShipStatus::Delivered, Some("2026-11-14"), Carrier::Usps));
        let d = &db.deadlines_for_order(&b.key).unwrap()[0];
        assert_eq!((d.due_on.as_str(), d.estimated), ("2027-01-13", false));
    }

    #[test]
    fn one_bad_order_refuses_the_whole_file() {
        let db = Db::open_in_memory().unwrap();
        let bad = r#"{ "orders": [
            { "merchant": "Example Store", "merchant_host": "example-store.com", "order_no": "1", "ordered_on": "2026-11-02" },
            { "merchant": "Example Store", "merchant_host": "example-store.com", "order_no": "2", "ordered_on": "2026-02-30" },
            { "merchant": "Example Store", "merchant_host": "example-store.com", "order_no": "3",
              "tracking": [ { "number": "12" } ] },
            { "merchant": "!!!" }
        ] }"#;
        let e = ingest_orders(&db, bad, &detect).unwrap_err();
        let m = e.message();
        assert!(m.starts_with("orders.json has 3 problems; nothing was saved"), "{m}");
        assert!(m.contains("orders[2] (Example Store 2): ordered_on"), "{m}");
        assert!(m.contains("orders[3] (Example Store 3) tracking[1]"), "{m}");
        assert!(m.contains("orders[4] (!!!)"), "{m}");
        assert!(db.list_orders().unwrap().is_empty(), "the good first order was rolled back too");
        assert!(db.list_shipments().unwrap().is_empty());
    }

    #[test]
    fn email_text_and_typos_are_refused() {
        let db = Db::open_in_memory().unwrap();
        for (json, needle) in [
            (r#"{ "orders": [ { "merchant": "X Store", "order_no": "1", "body": "Hi Pat, thanks for your order" } ] }"#, "unknown field `body`"),
            (r#"{ "orders": [ { "merchant": "X Store", "order_no": "1", "retrun_days": 30 } ] }"#, "unknown field `retrun_days`"),
            (r#"{ "orders": [ { "merchant": "X Store", "order_no": "1", "items": [ { "title": "a", "snippet": "..." } ] } ] }"#, "unknown field `snippet`"),
            (r#"{ "orders": [], "html": "<p>" }"#, "unknown field `html`"),
            (r#"{ "version": 2, "orders": [] }"#, "version 2"),
            (r#"[ ]"#, "orders.json"),
            ("not json", "orders.json"),
        ] {
            let e = ingest_orders(&db, json, &NoDetect).unwrap_err();
            assert!(matches!(e, Error::Invalid(_)), "{e}");
            assert!(e.message().contains(needle), "{needle}: {e}");
        }
        // A UTF-8 byte-order mark (PowerShell's default) is fine.
        let r = ingest_orders(&db, "\u{feff}{ \"orders\": [] }", &NoDetect).unwrap();
        assert_eq!(r, OrdersReport::default());
    }

    #[test]
    fn unknown_carriers_and_keys() {
        let db = Db::open_in_memory().unwrap();
        let json = r#"{ "orders": [ { "merchant": "Example Store", "key": "order:example-store.com:77",
            "tracking": [ { "number": "AB123456789" }, { "number": "CD123456789", "carrier": "Regional Courier" } ] } ] }"#;
        let r = ingest_orders(&db, json, &NoDetect).unwrap();
        assert!(r.notes.iter().any(|n| n.contains("AB123456789") && n.contains("not recognised")), "{:?}", r.notes);
        assert_eq!(db.shipment_by_tracking("AB123456789").unwrap().unwrap().carrier, Carrier::Other(UNKNOWN_CARRIER.into()));
        assert_eq!(db.shipment_by_tracking("CD123456789").unwrap().unwrap().carrier, Carrier::Other("Regional Courier".into()));
        // A later file that names the carrier fills it in.
        let json2 = r#"{ "orders": [ { "merchant": "Example Store", "key": "order:example-store.com:77",
            "tracking": [ { "number": "AB123456789", "carrier": "fedex" } ] } ] }"#;
        ingest_orders(&db, json2, &NoDetect).unwrap();
        assert_eq!(db.shipment_by_tracking("AB123456789").unwrap().unwrap().carrier, Carrier::Fedex);

        assert_eq!(carrier_from_name("U.S. Postal Service").unwrap(), Carrier::Usps);
        assert_eq!(carrier_from_name("Amazon").unwrap(), Carrier::AmazonLogistics);
        assert!(carrier_from_name("--").is_err());
        assert_eq!(order_key_for("Example Store", None, Some("A 12"), None, None).unwrap(), "order:example-store:A12");
        assert_eq!(order_key_for("X", Some("WWW.Shop.Example.com"), Some("9"), None, None).unwrap(), "order:shop.example.com:9");
        assert!(order_key_for("X", None, None, Some("2026-11-02"), None).is_err());
        assert!(order_key_for("X", Some("not a host"), Some("1"), None, None).is_err());
    }

    // Review 2, #1: detection reads the number as the email wrote it. A phone number's spaces or
    // dashes are what tell it apart from a carrier's run of digits, so they must reach the detector.
    #[test]
    fn detection_reads_the_number_as_written() {
        let db = Db::open_in_memory().unwrap();
        let seen = std::cell::RefCell::new(Vec::new());
        let recording = |written: &str| {
            seen.borrow_mut().push(written.to_string());
            detect(written)
        };
        let json = r#"{ "orders": [ { "merchant": "Example Store", "key": "order:example-store.com:5",
            "tracking": [ { "number": "212 555 0125" }, { "number": "1z5r-8939-0357-5671-27" } ] } ] }"#;
        ingest_orders(&db, json, &recording).unwrap();
        assert_eq!(*seen.borrow(), vec!["212 555 0125", "1z5r-8939-0357-5671-27"]);
    }

    // Review 2, #2: one stored form per package, the detector's (the carrier's own) form however
    // the email wrote it, so one package is one shipment and `track refresh` finds it.
    #[test]
    fn dashed_and_spaced_numbers_are_stored_in_the_detectors_form() {
        let db = Db::open_in_memory().unwrap();
        let json = r#"{ "orders": [ { "merchant": "Example Store", "key": "order:example-store.com:6",
            "tracking": [ { "number": "1Z5R-8939-0357-5671-27" }, { "number": "1z5r 8939 0357 5671 27" } ] } ] }"#;
        let r = ingest_orders(&db, json, &detect).unwrap();
        assert_eq!((r.shipments_added, db.list_shipments().unwrap().len()), (1, 1), "one package, one shipment");
        let s = db.shipment_by_tracking("1Z5R89390357567127").unwrap().expect("stored without the grouping dashes");
        assert_eq!((s.carrier, s.link.as_str()), (Carrier::Ups, "https://www.ups.com/track?tracknum=1Z5R89390357567127"));

        // A later email that writes it another way updates the same shipment.
        let later = r#"{ "orders": [ { "merchant": "Example Store", "key": "order:example-store.com:6",
            "tracking": [ { "number": "1Z5R 8939-0357 5671-27", "delivered_on": "2026-11-14" } ] } ] }"#;
        let r = ingest_orders(&db, later, &detect).unwrap();
        assert_eq!((r.shipments_added, r.shipments_updated), (0, 1));
        assert_eq!(db.list_shipments().unwrap().len(), 1);
        assert_eq!(db.shipment_by_tracking("1Z5R89390357567127").unwrap().unwrap().delivered_on.as_deref(), Some("2026-11-14"));

        // With no detector, core only tidies (spaces, case) and keeps dashes: removing them is
        // shop_track's call, since some formats need them (LaserShip's "-1").
        let plain = r#"{ "orders": [ { "merchant": "Example Store", "key": "order:example-store.com:7",
            "tracking": [ { "number": "1ls7119013618127-1" } ] } ] }"#;
        ingest_orders(&db, plain, &NoDetect).unwrap();
        assert!(db.shipment_by_tracking("1LS7119013618127-1").unwrap().is_some());
    }

    /// When the research agent wrote `OFFERS` (an hour after its `seen_at` times).
    const OFFERS_READ_AT: Ms = 1_794_920_400_000;

    const OFFERS: &str = r#"{
      "version": 1, "group": "sample-lamp-black", "seen_at": 1794916800000,
      "offers": [
        { "store_name": "Example Store", "url": "https://www.example-store.com/products/lamp",
          "price_cents": 5089, "shipping_cents": 0, "code": "SAVE15", "code_pct_off": 15,
          "return_days": 30, "authorized": "maker" },
        { "store_name": "Dealer", "url": "https://dealer.example.net/p/lamp-black", "price_cents": 4499 },
        { "group": "sample-lamp-blue", "store_name": "Dealer", "url": "https://dealer.example.net/p/lamp-blue",
          "price_cents": 4499, "currency": "usd", "seen_at": 1794916900000 }
      ]
    }"#;

    #[test]
    fn offers_ingest_groups_defaults_and_idempotence() {
        let db = Db::open_in_memory().unwrap();
        let r = ingest_offers(&db, OFFERS, OFFERS_READ_AT).unwrap();
        assert_eq!(r.added, 3);
        assert_eq!(r.groups, vec!["sample-lamp-black", "sample-lamp-blue"]);
        let black = db.offers_in_group("sample-lamp-black").unwrap();
        let dealer = black.iter().find(|o| o.store_name == "Dealer").unwrap();
        assert_eq!((dealer.store_host.as_str(), dealer.authorized, dealer.seen_at), ("dealer.example.net", Authorized::Unknown, 1_794_916_800_000));
        assert_eq!(dealer.shipping_cents, None, "unknown shipping stays unknown");
        let maker = black.iter().find(|o| o.authorized == Authorized::Maker).unwrap();
        assert_eq!(maker.store_host, "www.example-store.com");
        assert_eq!(db.offers_in_group("sample-lamp-blue").unwrap()[0].seen_at, 1_794_916_900_000);
        let again = ingest_offers(&db, OFFERS, OFFERS_READ_AT).unwrap();
        assert_eq!((again.added, again.unchanged), (0, 3));

        // No seen_at anywhere: `now` is used.
        let json = r#"{ "offers": [ { "group": "g", "store_name": "S", "url": "https://s.example.com/p", "price_cents": 1 } ] }"#;
        ingest_offers(&db, json, 42).unwrap();
        assert_eq!(db.offers_in_group("g").unwrap()[0].seen_at, 42);
    }

    #[test]
    fn offers_seen_more_than_five_minutes_ahead_are_refused() {
        let db = Db::open_in_memory().unwrap();
        let now: Ms = 1_794_916_800_000;
        let file = |seen: Ms| {
            format!(
                r#"{{ "group": "g", "offers": [ {{ "store_name": "A", "url": "https://a.example.com/p", "price_cents": 100, "seen_at": {seen} }} ] }}"#
            )
        };
        let e = ingest_offers(&db, &file(now + 5 * 60_000 + 1), now).unwrap_err();
        let m = e.message();
        assert!(m.contains("offers[1] (A)") && m.contains("seen_at") && m.contains("ahead"), "{m}");
        assert!(db.offer_groups().unwrap().is_empty());
        // Five minutes of clock difference is fine; so is the past.
        assert_eq!(ingest_offers(&db, &file(now + 5 * 60_000), now).unwrap().added, 1);
        // A file-level seen_at is checked the same way.
        let top = r#"{ "group": "h", "seen_at": 1794917200000, "offers": [ { "store_name": "B", "url": "https://b.example.com/p", "price_cents": 1 } ] }"#;
        assert!(ingest_offers(&db, top, now).unwrap_err().message().contains("seen_at"));
    }

    #[test]
    fn bad_offers_refuse_the_file() {
        let db = Db::open_in_memory().unwrap();
        let json = r#"{ "group": "g", "offers": [
            { "store_name": "A", "url": "https://a.example.com/p", "price_cents": 100 },
            { "store_name": "B", "url": "http://b.example.com/p", "price_cents": 100 },
            { "store_name": "C", "url": "https://c.example.com/p", "store_host": "evil.example.org", "price_cents": 100 },
            { "group": "Bad Group", "store_name": "D", "url": "https://d.example.com/p", "price_cents": 100 },
            { "store_name": "E", "url": "https://e.example.com/p?tag=someone-20", "price_cents": 100 }
        ] }"#;
        let e = ingest_offers(&db, json, 1).unwrap_err();
        let m = e.message();
        assert!(m.starts_with("offers.json has 4 problems"), "{m}");
        assert!(m.contains("offers[2] (B)") && m.contains("offers[3] (C)") && m.contains("offers[4] (D)") && m.contains("offers[5] (E)"), "{m}");
        assert!(m.contains("affiliate"), "{m}");
        assert!(db.offer_groups().unwrap().is_empty());
        let no_group = r#"{ "offers": [ { "store_name": "A", "url": "https://a.example.com/p", "price_cents": 1 } ] }"#;
        assert!(ingest_offers(&db, no_group, 1).unwrap_err().message().contains("no group"));
        let typo = r#"{ "group": "g", "offers": [ { "store_name": "A", "url": "https://a.example.com/p", "price": 1 } ] }"#;
        assert!(ingest_offers(&db, typo, 1).unwrap_err().message().contains("unknown field `price`"));
    }

    #[test]
    fn files_are_read_with_a_size_limit() {
        let dir = std::env::temp_dir().join(format!("shop-core-ingest-{}-{}", std::process::id(), crate::date::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("orders.json");
        std::fs::write(&p, ORDERS).unwrap();
        let db = Db::open_in_memory().unwrap();
        assert_eq!(ingest_orders_file(&db, &p, &detect).unwrap().orders_added, 2);
        let o = dir.join("offers.json");
        std::fs::write(&o, OFFERS).unwrap();
        assert_eq!(ingest_offers_file(&db, &o, OFFERS_READ_AT).unwrap().added, 3);
        assert!(ingest_orders_file(&db, &dir.join("missing.json"), &detect).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
