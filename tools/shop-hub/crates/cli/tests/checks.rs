//! The check runner end to end, in-process: a temp data folder, invented stores behind a fake
//! web, fake clocks, recorded toasts. No network.

mod common;

use std::sync::Arc;

use common::*;
use shop_core::model::{AlertKind, DeadlineKind, ShipStatus};
use shop_core::HostStateStore;
use shop_track::QuotaLedger;

const ORIGIN: &str = "https://quill.test";
const PAGE: &str = "https://quill.test/products/kestrel-solid-lamp";
const JS: &str = "https://quill.test/products/kestrel-solid-lamp.js";

fn store(price: i64) -> FakeWeb {
    FakeWeb::new().robots(ORIGIN).get(JS, vec![resp(200, &[], &product_js(price, true))]).get(PAGE, vec![resp(200, &[], &product_page("USD"))])
}

fn kinds(rig: &Rig) -> Vec<AlertKind> {
    rig.db().list_alerts(false).unwrap().into_iter().map(|a| a.kind).collect()
}

#[test]
fn watch_add_then_check_reads_once_and_alerts_on_target() {
    let rig = Rig::new("target", store(4500));
    let added = rig.ok(&["watch", "add", PAGE, "--variant", "Matte Black", "--target", "50"]);
    assert!(added.contains("Watching item 1"), "{added}");
    assert!(added.contains("Nothing was read yet"), "{added}");
    assert!(rig.web.requests().is_empty(), "adding never reads the store");

    let out = rig.ok(&["check"]);
    assert_eq!(
        rig.web.requests(),
        vec![format!("GET {ORIGIN}/robots.txt"), format!("GET {JS}"), format!("GET {PAGE}")],
        "robots.txt, one product read, and the product page once for its currency"
    );
    assert!(out.contains("$45.00"), "{out}");
    assert!(out.contains("at or below your $50.00 target"), "{out}");
    assert!(out.contains("Toasts are not set up"), "{out}");
    assert_eq!(kinds(&rig), vec![AlertKind::BelowTarget]);

    let db = rig.db();
    let item = db.watch_item(1).unwrap();
    assert_eq!(item.title, "Kestrel Solid Lamp", "the store's title replaces the stand-in");
    assert_eq!(db.price_history(1).unwrap().len(), 1);
    let next = item.next_check_at.unwrap();
    let hours = (next - T0 as i64 - 5_000) as f64 / 3_600_000.0;
    assert!((10.7..=13.3).contains(&hours), "next check about 12 h out with jitter, got {hours}");

    let list = rig.ok(&["watch", "list", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&list).unwrap();
    assert_eq!(v[0]["latest"]["price_cents"], 4500);
}

#[test]
fn a_bot_check_stops_once_with_one_alert_and_no_retry() {
    let web = FakeWeb::new().robots(ORIGIN).get(JS, vec![resp(403, &[("server", "cloudflare")], CHALLENGE)]);
    let rig = Rig::new("botcheck", web);
    rig.ok(&["watch", "add", PAGE, "--variant", "Matte Black", "--target", "50"]);

    let out = rig.ok(&["watch", "check", "--id", "1"]);
    assert!(out.contains("stopped"), "{out}");
    assert!(out.contains("never tries to get around it"), "{out}");
    assert_eq!(rig.web.requests().len(), 2, "robots.txt and one product read, nothing retried");
    assert_eq!(kinds(&rig), vec![AlertKind::CheckStopped]);
    let alert = &rig.db().list_alerts(false).unwrap()[0];
    assert!(alert.body.contains("open the page in your own browser"), "{}", alert.body);

    // The host is left alone for a day: not due, and a forced check sends nothing.
    let host = rig.db().load_host_state("quill.test").unwrap();
    assert!(host.blocked_until_ms.unwrap() >= T0 as i64 + 23 * 3_600_000);
    let item = rig.db().watch_item(1).unwrap();
    assert!(item.next_check_at.unwrap() >= host.blocked_until_ms.unwrap(), "next check waits out the cool-down");

    rig.clock.advance(60 * 60_000);
    let again = rig.ok(&["check"]);
    assert!(again.contains("Watched items due: 0"), "{again}");
    let forced = rig.ok(&["watch", "check", "--id", "1"]);
    assert!(forced.contains("leaves it alone until"), "{forced}");
    assert_eq!(rig.web.requests().len(), 2, "no request while cooling down");
    assert_eq!(kinds(&rig), vec![AlertKind::CheckStopped], "one alert a day, not one per check");

    let list = rig.ok(&["watch", "list"]);
    assert!(list.contains("paused: quill.test showed a bot check"), "{list}");
}

#[test]
fn check_is_idempotent() {
    let rig = Rig::new("idem", store(4500));
    rig.ok(&["watch", "add", PAGE, "--target", "50"]);
    let today = shop_hub::show::local_day(T0 as i64);
    let ordered = shop_core::date::add_days(&today, -25).unwrap();
    let orders = format!(
        r#"{{"version":1,"orders":[{{"merchant":"Example Store","merchant_host":"shop.example.com","order_no":"1001",
            "ordered_on":"{ordered}","total_cents":4999,"items":[{{"title":"Desk lamp","price_cents":4999}}],
            "return_days":30,"return_from_delivery":false,
            "tracking":[{{"number":"1Z5R89390357567127"}}]}}]}}"#
    );
    let file = rig.dir.join("orders.json");
    std::fs::write(&file, orders).unwrap();
    rig.ok(&["orders", "ingest", file.to_str().unwrap()]);

    let first = rig.ok(&["check"]);
    let alerts_after_first = rig.db().list_alerts(false).unwrap();
    assert_eq!(alerts_after_first.len(), 2, "below target and a return reminder: {first}");
    assert!(alerts_after_first.iter().any(|a| a.kind == AlertKind::DeadlineSoon));
    assert!(first.contains("link only"), "no tracking keys, so no lookup: {first}");
    assert!(rig.track_http.requests().is_empty());
    let requests = rig.web.requests().len();

    rig.clock.advance(60_000);
    let second = rig.ok(&["check"]);
    assert!(second.contains("New alerts: none."), "{second}");
    assert!(second.contains("No new alerts, so no toast."), "{second}");
    assert_eq!(rig.db().list_alerts(false).unwrap().len(), 2, "no duplicate alerts");
    assert_eq!(rig.web.requests().len(), requests, "nothing was due, nothing was read");
    assert_eq!(rig.db().price_history(1).unwrap().len(), 1);
}

#[test]
fn new_alerts_become_one_toast_when_toasts_are_on() {
    let mut rig = Rig::new("toast", store(4500));
    rig.toasts = TestToasts::new(true);
    rig.ok(&["watch", "add", PAGE, "--target", "50"]);
    let out = rig.ok(&["check"]);
    assert!(out.contains("Toast shown for 1 new alert."), "{out}");
    let shown = rig.toasts.shown.lock().unwrap().clone();
    assert_eq!(shown.len(), 1);
    assert!(shown[0].title.contains("at or below your $50.00 target"), "{:?}", shown[0]);
}

#[test]
fn a_real_drop_alerts_on_a_later_check() {
    let rig = Rig::new("drop", store(5900));
    rig.ok(&["watch", "add", PAGE, "--variant", "Matte Black"]);
    rig.ok(&["watch", "check", "--id", "1"]);
    rig.web.set(JS, vec![resp(200, &[], &product_js(4900, true))]);
    rig.clock.advance(14 * 3_600_000);
    let out = rig.ok(&["check"]);
    assert!(out.contains("dropped to $49.00"), "{out}");
    assert_eq!(kinds(&rig), vec![AlertKind::PriceDrop]);
    assert_eq!(rig.web.requests().len(), 4, "robots.txt is kept for 24 h and the currency is known, so the second check is one request");
}

#[test]
fn delivery_from_a_keyed_lookup_alerts_and_starts_the_return_clock() {
    const KEY: &str = "s24-TEST-KEY-do-not-print";
    let dir_for_ledger = tempdir("ledger-db");
    let ledger = Arc::new(shop_hub::adapters::DbLedger::new(&dir_for_ledger.join("shop.db")));
    let rig = Rig::with_keys("delivered", FakeWeb::new(), Some(&format!("[ship24]\napi_key = \"{KEY}\"\n")), ledger.clone());
    let orders = r#"{"version":1,"orders":[{"merchant":"Example Store","merchant_host":"shop.example.com","order_no":"2002",
        "ordered_on":"2026-11-10","total_cents":2599,"items":[{"title":"Phone case"}],"return_days":30,"return_from_delivery":true,
        "tracking":[{"number":"9400 1112 0620 6406 2607 87"}]}]}"#;
    let file = rig.dir.join("orders.json");
    std::fs::write(&file, orders).unwrap();
    rig.ok(&["orders", "ingest", file.to_str().unwrap()]);
    let before = rig.db().deadlines_for_order("order:shop.example.com:2002").unwrap();
    let ret = before.iter().find(|d| d.kind == DeadlineKind::Return).unwrap();
    assert_eq!((ret.due_on.as_str(), ret.estimated), ("2026-12-10", true));

    rig.track_http.push(
        200,
        r#"{"data":{"trackings":[{"shipment":{"statusMilestone":"delivered","delivery":{}},
            "events":[{"status":"Delivered, In/At Mailbox","occurrenceDatetime":"2026-11-13T14:02:11","location":"SPRINGFIELD, IL","statusMilestone":"delivered"},
                      {"status":"","occurrenceDatetime":"2026-11-12T09:00:00","statusMilestone":"in_transit"}],
            "statistics":{"timestamps":{"deliveredDatetime":"2026-11-13T14:02:11"}}}]}}"#,
    );
    let out = rig.ok(&["check"]);
    assert!(out.contains("Delivered: USPS 9400111206206406260787"), "{out}");
    assert!(!out.contains(KEY), "the key is never printed");
    let reqs = rig.track_http.requests();
    assert_eq!(reqs.len(), 1);
    assert!(!reqs[0].url.contains(KEY));

    let db = rig.db();
    let s = db.shipment_by_tracking("9400111206206406260787").unwrap().unwrap();
    assert_eq!((s.status, s.delivered_on.as_deref()), (ShipStatus::Delivered, Some("2026-11-13")));
    assert_eq!(db.tracking_events(s.id).unwrap().len(), 2, "an event without words gets its status as words");
    let ret = db.deadlines_for_order("order:shop.example.com:2002").unwrap().into_iter().find(|d| d.kind == DeadlineKind::Return).unwrap();
    assert_eq!((ret.due_on.as_str(), ret.estimated), ("2026-12-13", false), "the return clock runs from delivery");
    assert_eq!(ledger.used("ship24", "2026-11"), 1, "Ship24's monthly count is kept in the database");

    // Delivered packages are not looked up again.
    let again = rig.ok(&["check"]);
    assert!(again.contains("1 delivered or returned"), "{again}");
    assert_eq!(rig.track_http.requests().len(), 1);
    drop(rig);
    let _ = std::fs::remove_dir_all(&dir_for_ledger);
}

#[test]
fn track_add_detects_the_carrier_and_says_link_only_without_keys() {
    let rig = Rig::new("trackadd", FakeWeb::new());
    let out = rig.ok(&["track", "add", "1Z5R 8939 0357 5671 27"]);
    assert!(out.contains("Added 1Z5R89390357567127: UPS"), "{out}");
    assert!(out.contains("https://www.ups.com/track?loc=en_US&tracknum=1Z5R89390357567127"), "{out}");
    assert!(out.contains("link only"), "{out}");
    let refresh = rig.ok(&["track", "refresh"]);
    assert!(refresh.contains("1 link only"), "{refresh}");
    assert!(rig.track_http.requests().is_empty());
    let e = rig.shop(&["track", "add", "NOTANUMBER1"]).unwrap_err();
    assert!(e.contains("--carrier"), "{e}");
}

#[test]
fn find_without_a_profile_says_what_to_set() {
    let rig = Rig::new("find", FakeWeb::new());
    let e = rig.shop(&["find", "lamp9", "lamp"]).unwrap_err();
    assert!(e.contains("ucp_agent_profile_url"), "{e}");
    assert!(rig.web.requests().is_empty());
}

#[test]
fn amazon_links_are_refused_before_anything_is_saved() {
    let rig = Rig::new("amazon", FakeWeb::new());
    let e = rig.shop(&["watch", "add", "https://www.amazon.com/dp/B000000000"]).unwrap_err();
    assert!(e.contains("never reads Amazon"), "{e}");
    assert!(rig.db().list_watch_items(false).unwrap().is_empty());
}

#[test]
fn a_wrong_check_digit_is_called_a_likely_typo() {
    let rig = Rig::new("checkdigit", FakeWeb::new());
    // One of UPS's own published test numbers, whose check digit does not add up.
    let e = rig.shop(&["track", "add", "1Z12345E0205271688"]).unwrap_err();
    assert!(e.contains("check digit is wrong") && e.contains("--carrier ups"), "{e}");
    let forced = rig.ok(&["track", "add", "1Z12345E0205271688", "--carrier", "ups"]);
    assert!(forced.contains("https://www.ups.com/track?loc=en_US&tracknum=1Z12345E0205271688"), "{forced}");
}

// Review 2, #1 and #2: orders.json numbers as the emails wrote them. Detection reads each number
// as written (a phone number's layout is part of what gives it away) and the package is stored
// in its carrier's own form, so writing it another way never makes a second package.
#[test]
fn ingest_reads_numbers_as_written_and_stores_the_carriers_form() {
    use shop_core::model::Carrier;
    let rig = Rig::new("ingest-forms", FakeWeb::new());
    let orders = r#"{"version":1,"orders":[{"merchant":"Example Store","merchant_host":"shop.example.com","order_no":"3003",
        "ordered_on":"2026-11-10","total_cents":2599,
        "tracking":[{"number":"1Z5R-8939-0357-5671-27"},{"number":"1z5r 8939 0357 5671 27"},{"number":"1LS7119013618127-1"},
                    {"number":"7712-3456-7890"},{"number":"212 555 0125"},{"number":"212-555-0125"}]}]}"#;
    let file = rig.dir.join("orders.json");
    std::fs::write(&file, orders).unwrap();
    let out = rig.ok(&["orders", "ingest", file.to_str().unwrap()]);
    assert!(out.contains("packages 4 added"), "{out}");

    let mut stored: Vec<(String, Carrier)> = rig.db().list_shipments().unwrap().into_iter().map(|s| (s.tracking_no, s.carrier)).collect();
    stored.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        stored,
        vec![
            ("1LS7119013618127-1".to_string(), Carrier::Ontrac),
            ("1Z5R89390357567127".to_string(), Carrier::Ups),
            ("2125550125".to_string(), Carrier::Other(shop_core::ingest::UNKNOWN_CARRIER.into())),
            ("771234567890".to_string(), Carrier::Fedex),
        ],
        "UPS without its grouping dashes, LaserShip's -1 kept, a dashed FedEx number still FedEx, a phone number no carrier's"
    );
    assert!(out.contains("2125550125: carrier not recognised"), "{out}");

    // `shop track refresh` finds a package by the number however it is typed.
    for typed in ["1z5r-8939-0357-5671-27", "1Z5R 8939 0357 5671 27", "7712-3456-7890", "1ls7119013618127-1"] {
        let refresh = rig.ok(&["track", "refresh", typed]);
        assert!(refresh.contains("1 link only"), "{typed}: {refresh}");
    }
    assert!(rig.shop(&["track", "refresh", "1Z5R89390357567128"]).unwrap_err().contains("not tracked"));
    assert!(rig.track_http.requests().is_empty());

    // The same file again changes nothing.
    let again = rig.ok(&["orders", "ingest", file.to_str().unwrap()]);
    assert!(again.contains("packages 0 added, 0 updated"), "{again}");
    assert_eq!(rig.db().list_shipments().unwrap().len(), 4);
}

/// A config.toml with an agent profile, so `shop find` may ask the catalog.
fn with_profile(rig: &Rig) {
    std::fs::write(rig.dir.join("config.toml"), "ucp_agent_profile_url = \"https://me.test/shop-hub-agent.json\"\n").unwrap();
}

const CATALOG: &str = "https://catalog.shopify.com/api/ucp/mcp";

// Review 2, #8: the catalog does not always name a currency, and `shop find` never guesses one.
#[test]
fn find_says_currency_not_stated_instead_of_guessing_usd() {
    let answer = r#"{"jsonrpc":"2.0","id":1,"result":{"structuredContent":{"products":[
        {"id":"p1","title":"Kestrel Lamp","url":"https://quill.test/products/kestrel","price_range":{"min":{"amount":5999},"max":{"amount":6499}}},
        {"id":"p2","title":"Hawk Lamp","url":"https://lamp.test/products/hawk","price_range":{"min":{"amount":4500}}},
        {"id":"p3","title":"Owl Lamp","url":"https://owl.test/products/owl","price_range":{"min":{"amount":3900,"currency":"CAD"}}}]}}}"#;
    let rig = Rig::new("find-currency", FakeWeb::new().post(CATALOG, vec![resp(200, &[("content-type", "application/json")], answer)]));
    with_profile(&rig);
    let out = rig.ok(&["find", "lamp"]);
    assert!(out.contains("Kestrel Lamp  59.99 to 64.99 (currency not stated)"), "{out}");
    assert!(out.contains("Hawk Lamp  45.00 (currency not stated)"), "{out}");
    assert!(out.contains("Owl Lamp  39.00 CAD"), "{out}");
    assert!(!out.contains('$'), "no currency is guessed: {out}");
}

// Review 2, #8: a target is in the store's currency, which is known once an item has been read.
#[test]
fn targets_show_in_the_items_own_currency() {
    let web = FakeWeb::new().robots(ORIGIN).get(JS, vec![resp(200, &[], &product_js(4500, true))]).get(PAGE, vec![resp(200, &[], &product_page("CAD"))]);
    let rig = Rig::new("target-currency", web);
    let added = rig.ok(&["watch", "add", PAGE, "--variant", "Matte Black", "--target", "50"]);
    assert!(added.contains("target: 50.00 in the store's currency"), "{added}");
    assert!(!added.contains('$'), "the currency is not known before the first read: {added}");
    let before = rig.ok(&["watch", "list"]);
    assert!(before.contains("target 50.00 in the store's currency") && !before.contains('$'), "{before}");

    rig.ok(&["check"]);
    let list = rig.ok(&["watch", "list"]);
    assert!(list.contains("45.00 CAD") && list.contains("target 50.00 CAD"), "{list}");
    assert!(!list.contains('$'), "{list}");
}

// Review 2, #10: a store's title can hold tabs, newlines and control characters. It is cleaned
// before it is saved, and a title that can't be saved never stops `shop check` or the items after it.
#[test]
fn a_messy_store_title_is_cleaned_and_never_stops_the_run() {
    const HAWK_PAGE: &str = "https://lamp.test/products/hawk-lamp";
    const HAWK_JS: &str = "https://lamp.test/products/hawk-lamp.js";
    let messy = product_js(4500, true).replace("\"Kestrel Solid Lamp\"", r#""  Kestrel\tSolid\nLamp\u0007\r\n""#);
    assert!(messy.contains(r"\t"), "the fixture has the tab");
    let hawk = r#"{"id":7002,"title":"Hawk Lamp","handle":"hawk-lamp","variants":[
        {"id":70021,"title":"Default Title","option1":"Default Title","price":3900,"compare_at_price":null,"available":true}]}"#;
    let web = FakeWeb::new()
        .robots(ORIGIN)
        .get(JS, vec![resp(200, &[], &messy)])
        .get(PAGE, vec![resp(200, &[], &product_page("USD"))])
        .robots("https://lamp.test")
        .get(HAWK_JS, vec![resp(200, &[], hawk)])
        .get(HAWK_PAGE, vec![resp(200, &[], &product_page("USD"))]);
    let rig = Rig::new("messy-title", web);
    rig.ok(&["watch", "add", PAGE, "--variant", "Matte Black"]);
    rig.ok(&["watch", "add", HAWK_PAGE]);

    let out = rig.ok(&["check"]);
    assert!(out.contains("Watched items due: 2 (2 read"), "{out}");
    let db = rig.db();
    let kestrel = db.watch_item(1).unwrap();
    assert_eq!(kestrel.title, "Kestrel Solid Lamp");
    assert!(kestrel.next_check_at.is_some_and(|t| t > T0 as i64), "rescheduled");
    assert_eq!(db.watch_item(2).unwrap().title, "Hawk Lamp", "the item after it was read too");
    assert!(db.watch_item(2).unwrap().next_check_at.is_some_and(|t| t > T0 as i64));
}

#[test]
fn today_has_packages_by_tomorrow_and_the_weeks_deadlines() {
    let rig = Rig::new("today", FakeWeb::new());
    assert_eq!(rig.ok(&["today", "--json"]).trim(), "[]");
    let day = shop_hub::show::local_day(T0 as i64);
    let on = |n: i64| shop_core::date::add_days(&day, n).unwrap();
    let order = |no: &str, item: &str, back: i64, number: &str| {
        format!(
            r#"{{"merchant":"Example Store","merchant_host":"shop.example.com","order_no":"{no}","ordered_on":"{}","items":[{{"title":"{item}"}}],
            "return_days":30,"return_from_delivery":false,"tracking":[{{"number":"{number}"}}]}}"#,
            on(-back)
        )
    };
    let orders = [
        order("1", "Desk lamp", 25, "9400 1112 0620 6406 2607 87"), // return in 5 days
        order("2", "Socks", 5, "1Z5R89390357567127"),               // return in 25 days
    ];
    let file = rig.dir.join("orders.json");
    std::fs::write(&file, format!(r#"{{"version":1,"orders":[{}]}}"#, orders.join(","))).unwrap();
    rig.ok(&["orders", "ingest", file.to_str().unwrap()]);
    let rows = || -> Vec<(String, String)> {
        let v: Vec<serde_json::Value> = serde_json::from_str(&rig.ok(&["today", "--json"])).unwrap();
        v.iter().map(|r| (r["due"].as_str().unwrap().into(), r["text"].as_str().unwrap().into())).collect()
    };
    let lamp = (on(5), "Return Desk lamp to Example Store".to_string());
    assert_eq!(rows(), std::slice::from_ref(&lamp));

    let db = rig.db();
    let put = |status, eta: Option<i64>, checked_hours_ago: i64| {
        let mut s = db.shipment_by_tracking("1Z5R89390357567127").unwrap().unwrap();
        (s.status, s.eta, s.last_checked_at) = (status, eta.map(on), Some(T0 as i64 - checked_hours_ago * 3_600_000));
        db.save_shipment(&s).unwrap();
        rows()
    };
    let arrives = |n: i64| vec![(on(n), "Arriving: Socks".to_string()), lamp.clone()];
    assert_eq!(put(ShipStatus::InTransit, Some(1), 100), arrives(1));
    assert_eq!(put(ShipStatus::InTransit, Some(2), 1), std::slice::from_ref(&lamp));
    assert_eq!(put(ShipStatus::OutForDelivery, None, 1), arrives(0));
    assert_eq!(put(ShipStatus::OutForDelivery, None, 50), std::slice::from_ref(&lamp), "an old status says nothing about today");
    assert_eq!(put(ShipStatus::Exception, None, 1)[0].1, "Delivery problem: Socks");
    assert_eq!(put(ShipStatus::Delivered, Some(0), 1), std::slice::from_ref(&lamp));
}
