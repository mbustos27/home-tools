//! Operations shared by the commands and the window: making a watch item from a link, adding a
//! tracking number, and saying why an item's checks are paused.

use std::borrow::Cow;

use shop_core::deadlines;
use shop_core::ingest::carrier_from_name;
use shop_core::model::{Cents, Ms, ShipStatus, Shipment, StoreKind, WatchItem, MIN_CHECK_HOURS};
use shop_core::valid::{self, MAX_CHECK_HOURS};
use shop_core::{Db, HostStateStore};
use shop_sources::read::{normalize_url, route_for};
use shop_sources::Route;
use shop_track::{detect_best, tracking_url, Confidence, Match};

use crate::show;

/// Query parameters that only track where a click came from. Dropped from watched links (a
/// variant id and anything else the store needs stays).
const TRACKING_PARAMS: &[&str] = &["fbclid", "gclid", "msclkid", "mc_cid", "mc_eid", "_pos", "_sid", "_ss", "srsltid"];

fn is_tracking_param(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("utm_") || TRACKING_PARAMS.contains(&n.as_str()) || valid::AFFILIATE_PARAMS.contains(&n.as_str())
}

/// The link as watched: https, no fragment, no click-tracking or affiliate parameters.
pub fn clean_link(raw: &str) -> Result<url::Url, String> {
    let mut u = normalize_url(raw).map_err(|s| s.to_string())?;
    let kept: Vec<(String, String)> = u.query_pairs().filter(|(k, _)| !is_tracking_param(k)).map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    if kept.is_empty() {
        u.set_query(None);
    } else {
        u.query_pairs_mut().clear().extend_pairs(kept);
    }
    Ok(u)
}

/// A readable stand-in title from the link (`bright lamp9 v2 solid body 2 2 lamp`), used
/// until the first read gives the store's own title.
pub fn title_from_url(link: &str) -> String {
    let Ok(u) = url::Url::parse(link) else { return valid::shorten(link, 120) };
    let seg = u.path_segments().and_then(|mut s| s.rfind(|x| !x.is_empty()).map(str::to_string)).unwrap_or_default();
    let seg = seg.trim_end_matches(".js").trim_end_matches(".json").trim_end_matches(".html");
    let words: Vec<&str> = seg.split(['-', '_', '+', ' ']).filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return u.host_str().unwrap_or("product").to_string();
    }
    valid::shorten(&words.join(" "), 120)
}

/// A new watch item from what the user typed. No request is made: the first check reads it.
/// Amazon and eBay links are refused here, with what to do instead.
pub fn new_watch_item(raw_url: &str, variant: Option<&str>, target_cents: Option<Cents>, every_hours: u32, now: Ms) -> Result<WatchItem, String> {
    let u = clean_link(raw_url)?;
    let kind = match route_for(&u, None).map_err(|s| s.to_string())? {
        Route::Shopify { .. } => StoreKind::Shopify,
        Route::Woo { .. } => StoreKind::WooCommerce,
        Route::Page => StoreKind::Other,
    };
    if !(MIN_CHECK_HOURS..=MAX_CHECK_HOURS).contains(&every_hours) {
        return Err(format!("--every must be {MIN_CHECK_HOURS} to {MAX_CHECK_HOURS} hours (one product read at most every {MIN_CHECK_HOURS} hours)"));
    }
    if target_cents.is_some_and(|t| t <= 0) {
        return Err("the target must be above zero".into());
    }
    let url = u.to_string();
    let item = WatchItem {
        id: 0,
        title: title_from_url(&url),
        store_host: u.host_str().unwrap_or("").to_ascii_lowercase(),
        url,
        kind,
        variant: variant.map(str::trim).filter(|v| !v.is_empty()).map(str::to_string),
        target_cents,
        alert_on_restock: true,
        check_every_hours: every_hours,
        next_check_at: None,
        added_at: now,
        notes: String::new(),
        active: true,
    };
    valid::watch_item(&item).map_err(|e| e.message().to_string())?;
    Ok(item)
}

/// What [`add_tracking`] saved.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackingSaved {
    pub shipment: Shipment,
    /// The format the number matched (`UPS`, `USPS IMpb N`, ...), when detected.
    pub format: Option<String>,
    pub confidence: Option<Confidence>,
    /// False when the number was already stored (then only gaps were filled).
    pub new: bool,
    pub notes: Vec<String>,
}

/// A tracking number as shop_track should read it: as written, except that dashes joining groups
/// of four digits from the left (`7712-3456-7890`, `1234-5678-90`) become the spaces carriers
/// print there. shop_track takes any dash between digits for a phone or order number's layout;
/// those are never grouped in fours (`212-555-0125`, eBay's `12-34567-89012`, Amazon's
/// `112-1234567-1234567`), so it still refuses them.
fn as_carriers_print(written: &str) -> Cow<'_, str> {
    let w = written.trim();
    let groups: Vec<&str> = w.split('-').collect();
    let fours = groups.len() >= 3
        && groups.iter().all(|g| !g.is_empty() && g.bytes().all(|b| b.is_ascii_digit()))
        && groups[..groups.len() - 1].iter().all(|g| g.len() == 4)
        && groups[groups.len() - 1].len() <= 4;
    if fours {
        Cow::Owned(groups.join(" "))
    } else {
        Cow::Borrowed(w)
    }
}

/// shop_track's best match for a tracking number as written (see [`as_carriers_print`]): typed in
/// the window or `shop track add`, or from an email in `orders ingest`.
pub fn detect_written(written: &str) -> Option<Match> {
    detect_best(&as_carriers_print(written))
}

/// The form a tracking number is stored and looked up in, so one package has one row however it
/// was written: the matched format's own form (spaces and grouping dashes gone, LaserShip's `-1`
/// piece suffix kept, a USPS routing prefix dropped), or `shop_track::normalize` when nothing
/// matched.
pub fn stored_number(written: &str, detected: Option<&Match>) -> String {
    match detected {
        Some(m) => m.normalized.clone(),
        None => shop_track::normalize(written),
    }
}

/// Saves a typed tracking number: the carrier from the number (or `carrier`, when given) and the
/// carrier's public tracking page. No request is made.
pub fn add_tracking(db: &Db, raw_number: &str, order_key: Option<&str>, carrier: Option<&str>) -> Result<TrackingSaved, String> {
    let number = valid::tracking_no("number", raw_number).map_err(|e| e.message().to_string())?;
    // Detection sees the number as typed: a phone or order number layout (212-555-0125) is lost
    // once the dashes are dropped.
    let detected = detect_written(raw_number);
    // What gets stored: the carrier's own form of the number.
    let stored = stored_number(raw_number, detected.as_ref());
    let (carrier, link, format, confidence) = match carrier.map(str::trim).filter(|c| !c.is_empty()) {
        Some(name) => {
            let c = carrier_from_name(name).map_err(|e| e.message().to_string())?;
            let m = detected.filter(|m| m.carrier == c);
            let link = m.as_ref().and_then(|m| m.url.clone()).or_else(|| tracking_url(&c, &stored)).unwrap_or_default();
            (c, link, m.as_ref().map(|m| m.format_name.to_string()), m.map(|m| m.confidence))
        }
        None => {
            if detected.is_none() {
                if let Some(near) = shop_track::detect(&as_carriers_print(raw_number)).into_iter().find(|m| m.check_digit_ok == Some(false)) {
                    return Err(format!(
                        "{number} has the shape of a {} number, but its check digit is wrong, so it may have a typo. \
                         Check it; if it is right as typed, add it with: shop track add {number} --carrier {}",
                        near.format_name,
                        shop_core::alerts::carrier_name(&near.carrier).to_ascii_lowercase().replace(' ', "-")
                    ));
                }
            }
            let m = detected.ok_or_else(|| {
                format!(
                    "{number} does not match a UPS, USPS, FedEx, DHL, Amazon, OnTrac or international (S10) number format. \
                     If you know the carrier, add it with: shop track add {number} --carrier <name>"
                )
            })?;
            let link = m.url.clone().or_else(|| tracking_url(&m.carrier, &m.normalized)).unwrap_or_default();
            (m.carrier.clone(), link, Some(m.format_name.to_string()), Some(m.confidence))
        }
    };
    let number = valid::tracking_no("number", &stored).map_err(|e| e.message().to_string())?;
    let mut notes = Vec::new();
    let order_key = order_key.map(str::trim).filter(|k| !k.is_empty());
    if let Some(k) = order_key {
        valid::order_key("order", k).map_err(|e| e.message().to_string())?;
        if db.order_by_key(k).map_err(|e| e.to_string())?.is_none() {
            notes.push(format!("No order {k} is stored yet; the number is linked to it for when it is ingested."));
        }
    }
    if link.is_empty() {
        notes.push("This carrier has no public tracking page shop-hub knows of.".into());
    }
    if confidence == Some(Confidence::Low) {
        notes.push("The number's shape is plain, so the carrier is a guess; check it on the carrier's page.".into());
    }
    let existing = db.shipment_by_tracking(&number).map_err(|e| e.to_string())?;
    let new = existing.is_none();
    let shipment = match existing {
        None => Shipment {
            id: 0,
            tracking_no: number.clone(),
            carrier,
            order_key: order_key.map(str::to_string),
            status: ShipStatus::Unknown,
            eta: None,
            delivered_on: None,
            last_event: None,
            last_checked_at: None,
            link,
        },
        Some(mut s) => {
            notes.push(format!("{number} was already tracked; only missing details were filled in."));
            match (s.order_key.as_deref(), order_key) {
                (None, Some(k)) => s.order_key = Some(k.to_string()),
                (Some(old), Some(k)) if old != k => notes.push(format!("It stays linked to {old}, not {k}.")),
                _ => {}
            }
            if s.link.is_empty() {
                s.link = link;
            }
            s
        }
    };
    db.save_shipment(&shipment).map_err(|e| e.to_string())?;
    let shipment = db.shipment_by_tracking(&number).map_err(|e| e.to_string())?.ok_or("the shipment was not saved")?;
    if let Some(k) = shipment.order_key.as_deref() {
        if db.order_by_key(k).map_err(|e| e.to_string())?.is_some() {
            deadlines::refresh_for_order(db, k).map_err(|e| e.to_string())?;
        }
    }
    Ok(TrackingSaved { shipment, format, confidence, new, notes })
}

/// Why checks for `item` are paused right now (a bot check, or a store's "wait until"), if they
/// are.
pub fn stopped_note(db: &Db, item: &WatchItem, now: Ms) -> Option<String> {
    // Pauses are kept per site (www. and the bare host share one), as shop_sources stores them.
    let host = shop_sources::site_key_of(&item.url).unwrap_or_else(|| item.store_host.clone());
    let h = db.load_host_state(&host).ok()?;
    if let Some(until) = h.blocked_until_ms.filter(|t| *t > now) {
        let why = h.blocked_why.as_deref().unwrap_or("a bot check");
        return Some(format!(
            "{host} showed a bot check ({why}). shop-hub leaves it alone until {} and never tries to get around it; open the page in your own browser.",
            show::local_time(until)
        ));
    }
    if let Some(until) = h.retry_not_before_ms.filter(|t| *t > now) {
        return Some(format!("{host} asked shop-hub to wait until {}; the next check comes after that.", show::local_time(until)));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_lose_click_tracking_but_keep_the_variant() {
        let u = clean_link("http://gadgetgeek.test/products/lamp9?utm_source=x&variant=123&fbclid=abc#reviews").unwrap();
        assert_eq!(u.as_str(), "https://gadgetgeek.test/products/lamp9?variant=123");
        assert_eq!(clean_link("https://shop.example.com/p/a?utm_medium=y").unwrap().as_str(), "https://shop.example.com/p/a");
    }

    #[test]
    fn stand_in_titles_come_from_the_link() {
        assert_eq!(
            title_from_url("https://gadgetgeek.test/products/bright-lamp9-v2-solid-body-2-2-lamp"),
            "bright lamp9 v2 solid body 2 2 lamp"
        );
        assert_eq!(title_from_url("https://acme.test/product/lamp9-solid-body-lamp/"), "lamp9 solid body lamp");
        assert_eq!(title_from_url("https://shop.example.com/"), "shop.example.com");
    }

    #[test]
    fn watch_items_are_typed_by_their_link_and_amazon_is_refused() {
        let i = new_watch_item("https://gadgetgeek.test/products/bright-lamp9-v2-solid-body-2-2-lamp", Some(" Matte Black "), Some(5000), 12, 1).unwrap();
        assert_eq!((i.kind, i.store_host.as_str(), i.variant.as_deref()), (StoreKind::Shopify, "gadgetgeek.test", Some("Matte Black")));
        assert_eq!(new_watch_item("https://acme.test/product/lamp9-solid-body-lamp/", None, None, 12, 1).unwrap().kind, StoreKind::WooCommerce);
        assert_eq!(new_watch_item("https://shop.example.com/item/42", None, None, 12, 1).unwrap().kind, StoreKind::Other);
        let e = new_watch_item("https://www.amazon.com/dp/B000000000", None, None, 12, 1).unwrap_err();
        assert!(e.contains("never reads Amazon"), "{e}");
        assert!(new_watch_item("https://shop.example.com/x", None, None, 2, 1).unwrap_err().contains("--every"));
        assert!(new_watch_item("https://shop.example.com/x", None, Some(0), 12, 1).is_err());
    }

    #[test]
    fn a_site_pause_shows_for_www_items_too() {
        let db = Db::open_in_memory().unwrap();
        let item = new_watch_item("https://www.shop.example.com/products/x", None, None, 12, 1).unwrap();
        let mut h = db.load_host_state("shop.example.com").unwrap();
        h.blocked_until_ms = Some(10_000_000);
        h.blocked_why = Some("a bot check".into());
        db.save_host_state(&h).unwrap();
        let note = stopped_note(&db, &item, 1_000).expect("the site's pause applies to the www. item");
        assert!(note.contains("bot check"), "{note}");
        assert_eq!(crate::runner::next_after_stop_for_tests(&db, &item, 5_000), 10_000_000);
    }

    #[test]
    fn typed_tracking_numbers_are_stored_in_their_carriers_form() {
        let db = Db::open_in_memory().unwrap();
        let ups = add_tracking(&db, "1z5r-8939-0357-5671-27", None, None).unwrap();
        assert_eq!(ups.shipment.tracking_no, "1Z5R89390357567127", "dashes typed between groups are not part of a UPS number");
        assert!(db.shipment_by_tracking("1Z5R89390357567127").unwrap().is_some());
        let ls = add_tracking(&db, "1LS7119013618127-1", None, None).unwrap();
        assert_eq!(ls.shipment.tracking_no, "1LS7119013618127-1", "LaserShip's -1 piece suffix stays");
    }

    #[test]
    fn tracking_numbers_get_carrier_and_link_or_a_clear_refusal() {
        let db = Db::open_in_memory().unwrap();
        let s = add_tracking(&db, "1Z5R 8939 0357 5671 27", None, None).unwrap();
        assert!(s.new);
        assert_eq!(s.shipment.tracking_no, "1Z5R89390357567127");
        assert_eq!(s.shipment.carrier, shop_core::model::Carrier::Ups);
        assert!(s.shipment.link.starts_with("https://www.ups.com/track"));
        let again = add_tracking(&db, "1Z5R89390357567127", Some("order:shop.example.com:1001"), None).unwrap();
        assert!(!again.new);
        assert_eq!(again.shipment.order_key.as_deref(), Some("order:shop.example.com:1001"));
        assert!(again.notes.iter().any(|n| n.contains("No order")));
        let e = add_tracking(&db, "HELLO12345", None, None).unwrap_err();
        assert!(e.contains("--carrier"), "{e}");
        let forced = add_tracking(&db, "HELLO12345", None, Some("Royal Mail")).unwrap();
        assert_eq!(forced.shipment.carrier, shop_core::model::Carrier::Other("Royal Mail".into()));
        assert_eq!(forced.shipment.link, "");
        // A phone or order number is not taken for a tracking number (finding #10).
        for n in ["212-555-0125", "12-34567-89012"] {
            assert!(add_tracking(&db, n, None, None).unwrap_err().contains("--carrier"), "{n}");
        }
    }
}
