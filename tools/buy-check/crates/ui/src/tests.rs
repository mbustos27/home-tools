use super::*;

const HOST: Option<&str> = Some("127.0.0.1:8772");
const JSON: Option<&str> = Some("application/json");

/// Every test uses a temporary data folder, never the real one.
fn app() -> App {
    static HOME: std::sync::Once = std::sync::Once::new();
    HOME.call_once(|| {
        let home = std::env::temp_dir().join(format!("buy-check-ui-tests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("personal")).unwrap();
        std::fs::write(
            home.join("personal").join("setup.toml"),
            "[[gear]]\nname=\"PC\"\nkind=\"computer\"\nports=[\"usb-c-10gbps\"]\n\n[[gear]]\nname=\"A\"\nkind=\"drive\"\nform_factor=\"2.5\"\ninterface=\"sata\"\ncapacity_gb=1000\nqty=2\n",
        )
        .unwrap();
        std::env::set_var("BUY_CHECK_HOME", &home);
    });
    App::new(Edition::Personal, 8772)
}

fn home() -> PathBuf {
    let _ = app();
    PathBuf::from(std::env::var_os("BUY_CHECK_HOME").unwrap())
}

#[test]
fn check_and_save_use_the_temp_folder() {
    let item = r#"{"item":{"title":"Box","category":"drive-enclosure","bays":4,"bay_size":"3.5","bay_interface":"sata",
        "connection":"usb-c-10gbps","power":"included","includes":["USB-C to USB-C cable"],"price":50,"shipping":0,
        "seller":"Amazon.com","condition":"new","notes":"","asin":""},"save":true}"#;
    let r = post("/api/check", item);
    assert_eq!(r.status, 200, "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["needs"][0]["kind"], "bracket-2.5-to-3.5");
    assert_eq!(v["needs"][0]["qty"], 2);
    assert!(v["saved"].as_str().unwrap().starts_with(home().to_str().unwrap()));
    // A bad item is a 400 with a message, not a crash.
    assert_eq!(post("/api/check", r#"{"item":{"title":"x","revisions":[{"model":"A","max_drive_tb":0}]}}"#).status, 400);
}

#[test]
fn record_writes_model_and_asin_to_the_temp_ledger() {
    let r = post("/api/record", r#"{"event":"bought","title":"Enclosure","model":"D4-100200A","asin":"B0EXAMPL01","qty":1}"#);
    assert_eq!(r.status, 200, "{}", r.body);
    let ledger = std::fs::read_to_string(home().join("personal").join("ledger.jsonl")).unwrap();
    assert!(ledger.contains("\"model\":\"D4-100200A\"") && ledger.contains("B0EXAMPL01"));
}

const EXT: &str = "chrome-extension://abcdefghijklmnopabcdefghijklmnop";

#[test]
fn extensions_must_be_allowed_and_only_reach_page_check() {
    let a = app();
    let page = r#"{"page":{"site":"amazon","url":"https://www.amazon.com/dp/B0EXAMPL01","title":"DOCKMATE 4-Bay Hard Drive Enclosure 10Gbps USB-C for 2.5/3.5 inch SATA","price":"$106.19","shipping":"FREE delivery"}}"#;
    let post_ext = |path: &str, body: &str| a.route("POST", path, HOST, Some("1"), JSON, Some(EXT), body);

    // Not paired yet: refused, asked to pair, and shown to the window.
    let r = post_ext("/api/page-check", page);
    assert_eq!(r.status, 403);
    assert!(r.body.contains("\"pair\":true"));
    let state: Value = serde_json::from_str(&a.route("GET", "/api/state", HOST, None, None, None, "").body).unwrap();
    assert_eq!(state["pending_extensions"][0], "abcdefghijklmnopabcdefghijklmnop");

    // The extension can't approve itself, or use any other endpoint.
    assert_eq!(post_ext("/api/pair", r#"{"id":"abcdefghijklmnopabcdefghijklmnop","allow":true}"#).status, 403);
    assert_eq!(post_ext("/api/record", r#"{"event":"bought","title":"x"}"#).status, 403);

    // The window allows it; now page checks work and the result is remembered for the window.
    assert_eq!(a.route("POST", "/api/pair", HOST, Some("1"), JSON, Some("http://127.0.0.1:8772"), r#"{"id":"abcdefghijklmnopabcdefghijklmnop","allow":true}"#).status, 200);
    let r = post_ext("/api/page-check", page);
    assert_eq!(r.status, 200, "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["item"]["bays"], 4);
    assert_eq!(v["needs"][0]["kind"], "bracket-2.5-to-3.5");
    assert!(v["read"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains("both 2.5")));
    let last: Value = serde_json::from_str(&a.route("GET", "/api/last-page", HOST, None, None, None, "").body).unwrap();
    assert_eq!(last["item"]["title"], v["item"]["title"]);

    // Even paired, it can't read your gear, history or the last page.
    for path in ["/api/state", "/api/last-page", "/api/report?name=x"] {
        assert_eq!(a.route("GET", path, HOST, None, None, Some(EXT), "").status, 403, "{path}");
    }
    assert_eq!(a.route("GET", "/api/state", HOST, None, None, Some("https://evil.example"), "").status, 403);

    // Removing it in the window stops it again.
    let window_post = |path: &str, body: &str| a.route("POST", path, HOST, Some("1"), JSON, Some("http://127.0.0.1:8772"), body);
    assert_eq!(window_post("/api/pair", r#"{"id":"abcdefghijklmnopabcdefghijklmnop","allow":false}"#).status, 200);
    assert_eq!(post_ext("/api/page-check", page).status, 403);
    assert_eq!(window_post("/api/pair", r#"{"id":"abcdefghijklmnopabcdefghijklmnop","allow":true}"#).status, 200, "it asked again, so it can be allowed again");

    // Still no other endpoints, and malformed ids or other schemes stay out.
    assert_eq!(post_ext("/api/check", r#"{"item":{"title":"x"}}"#).status, 403);
    assert_eq!(a.route("POST", "/api/page-check", HOST, Some("1"), JSON, Some("moz-extension://abc"), page).status, 403);
    assert_eq!(a.route("POST", "/api/page-check", HOST, Some("1"), JSON, Some("chrome-extension://short"), page).status, 403);
}

#[test]
fn products_that_arent_gear_get_nothing_to_check() {
    let page = r#"{"page":{"site":"amazon","url":"https://www.amazon.com/dp/B0H69Z26Q6","title":"Narrow Towel Storage for Bathroom - 3-Tier Towel Rack","price":"$26.99","shipping":"FREE delivery","seller":"SWTY HOME US","ships_from":"Amazon"}}"#;
    let r = post("/api/page-check", page);
    assert_eq!(r.status, 200, "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["verdict"]["key"], "none");
    assert!(v["needs"].as_array().unwrap().is_empty());
    assert!(v["findings"].as_array().unwrap().iter().all(|f| f["level"] != "question"), "{}", v["findings"]);
    assert_eq!(v["landed"], 26.99);
}

#[test]
fn oversized_pages_are_refused() {
    let big = format!(r#"{{"page":{{"url":"https://www.amazon.com/dp/B0EXAMPL01","title":"{}"}}}}"#, "x".repeat(3000));
    assert_eq!(post("/api/page-check", &big).status, 400);
}

#[test]
fn origin_null_is_refused_and_no_origin_needs_the_marker() {
    let a = app();
    let body = r#"{"url":"https://www.amazon.com/dp/B0EXAMPL01"}"#;
    assert_eq!(a.route("POST", "/api/link", HOST, Some("1"), JSON, Some("null"), body).status, 403);
    assert_eq!(a.route("POST", "/api/link", HOST, None, JSON, None, body).status, 403);
}

fn post(path: &str, body: &str) -> Reply {
    app().route("POST", path, HOST, Some("1"), JSON, Some("http://127.0.0.1:8772"), body)
}

#[test]
fn page_and_assets_are_served_with_their_types() {
    let a = app();
    assert_eq!(a.route("GET", "/", HOST, None, None, None, "").content_type, "text/html; charset=utf-8");
    assert!(a.route("GET", "/app.js", HOST, None, None, None, "").content_type.starts_with("text/javascript"));
    assert!(a.route("GET", "/style.css", HOST, None, None, None, "").content_type.starts_with("text/css"));
    assert_eq!(a.route("GET", "/nope", HOST, None, None, None, "").status, 404);
}

#[test]
fn other_hosts_are_refused() {
    // A DNS-rebinding page arrives with its own host name.
    let r = app().route("GET", "/api/state", Some("evil.example:8772"), None, None, None, "");
    assert_eq!(r.status, 421);
    assert_eq!(app().route("GET", "/", None, None, None, None, "").status, 421);
    assert_eq!(app().route("GET", "/", Some("localhost:8772"), None, None, None, "").status, 200);
    assert_eq!(app().route("GET", "/", Some("127.0.0.1:9999"), None, None, None, "").status, 421);
}

#[test]
fn posts_need_the_marker_json_and_our_origin() {
    let a = app();
    let body = r#"{"url":"https://www.amazon.com/dp/B0EXAMPL01"}"#;
    // A form on another site can't set custom headers or a JSON type without a preflight.
    assert_eq!(a.route("POST", "/api/link", HOST, None, JSON, None, body).status, 403);
    assert_eq!(a.route("POST", "/api/link", HOST, Some("1"), Some("text/plain"), None, body).status, 403);
    assert_eq!(a.route("POST", "/api/link", HOST, Some("1"), JSON, Some("https://evil.example"), body).status, 403);
    assert_eq!(a.route("POST", "/api/link", HOST, Some("1"), JSON, Some("http://127.0.0.1:8772"), body).status, 200);
    assert_eq!(a.route("DELETE", "/api/link", HOST, Some("1"), JSON, None, body).status, 405);
}

#[test]
fn link_cleaning_and_ebay_detection() {
    let r = post("/api/link", r#"{"url":"https://www.amazon.com/x/dp/B0EXAMPL01?tag=a-20"}"#);
    let v: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["url"], "https://www.amazon.com/dp/B0EXAMPL01");
    assert_eq!(v["asin"], "B0EXAMPL01");
    assert_eq!(v["ebay"], false);
    let v: Value = serde_json::from_str(&post("/api/link", r#"{"url":"ebay.com/itm/315123456789"}"#).body).unwrap();
    assert_eq!(v["ebay"], true);
    assert_eq!(post("/api/link", r#"{"url":"javascript:alert(1)"}"#).status, 400);
}

#[test]
fn blank_form_fields_read_as_unknown() {
    let v = clean_item(json!({"title":" Box ","price":null,"seller":"","bays":4,"includes":[]}));
    assert_eq!(v, json!({"title":"Box","bays":4,"includes":[]}));
}

#[test]
fn record_validates_input() {
    assert_eq!(post("/api/record", r#"{"event":"stole","title":"x"}"#).status, 400);
    assert_eq!(post("/api/record", r#"{"event":"bought","title":"  "}"#).status, 400);
    assert_eq!(post("/api/record", r#"{"event":"bought","title":"x","qty":0}"#).status, 400);
    assert_eq!(post("/api/record", r#"{"event":"bought","title":"x","card":"1234"}"#).status, 400);
}

#[test]
fn reports_are_only_served_by_listed_name() {
    let a = app();
    for q in ["name=..%2F..%2Fsetup.toml", "name=../ledger.jsonl", "name=C%3A%5CWindows%5Cwin.ini", ""] {
        let r = a.route("GET", &format!("/api/report?{q}"), HOST, None, None, None, "");
        assert_eq!(r.status, 400, "{q}");
    }
}

#[test]
fn percent_decoding() {
    assert_eq!(decode("2026-10-24-a%20b+c.md"), "2026-10-24-a b c.md");
    assert_eq!(decode("100%"), "100%");
    assert_eq!(decode("%zz"), "%zz");
}

fn hit(title: &str, price: f64, ship: Option<f64>, auction: bool) -> buy_check_ebay::map::Hit {
    buy_check_ebay::map::Hit {
        item_number: None,
        title: title.into(),
        price: Some(price),
        shipping: ship,
        condition: "new".into(),
        seller: "s".into(),
        feedback: None,
        location: None,
        auction,
        has_variations: false,
        url: None,
    }
}

#[test]
fn compare_keeps_the_same_model_and_sorts_by_total() {
    let hits = vec![
        hit("DOCKMATE D4-100200A 4 bay", 99.0, Some(15.0), false),
        hit("DOCKMATE D4 100200A enclosure", 104.0, Some(0.0), false),
        hit("DOCKMATE D4-100200C (other revision)", 80.0, Some(0.0), false),
        hit("D4-100200A auction", 50.0, Some(0.0), true),
        hit("Some other enclosure", 40.0, Some(0.0), false),
    ];
    let same = same_model_cheapest_first(hits, &norm_id("D4-100200A"));
    let titles: Vec<_> = same.iter().map(|h| h.title.as_str()).collect();
    assert_eq!(titles, ["DOCKMATE D4 100200A enclosure", "DOCKMATE D4-100200A 4 bay"]);
}

#[test]
fn compare_explains_when_it_cant() {
    let r = post("/api/page-compare", r#"{"item":{"title":"Towel rack"}}"#);
    let v: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["available"], false);
    assert!(v["reason"].as_str().unwrap().contains("No model number"));
    if std::env::var_os("EBAY_CLIENT_ID").is_none() {
        let r = post("/api/page-compare", r#"{"item":{"title":"Box","model":"D4-100200A"}}"#);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert!(v["reason"].as_str().unwrap().contains("eBay keys"), "{v}");
    }
}

#[test]
fn pasted_text_fills_the_form_and_the_check_uses_it() {
    let text = "DOCKMATE 4-bay hard drive enclosure\n$60\nCondition\nUsed - good\nFits 3.5 inch SATA drives, USB-C 10Gbps. Comes with power adapter and USB-C cable\nPat Example\nJoined Facebook in 2012";
    let r = post("/api/paste", &json!({ "text": text, "url": "" }).to_string());
    assert_eq!(r.status, 200, "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!((v["item"]["price"].as_f64(), v["item"]["condition"].as_str()), (Some(60.0), Some("used")));
    // What the reader returns goes straight into the check, as the window sends it.
    let c: Value = serde_json::from_str(&post("/api/check", &json!({ "item": v["item"] }).to_string()).body).unwrap();
    assert_eq!(c["needs"][0]["kind"], "bracket-2.5-to-3.5", "{c}");
    // Too little or too much text is a message, not a crash.
    assert_eq!(post("/api/paste", r#"{"text":" "}"#).status, 400);
    // An allowed extension still can't use it.
    assert_eq!(app().route("POST", "/api/paste", HOST, Some("1"), JSON, Some(EXT), "{}").status, 403);
    let l: Value = serde_json::from_str(&post("/api/link", r#"{"url":"https://www.facebook.com/marketplace/item/123/?ref=search&tracking=abc"}"#).body).unwrap();
    assert_eq!(l["url"], "https://www.facebook.com/marketplace/item/123/");
    assert_eq!(l["seller"], "a private seller on Facebook");
}
