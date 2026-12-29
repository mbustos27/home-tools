//! The real `shop` program with a temp `SHOP_HUB_DATA_DIR`. Only commands that make no request
//! are run here (the check runner's store reads are tested in-process with a fake web). Toasts
//! go to the `SHOP_HUB_TOAST_FILE` hook, so the registry is never touched.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::tempdir;

/// Environment variables that would change what a run sees; each child gets none of them.
const SCRUB: &[&str] = &[
    "SHOP_HUB_SHIP24_KEY",
    "SHOP_HUB_DHL_KEY",
    "SHOP_HUB_FEDEX_CLIENT_ID",
    "SHOP_HUB_FEDEX_CLIENT_SECRET",
    "SHOP_HUB_UPS_CLIENT_ID",
    "SHOP_HUB_UPS_CLIENT_SECRET",
    "EBAY_CLIENT_ID",
    "EBAY_CLIENT_SECRET",
];

struct Run {
    code: i32,
    out: String,
    err: String,
}

fn shop_env(dir: &Path, args: &[&str], extra: &[(&str, &str)]) -> Run {
    let mut c = Command::new(env!("CARGO_BIN_EXE_shop"));
    for v in SCRUB {
        c.env_remove(v);
    }
    c.env("SHOP_HUB_DATA_DIR", dir).env("SHOP_HUB_TOAST_FILE", dir.join("toasts.jsonl")).env("BUY_CHECK_HOME", dir.join("buy-check")).env("INBOX_LEDGER_HOME", dir.join("inbox-ledger"));
    for (k, v) in extra {
        c.env(k, v);
    }
    let o = c.args(args).output().expect("run shop");
    Run { code: o.status.code().unwrap_or(-1), out: String::from_utf8_lossy(&o.stdout).into_owned(), err: String::from_utf8_lossy(&o.stderr).into_owned() }
}

fn shop(dir: &Path, args: &[&str]) -> Run {
    shop_env(dir, args, &[])
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let r = shop(dir, args);
    assert_eq!(r.code, 0, "shop {args:?}\nstdout: {}\nstderr: {}", r.out, r.err);
    r.out
}

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The LAMP9 offers seen on 2026-11-17, as a research agent would write them.
const LAMP9: &str = r#"{
  "version": 1,
  "group": "lamp9-solid-black",
  "seen_at": 1794916800000,
  "offers": [
    { "store_name": "Gearshop.test", "url": "https://www.gearshop.test/products/acme-lamp9-solid-body-lamp",
      "listing": "ACME LAMP9 Solid Body lamp, black", "price_cents": 5089, "code": "BF2026", "code_pct_off": 15,
      "free_shipping_over_cents": 15000, "return_days": 30, "authorized": "unknown" },
    { "store_name": "Harbor Supply", "url": "https://www.harborsupply.test/products/acme-lamp9-solid-body-lamp",
      "price_cents": 5900, "member_price_cents": 4168, "return_days": 2, "return_note": "48 hours" },
    { "store_name": "Bright City", "url": "https://www.brightcity.test/products/lamp9-solid-4-part-body-desk-lamp-3-25-inch",
      "price_cents": 5900, "member_price_cents": 4168, "free_shipping_over_cents": 5000, "return_days": 4 },
    { "store_name": "GadgetGeek", "url": "https://gadgetgeek.test/products/bright-lamp9-v2-solid-body-2-2-lamp",
      "price_cents": 5900, "shipping_cents": 0, "return_days": 30 },
    { "store_name": "ACME", "url": "https://acme.test/product/lamp9-solid-body-lamp/",
      "price_cents": 5900, "return_days": 30, "authorized": "maker" },
    { "store_name": "LampStop", "url": "https://lampstop.test/products/acme-lamp9-solid-body-lamp",
      "price_cents": 5900, "free_shipping_over_cents": 5000, "return_days": 2 }
  ]
}"#;

#[test]
fn offers_import_then_ranked_show_lamp9() {
    let d = Dir(tempdir("bin-offers"));
    let file = d.0.join("offers.json");
    std::fs::write(&file, LAMP9).unwrap();
    let out = ok(&d.0, &["offers", "import", file.to_str().unwrap()]);
    assert!(out.contains("6 added"), "{out}");
    let again = ok(&d.0, &["offers", "import", file.to_str().unwrap()]);
    assert!(again.contains("0 added, 0 updated, 6 unchanged"), "importing twice changes nothing: {again}");

    // $59.00 delivered (known shipping) ranks before $43.26 plus shipping shown only at checkout.
    let show = ok(&d.0, &["offers", "show", "lamp9-solid-black"]);
    let fourth = show.lines().find(|l| l.starts_with(" 4.")).unwrap();
    assert!(fourth.contains("Gearshop.test") && fourth.contains("$43.26 + shipping"), "{show}");
    assert!(fourth.contains("code BF2026 15% off"), "{show}");
    assert!(show.contains("not shown until checkout"), "{show}");

    let json: serde_json::Value = serde_json::from_str(&ok(&d.0, &["offers", "show", "lamp9-solid-black", "--json"])).unwrap();
    let stores: Vec<&str> = json.as_array().unwrap().iter().map(|r| r["offer"]["store_name"].as_str().unwrap()).collect();
    let known: Vec<&str> = stores[..3].to_vec();
    assert!(known.contains(&"GadgetGeek") && known.contains(&"Bright City") && known.contains(&"LampStop"), "{stores:?}");
    assert!(json.as_array().unwrap()[..3].iter().all(|r| r["plus_shipping"] == false), "{stores:?}");
    assert_eq!(stores[3], "Gearshop.test");
    assert_eq!(json[3]["total_cents"], 4326);
    assert_eq!(json[3]["plus_shipping"], true);
    assert_eq!(&stores[4..], &["ACME", "Harbor Supply"], "the maker's store first among the rest");
    let groups = ok(&d.0, &["offers", "groups"]);
    assert!(groups.contains("lamp9-solid-black  (6 offers)"), "{groups}");
}

/// A test number from UPS's Tracking API documentation (one of the published ones whose check digit
/// is valid; several others, like 1Z12345E0205271688, fail the UPS check digit).
const UPS_TEST: &str = "1Z12345E6605272234";

fn orders_json(ordered_on: &str) -> String {
    format!(
        r#"{{"version":1,"source":"gmail-scan","orders":[{{
            "merchant":"Example Store","merchant_host":"www.shop.example.com","order_no":"1001",
            "ordered_on":"{ordered_on}","total_cents":4999,"currency":"USD",
            "items":[{{"title":"Desk lamp","qty":1,"price_cents":4999}}],
            "return_days":30,"return_from_delivery":true,"warranty_months":12,
            "email_ref":"<invented-message-id@example.com>",
            "tracking":[{{"number":"{UPS_TEST}"}}]}}]}}"#
    )
}

#[test]
fn orders_ingest_with_a_ups_number_gives_carrier_link_and_return_deadline() {
    let d = Dir(tempdir("bin-orders"));
    let today = shop_core::date::today_local();
    let ordered = shop_core::date::add_days(&today, -3).unwrap();
    let file = d.0.join("orders.json");
    std::fs::write(&file, orders_json(&ordered)).unwrap();
    let out = ok(&d.0, &["orders", "ingest", file.to_str().unwrap()]);
    assert!(out.contains("orders 1 added"), "{out}");
    assert!(out.contains("packages 1 added"), "{out}");

    let tracks: serde_json::Value = serde_json::from_str(&ok(&d.0, &["track", "list", "--json"])).unwrap();
    assert_eq!(tracks[0]["tracking_no"], UPS_TEST);
    assert_eq!(tracks[0]["carrier"], "ups");
    assert_eq!(tracks[0]["link"], format!("https://www.ups.com/track?loc=en_US&tracknum={UPS_TEST}"));
    assert_eq!(tracks[0]["order_key"], "order:shop.example.com:1001");

    let list = ok(&d.0, &["orders", "list"]);
    assert!(list.contains("package UPS 1Z12345E6605272234"), "{list}");
    assert!(list.contains("return by"), "{list}");
    assert!(list.contains("estimated from the order date"), "{list}");

    let due = shop_core::date::add_days(&ordered, 30).unwrap();
    let dl: serde_json::Value = serde_json::from_str(&ok(&d.0, &["deadlines", "--days", "60", "--json"])).unwrap();
    let ret = dl["upcoming"].as_array().unwrap().iter().find(|x| x["kind"] == "return").unwrap();
    assert_eq!(ret["due_on"], due);
    assert_eq!(ret["estimated"], true);

    // deadlines done
    let id = ret["id"].as_i64().unwrap().to_string();
    let done = ok(&d.0, &["deadlines", "done", &id]);
    assert!(done.contains(&format!("Deadline {id} marked done")), "{done}");
    let dl: serde_json::Value = serde_json::from_str(&ok(&d.0, &["deadlines", "--days", "60", "--json"])).unwrap();
    assert!(dl["upcoming"].as_array().unwrap().iter().all(|x| x["kind"] != "return"), "{dl}");
    let missing = shop(&d.0, &["deadlines", "done", "999"]);
    assert_eq!(missing.code, 1);
    assert!(missing.err.contains("not found"), "{}", missing.err);

    // The same file again changes nothing.
    let again = ok(&d.0, &["orders", "ingest", file.to_str().unwrap()]);
    assert!(again.contains("orders 0 added, 0 updated, 1 unchanged"), "{again}");
}

#[test]
fn orders_with_email_text_are_refused_whole() {
    let d = Dir(tempdir("bin-refuse"));
    let file = d.0.join("orders.json");
    std::fs::write(&file, r#"{"version":1,"orders":[{"merchant":"Example Store","order_no":"1","body":"Hi there"}]}"#).unwrap();
    let r = shop(&d.0, &["orders", "ingest", file.to_str().unwrap()]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("unknown field `body`"), "{}", r.err);
    assert_eq!(ok(&d.0, &["orders", "list", "--json"]).trim(), "[]");
}

#[test]
fn keys_status_never_prints_values() {
    let d = Dir(tempdir("bin-keys"));
    let secrets = ["ship24-FILE-SECRET-1111", "ups-FILE-ID-2222", "ups-FILE-SECRET-3333", "dhl-ENV-SECRET-4444", "ebay-ENV-ID-5555", "ebay-ENV-SECRET-6666"];
    std::fs::write(
        d.0.join("keys.toml"),
        format!("[ship24]\napi_key = \"{}\"\n[ups]\nclient_id = \"{}\"\nclient_secret = \"{}\"\n", secrets[0], secrets[1], secrets[2]),
    )
    .unwrap();
    let env = [("SHOP_HUB_DHL_KEY", secrets[3]), ("EBAY_CLIENT_ID", secrets[4]), ("EBAY_CLIENT_SECRET", secrets[5])];
    for args in [&["keys", "status"][..], &["keys", "status", "--json"][..]] {
        let r = shop_env(&d.0, args, &env);
        assert_eq!(r.code, 0, "{}", r.err);
        for s in secrets {
            assert!(!r.out.contains(s) && !r.err.contains(s), "{s} leaked in {args:?}:\n{}\n{}", r.out, r.err);
        }
    }
    let r = shop_env(&d.0, &["keys", "status", "--json"], &env);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    let set = |name: &str| v["keys"].as_array().unwrap().iter().find(|k| k["service"] == name).unwrap()["configured"].as_bool().unwrap();
    assert!(set("ship24") && set("ups") && set("dhl") && set("ebay"));
    assert!(!set("fedex"));
    assert_eq!(v["keys_file_exists"], true);

    // A broken keys.toml is named, never quoted.
    std::fs::write(d.0.join("keys.toml"), format!("[ship24\napi_key = \"{}\"\n", secrets[0])).unwrap();
    let r = shop(&d.0, &["keys", "status"]);
    assert_eq!(r.code, 0);
    assert!(r.out.contains("not valid TOML"), "{}", r.out);
    assert!(!r.out.contains(secrets[0]) && !r.err.contains(secrets[0]));
}

#[test]
fn check_twice_adds_no_duplicate_alerts_and_toasts_once() {
    let d = Dir(tempdir("bin-check"));
    let today = shop_core::date::today_local();
    // Ordered 25 days ago with a 30-day window from the order: due in 5 days, so one reminder.
    let ordered = shop_core::date::add_days(&today, -25).unwrap();
    let file = d.0.join("orders.json");
    std::fs::write(&file, orders_json(&ordered).replace("\"return_from_delivery\":true", "\"return_from_delivery\":false")).unwrap();
    ok(&d.0, &["orders", "ingest", file.to_str().unwrap()]);

    let off = ok(&d.0, &["check"]);
    assert!(off.contains("Return window closes in 5 days"), "{off}");
    assert!(off.contains("Toasts are not set up"), "{off}");
    assert!(off.contains("1 link only"), "{off}");
    let second = ok(&d.0, &["check"]);
    assert!(second.contains("New alerts: none."), "{second}");

    // With toasts on (the test hook, not the registry), a new alert becomes one toast.
    assert!(ok(&d.0, &["toasts", "register"]).contains("test hook"));
    assert!(ok(&d.0, &["toasts", "status"]).contains("Toasts are on"));
    ok(&d.0, &["alerts", "seen", "all"]);
    let order2 = orders_json(&ordered).replace("\"order_no\":\"1001\"", "\"order_no\":\"1002\"").replace(UPS_TEST, "1Z5R89390357567127");
    std::fs::write(&file, order2.replace("\"return_from_delivery\":true", "\"return_from_delivery\":false")).unwrap();
    ok(&d.0, &["orders", "ingest", file.to_str().unwrap()]);
    let on = ok(&d.0, &["check"]);
    assert!(on.contains("Toast shown for 1 new alert."), "{on}");
    let toasts = std::fs::read_to_string(d.0.join("toasts.jsonl")).unwrap();
    assert_eq!(toasts.lines().count(), 1, "{toasts}");
    assert!(toasts.contains("Return window closes in 5 days"), "{toasts}");
    let quiet = ok(&d.0, &["check"]);
    assert!(quiet.contains("No new alerts, so no toast."), "{quiet}");
    assert_eq!(std::fs::read_to_string(d.0.join("toasts.jsonl")).unwrap().lines().count(), 1);

    let alerts: serde_json::Value = serde_json::from_str(&ok(&d.0, &["alerts", "--all", "--json"])).unwrap();
    assert_eq!(alerts.as_array().unwrap().len(), 2, "one reminder per order, never repeated");
    assert!(ok(&d.0, &["toasts", "unregister"]).contains("test hook: removed"));
    assert!(ok(&d.0, &["toasts", "status"]).contains("Toasts are off"));
}

#[test]
fn watch_add_list_and_rm_make_no_requests() {
    let d = Dir(tempdir("bin-watch"));
    let out = ok(&d.0, &["watch", "add", "https://gadgetgeek.test/products/bright-lamp9-v2-solid-body-2-2-lamp?utm_source=x", "--variant", "Matte Black", "--target", "50"]);
    assert!(out.contains("Watching item 1: bright lamp9 v2 solid body 2 2 lamp"), "{out}");
    assert!(out.contains("link: https://gadgetgeek.test/products/bright-lamp9-v2-solid-body-2-2-lamp\n"), "tracking query dropped: {out}");
    assert!(out.contains("target: 50.00 in the store's currency"), "no currency is guessed before the first read: {out}");
    let dup = shop(&d.0, &["watch", "add", "https://gadgetgeek.test/products/bright-lamp9-v2-solid-body-2-2-lamp", "--variant", "matte black"]);
    assert_eq!(dup.code, 1);
    assert!(dup.err.contains("already watched as item 1"), "{}", dup.err);
    let list = ok(&d.0, &["watch", "list"]);
    assert!(list.contains("not read yet") && list.contains("next check: due now"), "{list}");
    assert!(ok(&d.0, &["watch", "rm", "1"]).contains("Stopped watching item 1"));
    assert!(ok(&d.0, &["watch", "list"]).contains("Nothing is watched"));
    assert!(ok(&d.0, &["watch", "list", "--all"]).contains("not watched any more"));
    let bad = shop(&d.0, &["watch", "add", "https://gadgetgeek.test/products/x", "--every", "1"]);
    assert_eq!(bad.code, 1);
    assert!(bad.err.contains("--every must be 6 to 720"), "{}", bad.err);
}

/// Buy Check, Gift Check and Resale Search answer as `shop gear`, `shop gift` and `shop resale`, each on its own data folder.
#[test]
fn the_other_shopping_tools_run_as_commands() {
    let dir = tempdir("more");
    let shop = |args: &[&str]| {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_shop"));
        c.env("APPDATA", &dir).env("LOCALAPPDATA", &dir).env("USERPROFILE", &dir).env("HOME", &dir).env("SHOP_HUB_DATA_DIR", &dir);
        let o = c.args(args).output().unwrap();
        (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    };
    for (args, says) in [
        (&["gear", "help"][..], "detect [--apply]"),
        (&["gift", "help"][..], "recipient add"),
        (&["resale", "--help"][..], "shop resale"),
    ] {
        let (ok, text) = shop(args);
        assert!(ok && text.contains(says), "{args:?}: {text}");
    }
    let (ok, text) = shop(&["gift", "recipient", "add", "Sam", "--budget", "40"]);
    assert!(ok, "{text}");
    assert!(shop(&["gift", "recipient", "list"]).1.contains("Sam"));
    assert!(dir.join("gift-check").join("gift.db").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
