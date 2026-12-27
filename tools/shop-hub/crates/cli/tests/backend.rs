//! The window's backend over a real (temp) database and a fake web, through the window's own
//! router. No network, no socket.

mod common;

use std::sync::Arc;

use common::*;
use shop_core::model::{AlertKind, Carrier};
use shop_hub::backend::LiveBackend;
use shop_hub::config::Config;
use shop_track::{Deps, FakeHttp, Keys, MemoryLedger, Trackers};
use shop_ui::{App, Backend, CheckOutcome, KeyStatus, NewWatch, Request};

const ORIGIN: &str = "https://quill.test";
const PAGE: &str = "https://quill.test/products/kestrel-solid-lamp";
const JS: &str = "https://quill.test/products/kestrel-solid-lamp.js";

fn backend(name: &str, web: FakeWeb) -> (LiveBackend, Arc<FakeWeb>, std::path::PathBuf) {
    let dir = tempdir(name);
    let web = Arc::new(web);
    let trackers = Arc::new(Trackers::new(
        &Keys::default(),
        Deps::new(Arc::new(FakeHttp::new()), Arc::new(shop_track::FakeClock::at(T0 as i64)), Arc::new(MemoryLedger::new())),
    ));
    let keys = vec![KeyStatus { service: "ups".into(), configured: false }];
    let b = LiveBackend::new(dir.join("shop.db"), web.clone(), Arc::new(TestClock::at(T0)), trackers, keys, Config::default()).unwrap();
    (b, web, dir)
}

fn watch(b: &LiveBackend) -> i64 {
    b.add_watch(&NewWatch {
        url: PAGE.into(),
        variant: Some("Matte Black".into()),
        target_cents: Some(5000),
        every_hours: 12,
    })
    .unwrap()
    .id
}

#[test]
fn check_now_reads_once_and_the_window_shows_it() {
    let web = FakeWeb::new().robots(ORIGIN).get(JS, vec![resp(200, &[], &product_js(4500, true))]).get(PAGE, vec![resp(200, &[], &product_page("USD"))]);
    let (b, web, dir) = backend("ui-check", web);
    let id = watch(&b);
    let CheckOutcome::Snapshot { snapshot } = b.check_now(id).unwrap() else { panic!("expected a read") };
    assert_eq!(snapshot.price_cents, Some(4500));
    assert_eq!(web.requests().len(), 3, "robots.txt, the product read, the product page once for its currency");
    assert_eq!(b.alerts(true).unwrap()[0].kind, AlertKind::BelowTarget);

    let rows = b.watchlist().unwrap();
    assert_eq!(rows[0].latest.as_ref().and_then(|p| p.price_cents), Some(4500));
    assert_eq!(rows[0].item.title, "Kestrel Solid Lamp");

    let app = App::new(Arc::new(b), 8783);
    let reply = app.route(&Request { method: "GET", url: "/api/watchlist", host: Some("127.0.0.1:8783"), ..Request::default() });
    assert_eq!(reply.status, 200, "{}", reply.body);
    let v: serde_json::Value = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(v["rows"][0]["history"][0]["price_cents"], 4500);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_bot_check_is_a_stop_not_an_error_and_the_row_says_so() {
    let web = FakeWeb::new().robots(ORIGIN).get(JS, vec![resp(403, &[], CHALLENGE)]);
    let (b, web, dir) = backend("ui-stop", web);
    let id = watch(&b);
    let CheckOutcome::Stopped { message } = b.check_now(id).unwrap() else { panic!("expected a stop") };
    assert!(message.contains("bot check"), "{message}");
    assert!(matches!(b.check_now(id).unwrap(), CheckOutcome::Stopped { .. }));
    assert_eq!(web.requests().len(), 2, "the second check sends nothing");
    let row = &b.watchlist().unwrap()[0];
    assert!(row.stopped.as_deref().is_some_and(|s| s.contains("own browser")), "{row:?}");
    assert_eq!(b.alerts(false).unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn tracking_find_keys_and_errors() {
    let (b, _web, dir) = backend("ui-misc", FakeWeb::new());
    let added = b.add_tracking("1Z5R89390357567127", None).unwrap();
    assert_eq!(added.carrier, Carrier::Ups);
    assert!(added.link.starts_with("https://www.ups.com/track"));
    assert_eq!(b.shipments().unwrap().len(), 1);
    assert!(b.add_tracking("ZZZZZZZZZZ", None).is_err());
    assert!(b.find("lamp9").unwrap_err().contains("ucp_agent_profile_url"));
    assert_eq!(b.keys_status().unwrap(), vec![KeyStatus { service: "ups".into(), configured: false }]);
    assert!(b.ranked_offers("nope").unwrap_err().contains("No comparison group"));
    assert!(b.mark_deadline_done(99).is_err());
    assert!(b.deadlines(30).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

// Review 2, #1: the window passes the number as typed (trimmed) to the same code as
// `shop track add`, so a phone number is refused there too, and nothing is stored for it.
#[test]
fn the_window_refuses_phone_numbers_and_stores_the_carriers_form() {
    let (b, _web, dir) = backend("ui-phone", FakeWeb::new());
    for typed in ["212-555-0125", "212 555 0125", " 1 212 555 0125 ", "12-34567-89012"] {
        let e = b.add_tracking(typed, None).unwrap_err();
        assert!(e.contains("does not match"), "{typed}: {e}");
    }
    // Through the window's own route as well (it trims, the backend decides).
    let app = App::new(Arc::new(b), 8783);
    let post = |body: &str| {
        app.route(&Request {
            method: "POST",
            url: "/api/track/add",
            host: Some("127.0.0.1:8783"),
            origin: Some("http://127.0.0.1:8783"),
            marker: Some("1"),
            content_type: Some("application/json"),
            fetch_site: Some("same-origin"),
            body,
        })
    };
    let refused = post(r#"{"number":"212-555-0125"}"#);
    assert!(refused.status != 200 && refused.body.contains("does not match"), "{} {}", refused.status, refused.body);
    let shipments = app.route(&Request { method: "GET", url: "/api/shipments", host: Some("127.0.0.1:8783"), ..Request::default() });
    let v: serde_json::Value = serde_json::from_str(&shipments.body).unwrap();
    assert_eq!(v["shipments"].as_array().map(Vec::len), Some(0), "{v}");

    // Real numbers: stored in the carrier's own form, whatever the grouping typed.
    for (typed, stored, carrier) in [
        ("1z5r-8939-0357-5671-27", "1Z5R89390357567127", "ups"),
        (" 1LS7119013618127-1 ", "1LS7119013618127-1", "ontrac"),
        ("7712-3456-7890", "771234567890", "fedex"),
    ] {
        let r = post(&format!(r#"{{"number":"{typed}"}}"#));
        assert_eq!(r.status, 200, "{typed}: {}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!((v["added"]["tracking_no"].as_str(), v["added"]["carrier"].as_str()), (Some(stored), Some(carrier)), "{typed}");
    }
    let _ = std::fs::remove_dir_all(dir);
}
