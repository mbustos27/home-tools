use super::*;
use crate::fake::FakeBackend;
use std::io::Write;
use std::net::TcpStream;
use std::time::Duration;

const PORT: u16 = 8783;
const HOST: Option<&str> = Some("127.0.0.1:8783");
const OURS: Option<&str> = Some("http://127.0.0.1:8783");
const JSON: Option<&str> = Some("application/json");

/// Every test gets its own invented data; nothing touches a disk or the network.
fn app() -> App {
    App::new(Arc::new(FakeBackend::new()), PORT)
}

fn get(a: &App, url: &str) -> Reply {
    a.route(&Request { method: "GET", url, host: HOST, ..Default::default() })
}

/// A POST exactly as the window's own page sends it.
fn post(a: &App, url: &str, body: &str) -> Reply {
    a.route(&Request {
        method: "POST",
        url,
        host: HOST,
        origin: OURS,
        marker: Some("1"),
        content_type: JSON,
        fetch_site: Some("same-origin"),
        body,
    })
}

fn body(r: &Reply) -> Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body))
}

fn error(r: &Reply) -> String {
    body(r)["error"].as_str().unwrap_or_default().to_string()
}

// ------------------------------------------------------------------------------- request checks

#[test]
fn other_hosts_are_refused() {
    let a = app();
    // A DNS-rebinding page arrives with its own host name.
    for host in [Some("evil.example:8783"), Some("evil.example"), Some("127.0.0.1:9999"), Some("127.0.0.1"), Some("0.0.0.0:8783"), None] {
        for url in ["/", "/app.js", "/api/watchlist", "/api/keys"] {
            let r = a.route(&Request { method: "GET", url, host, ..Default::default() });
            assert_eq!(r.status, 421, "{host:?} {url}");
        }
    }
    let r = a.route(&Request { method: "POST", url: "/api/alert/seen", host: Some("evil.example:8783"), origin: OURS, marker: Some("1"), content_type: JSON, body: r#"{"id":1}"#, ..Default::default() });
    assert_eq!(r.status, 421);
    assert_eq!(get(&a, "/").status, 200);
    assert_eq!(a.route(&Request { method: "GET", url: "/", host: Some("localhost:8783"), ..Default::default() }).status, 200);
    assert_eq!(a.route(&Request { method: "GET", url: "/", host: Some("LOCALHOST:8783"), ..Default::default() }).status, 200);
}

#[test]
fn api_reads_refuse_other_origins_and_cross_site_requests() {
    let a = app();
    let read = |origin: Option<&str>, site: Option<&str>| a.route(&Request { method: "GET", url: "/api/watchlist", host: HOST, origin, fetch_site: site, ..Default::default() }).status;
    assert_eq!(read(Some("https://www.gearshop.test"), None), 403, "a store page cannot read the API");
    assert_eq!(read(Some("null"), None), 403, "a sandboxed or file page cannot either");
    assert_eq!(read(Some("http://127.0.0.1:9999"), None), 403, "another local port is another origin");
    assert_eq!(read(Some("https://127.0.0.1:8783"), None), 403, "another scheme is another origin");
    assert_eq!(read(None, Some("cross-site")), 403, "an <img> or <script> from another site carries no Origin but is marked cross-site");
    assert_eq!(read(None, Some("same-site")), 403);
    assert_eq!(read(None, Some("same-origin")), 200);
    assert_eq!(read(None, Some("none")), 200, "typed in the address bar");
    assert_eq!(read(OURS, Some("same-origin")), 200);
    assert_eq!(read(Some("http://localhost:8783"), None), 200);
    assert_eq!(read(None, None), 200, "the command line and old browsers send neither");
    // The page itself may be opened from a link anywhere; it holds no data.
    assert_eq!(a.route(&Request { method: "GET", url: "/", host: HOST, fetch_site: Some("cross-site"), ..Default::default() }).status, 200);
}

#[test]
fn posts_need_the_marker_a_json_body_and_our_origin() {
    let a = app();
    let b = r#"{"id":1}"#;
    let try_post = |marker: Option<&str>, ctype: Option<&str>, origin: Option<&str>, site: Option<&str>| {
        a.route(&Request { method: "POST", url: "/api/alert/seen", host: HOST, origin, marker, content_type: ctype, fetch_site: site, body: b }).status
    };
    assert_eq!(try_post(None, JSON, OURS, None), 403, "no marker");
    assert_eq!(try_post(Some("0"), JSON, OURS, None), 403, "wrong marker");
    assert_eq!(try_post(Some("yes"), JSON, OURS, None), 403, "wrong marker");
    assert_eq!(try_post(Some("1"), Some("text/plain"), OURS, None), 403, "a plain form post");
    assert_eq!(try_post(Some("1"), Some("application/x-www-form-urlencoded"), OURS, None), 403);
    assert_eq!(try_post(Some("1"), Some("multipart/form-data; boundary=x"), OURS, None), 403);
    assert_eq!(try_post(Some("1"), Some("application/jsonp"), OURS, None), 403);
    assert_eq!(try_post(Some("1"), None, OURS, None), 403, "no content type");
    assert_eq!(try_post(Some("1"), JSON, Some("https://evil.example"), None), 403, "foreign origin");
    assert_eq!(try_post(Some("1"), JSON, Some("null"), None), 403);
    assert_eq!(try_post(Some("1"), JSON, None, None), 403, "every browser POST carries an Origin; one without is not from the page");
    assert_eq!(try_post(Some("1"), JSON, OURS, Some("cross-site")), 403);
    // Nothing above changed anything.
    let unseen = body(&get(&a, "/api/alerts"))["alerts"].as_array().unwrap().iter().any(|x| x["id"] == 1);
    assert!(unseen, "a refused POST must not mark the alert seen");
    assert_eq!(try_post(Some("1"), Some("application/json; charset=utf-8"), OURS, Some("same-origin")), 200);
    let unseen = body(&get(&a, "/api/alerts"))["alerts"].as_array().unwrap().iter().any(|x| x["id"] == 1);
    assert!(!unseen);
}

#[test]
fn unknown_routes_are_404_and_wrong_methods_405() {
    let a = app();
    assert_eq!(get(&a, "/nope").status, 404);
    assert_eq!(get(&a, "/api/nope").status, 404);
    assert_eq!(get(&a, "/index.html").status, 404);
    assert_eq!(get(&a, "/../Cargo.toml").status, 404);
    assert_eq!(get(&a, "/api/watchlist/").status, 404);
    assert_eq!(post(&a, "/api/nope", "{}").status, 404);
    let r = get(&a, "/api/nope");
    assert_eq!(r.content_type, JSON_TYPE);
    assert_eq!(error(&r), "Not found.");
    assert_eq!(get(&a, "/api/watch/add").status, 405, "a change is never a GET");
    assert_eq!(get(&a, "/api/find?query=x").status, 405, "a live search is a POST, so no other page can start one");
    assert_eq!(post(&a, "/", "{}").status, 405);
    assert_eq!(post(&a, "/api/watchlist", "{}").status, 405);
    for m in ["PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"] {
        let r = a.route(&Request { method: m, url: "/api/watch/add", host: HOST, origin: OURS, marker: Some("1"), content_type: JSON, body: "{}", ..Default::default() });
        assert_eq!(r.status, 405, "{m}");
    }
}

#[test]
fn long_addresses_are_refused() {
    let a = app();
    let url = format!("/api/offers?group={}", "a".repeat(MAX_URL));
    assert_eq!(get(&a, &url).status, 414);
    let r = get(&a, &format!("/api/offers?group={}", "a".repeat(300)));
    assert_eq!(r.status, 400, "{}", r.body);
}

#[test]
fn static_assets_come_with_their_types() {
    let a = app();
    let r = get(&a, "/");
    assert_eq!((r.status, r.content_type), (200, "text/html; charset=utf-8"));
    assert_eq!(r.body, INDEX);
    let r = get(&a, "/app.js");
    assert_eq!((r.status, r.content_type), (200, "text/javascript; charset=utf-8"));
    let r = get(&a, "/app.css");
    assert_eq!((r.status, r.content_type), (200, "text/css; charset=utf-8"));
    // A query string does not change what is served.
    assert_eq!(get(&a, "/?tab=compare&group=x").body, INDEX);
}

#[test]
fn the_csp_allows_nothing_from_elsewhere_and_nothing_inline() {
    let h = security_headers();
    let csp = h.iter().find(|(k, _)| *k == "Content-Security-Policy").unwrap().1;
    for part in ["default-src 'none'", "script-src 'self'", "style-src 'self'", "img-src 'self'", "connect-src 'self'", "frame-ancestors 'none'", "base-uri 'none'", "form-action 'none'", "object-src 'none'"] {
        assert!(csp.contains(part), "{part} missing from {csp}");
    }
    for bad in ["unsafe-inline", "unsafe-eval", "*", "http:", "https:", "data:"] {
        assert!(!csp.contains(bad), "{bad} in {csp}");
    }
    let names: Vec<&str> = h.iter().map(|(k, _)| *k).collect();
    for n in ["X-Content-Type-Options", "Cache-Control", "Referrer-Policy", "X-Frame-Options"] {
        assert!(names.contains(&n), "{n}");
    }
}

// ------------------------------------------------------------------------------- API shapes

#[test]
fn info_and_keys_shapes() {
    let a = app();
    let v = body(&get(&a, "/api/info"));
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(v["port"], 8783);
    assert_eq!(v["min_check_hours"], MIN_CHECK_HOURS);
    let v = body(&get(&a, "/api/keys"));
    let keys = v["keys"].as_array().unwrap();
    assert!(!keys.is_empty());
    for k in keys {
        let o = k.as_object().unwrap();
        assert_eq!(o.len(), 2, "a key row holds the service and whether it is set, nothing else: {k}");
        assert!(o["service"].is_string() && o["configured"].is_boolean());
    }
}

#[test]
fn watchlist_rows_carry_item_latest_history_and_stops() {
    let a = app();
    let v = body(&get(&a, "/api/watchlist"));
    let rows = v["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 5);
    for r in rows {
        assert!(r["item"]["id"].is_i64() && r["item"]["url"].is_string() && r["item"]["check_every_hours"].is_u64(), "{r}");
        assert!(r["history"].is_array() && r["history_error"].is_null());
    }
    let row = |id: i64| rows.iter().find(|r| r["item"]["id"] == id).unwrap();
    assert_eq!(row(1)["latest"]["price_cents"], 5089);
    assert_eq!(row(1)["latest"]["compare_at_cents"], 5900);
    assert_eq!(row(1)["item"]["target_cents"], 4500);
    let hist = row(1)["history"].as_array().unwrap();
    assert!(hist.len() >= 2 && hist.len() <= HISTORY_IN_LIST);
    assert!(hist.windows(2).all(|w| w[0]["at"].as_i64() <= w[1]["at"].as_i64()), "history is oldest first");
    assert_eq!(row(1)["history_total"], hist.len());
    assert!(row(4)["stopped"].as_str().unwrap().contains("bot check"));
    assert!(row(1)["stopped"].is_null());
    assert!(row(5)["latest"].is_null(), "an item never read has no latest point");
    assert_eq!(row(5)["history"].as_array().unwrap().len(), 0);
}

/// A backend whose history read fails: the row must say so, not look like an item with no history.
struct BrokenHistory(FakeBackend);

impl Backend for BrokenHistory {
    fn watchlist(&self) -> Result<Vec<WatchRow>, String> {
        self.0.watchlist()
    }
    fn price_history(&self, _: i64) -> Result<Vec<PricePoint>, String> {
        Err("The database is locked.".into())
    }
    fn add_watch(&self, w: &NewWatch) -> Result<WatchItem, String> {
        self.0.add_watch(w)
    }
    fn deactivate_watch(&self, id: i64) -> Result<(), String> {
        self.0.deactivate_watch(id)
    }
    fn check_now(&self, id: i64) -> Result<CheckOutcome, String> {
        self.0.check_now(id)
    }
    fn offer_groups(&self) -> Result<Vec<OfferGroup>, String> {
        Err("The database is locked.".into())
    }
    fn ranked_offers(&self, g: &str) -> Result<Vec<RankedOffer>, String> {
        self.0.ranked_offers(g)
    }
    fn orders(&self) -> Result<Vec<Order>, String> {
        self.0.orders()
    }
    fn shipments(&self) -> Result<Vec<ShipmentView>, String> {
        self.0.shipments()
    }
    fn add_tracking(&self, n: &str, k: Option<&str>) -> Result<TrackingAdded, String> {
        self.0.add_tracking(n, k)
    }
    fn deadlines(&self, d: u32) -> Result<Vec<Deadline>, String> {
        self.0.deadlines(d)
    }
    fn mark_deadline_done(&self, id: i64) -> Result<(), String> {
        self.0.mark_deadline_done(id)
    }
    fn mail_rows(&self) -> Result<crate::MailRows, String> {
        self.0.mail_rows()
    }
    fn mail_change(&self, id: u32, change: &crate::MailChange) -> Result<(), String> {
        self.0.mail_change(id, change)
    }
    fn alerts(&self, u: bool) -> Result<Vec<Alert>, String> {
        self.0.alerts(u)
    }
    fn mark_alert_seen(&self, id: i64) -> Result<(), String> {
        self.0.mark_alert_seen(id)
    }
    fn find(&self, q: &str) -> Result<Vec<FindHit>, String> {
        self.0.find(q)
    }
    fn keys_status(&self) -> Result<Vec<KeyStatus>, String> {
        panic!("a backend bug")
    }
}

#[test]
fn backend_failures_are_named_never_shown_as_empty() {
    let a = App::new(Arc::new(BrokenHistory(FakeBackend::new())), PORT);
    let v = body(&get(&a, "/api/watchlist"));
    for r in v["rows"].as_array().unwrap() {
        assert_eq!(r["history_error"], "The database is locked.");
        assert!(r["history_total"].is_null());
    }
    let r = get(&a, "/api/offer-groups");
    assert_eq!(r.status, 500);
    assert_eq!(error(&r), "The database is locked.");
    assert!(body(&r).get("groups").is_none(), "a failed read carries no empty list");
}

#[test]
fn a_panicking_backend_is_an_error_answer_over_the_socket() {
    let port = spawn(Arc::new(BrokenHistory(FakeBackend::new())));
    let out = raw(port, &format!("GET /api/keys HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
    assert!(out.starts_with("HTTP/1.1 500"), "{out}");
    assert!(out.contains("internal error"), "{out}");
    // And the window keeps answering.
    let out = raw(port, &format!("GET /api/orders HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
    assert!(out.starts_with("HTTP/1.1 200"), "{out}");
}

#[test]
fn history_route() {
    let a = app();
    let v = body(&get(&a, "/api/history?item=2"));
    assert_eq!(v["item_id"], 2);
    assert!(v["points"].as_array().unwrap().len() > 2);
    assert_eq!(get(&a, "/api/history").status, 400);
    assert_eq!(get(&a, "/api/history?item=abc").status, 400);
    assert_eq!(get(&a, "/api/history?item=-1").status, 400);
    let r = get(&a, "/api/history?item=999");
    assert_eq!(r.status, 500);
    assert_eq!(error(&r), "No watched item has id 999.");
}

#[test]
fn offers_are_ranked_with_reasons() {
    let a = app();
    let v = body(&get(&a, "/api/offer-groups"));
    let groups = v["groups"].as_array().unwrap();
    assert_eq!(groups[0]["group"], "lamp9-v2-solid-black");
    assert_eq!(groups[0]["offers"], 5);
    assert!(groups[0]["title"].is_string());

    let v = body(&get(&a, "/api/offers?group=lamp9-v2-solid-black"));
    assert_eq!(v["group"], "lamp9-v2-solid-black");
    let offers = v["offers"].as_array().unwrap();
    assert_eq!(offers.len(), 5);
    // A known $59.00 delivered beats $43.26 plus shipping the store shows only at checkout.
    let first = &offers[0];
    assert_eq!(first["offer"]["store_name"], "GadgetGeek");
    assert_eq!((first["total_cents"].as_i64(), first["plus_shipping"].as_bool()), (Some(5900), Some(false)));
    let second = &offers[1];
    assert_eq!(second["offer"]["store_name"], "Gearshop");
    assert_eq!(second["offer"]["code"], "BF2026");
    assert_eq!(second["total_cents"], 4326, "$50.89 less 15% is $43.26");
    assert_eq!(second["plus_shipping"], true);
    assert!(second["reasons"].as_array().unwrap().iter().any(|r| r.as_str().unwrap().contains("BF2026")));
    assert!(offers[1..].iter().all(|o| o["plus_shipping"] == true), "unknown shipping is its own band after known totals");
    let sc = offers.iter().find(|o| o["offer"]["store_name"] == "Harbor Supply").unwrap();
    assert_eq!(sc["offer"]["member_price_cents"], 4168);
    assert_eq!(sc["total_cents"], 5900, "a member price is never in the total");
    for o in offers {
        assert!(!o["reasons"].as_array().unwrap().is_empty());
        assert!(o["offer"]["url"].as_str().unwrap().starts_with("https://"));
    }
    // %-encoded group names arrive decoded.
    assert_eq!(get(&a, "/api/offers?group=skillet%2D12in").status, 200);
    assert_eq!(get(&a, "/api/offers").status, 400);
    assert_eq!(get(&a, "/api/offers?group=").status, 400);
    let r = get(&a, "/api/offers?group=nope");
    assert_eq!(r.status, 500);
    assert!(error(&r).contains("nope"));
}

#[test]
fn orders_and_shipments_shapes() {
    let a = app();
    let v = body(&get(&a, "/api/orders"));
    let orders = v["orders"].as_array().unwrap();
    assert!(orders.iter().all(|o| o["key"].as_str().unwrap().starts_with("order:") && o["merchant"].is_string()));
    let v = body(&get(&a, "/api/shipments"));
    let ships = v["shipments"].as_array().unwrap();
    assert!(!ships.is_empty());
    for s in ships {
        assert!(s["shipment"]["tracking_no"].is_string() && s["shipment"]["status"].is_string() && s["shipment"]["link"].is_string(), "{s}");
        let events = s["events"].as_array().unwrap();
        assert!(events.windows(2).all(|w| w[0]["at"].as_i64() >= w[1]["at"].as_i64()), "events are newest first");
    }
    let ups = ships.iter().find(|s| s["shipment"]["carrier"] == "ups").unwrap();
    assert_eq!(ups["shipment"]["status"], "out-for-delivery");
    assert!(ships.iter().any(|s| s["shipment"]["status"] == "exception"));
}

#[test]
fn email_rows_are_put_away_and_brought_back() {
    let a = app();
    let ids = |k: &str| -> Vec<u64> { body(&get(&a, "/api/mail"))[k].as_array().unwrap().iter().map(|r| r["id"].as_u64().unwrap()).collect() };
    assert_eq!((ids("open"), ids("away")), (vec![1, 2, 3], vec![4]));
    for b in [r#"{"id":1,"action":"done"}"#, r#"{"id":2,"action":"snooze","until":"2030-01-01"}"#, r#"{"id":3,"action":"dismiss"}"#, r#"{"id":4,"action":"reopen"}"#] {
        assert_eq!(post(&a, "/api/mail/change", b).status, 200, "{b}");
    }
    assert_eq!((ids("open"), ids("away")), (vec![4], vec![1, 2, 3]));
    for b in [r#"{"id":1}"#, r#"{"id":1,"action":"snooze"}"#, r#"{"id":1,"action":"delete"}"#, r#"{"id":-1,"action":"done"}"#] {
        assert_eq!(post(&a, "/api/mail/change", b).status, 400, "{b}");
    }
}

#[test]
fn deadlines_take_a_day_range() {
    let a = app();
    let v = body(&get(&a, "/api/deadlines"));
    assert_eq!(v["days"], 30);
    assert_eq!(v["deadlines"].as_array().unwrap().len(), 6);
    let v = body(&get(&a, "/api/deadlines?days=7"));
    let list = v["deadlines"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.windows(2).all(|w| w[0]["due_on"].as_str() <= w[1]["due_on"].as_str()), "soonest first");
    assert!(list.iter().all(|d| d["estimated"].is_boolean() && d["kind"].is_string()));
    let v = body(&get(&a, "/api/deadlines?days=365"));
    assert!(v["deadlines"].as_array().unwrap().iter().any(|d| d["kind"] == "warranty" && d["estimated"] == true));
    for bad in ["0", "-1", "abc", "3651", "7.5"] {
        assert_eq!(get(&a, &format!("/api/deadlines?days={bad}")).status, 400, "{bad}");
    }
    assert_eq!(post(&a, "/api/deadline/done", r#"{"id":1}"#).status, 200);
    let v = body(&get(&a, "/api/deadlines?days=7"));
    assert_eq!(v["deadlines"].as_array().unwrap().len(), 1, "a done deadline leaves the list");
    assert_eq!(post(&a, "/api/deadline/done", r#"{"id":0}"#).status, 400);
    assert_eq!(post(&a, "/api/deadline/done", r#"{"id":"1"}"#).status, 400);
    assert_eq!(post(&a, "/api/deadline/done", r#"{"id":1,"extra":true}"#).status, 400, "unknown fields are refused");
    assert_eq!(post(&a, "/api/deadline/done", r#"{"id":999}"#).status, 500);
}

#[test]
fn alerts_unseen_and_all() {
    let a = app();
    let unseen = body(&get(&a, "/api/alerts"));
    assert_eq!(unseen["all"], false);
    let n = unseen["alerts"].as_array().unwrap().len();
    assert!(unseen["alerts"].as_array().unwrap().iter().all(|x| x["seen"] == false));
    let all = body(&get(&a, "/api/alerts?all=1"));
    assert_eq!(all["all"], true);
    assert!(all["alerts"].as_array().unwrap().len() > n);
    assert!(all["alerts"].as_array().unwrap().iter().any(|x| x["kind"] == "check-stopped"));
    assert_eq!(post(&a, "/api/alert/seen", r#"{"id":2}"#).status, 200);
    assert_eq!(body(&get(&a, "/api/alerts"))["alerts"].as_array().unwrap().len(), n - 1);
}

#[test]
fn adding_a_watch_checks_the_input_first() {
    let a = app();
    let add = |b: Value| post(&a, "/api/watch/add", &b.to_string());
    let refused = [
        (json!({ "url": "" }), "empty"),
        (json!({ "url": "ftp://store.example/x" }), "https://"),
        (json!({ "url": "javascript:alert(1)" }), "https://"),
        (json!({ "url": "https://store.example/a b" }), "spaces"),
        (json!({ "url": "https://user:pw@store.example/x" }), "user name"),
        (json!({ "url": "https://localhost/x" }), "host"),
        (json!({ "url": "https:///x" }), "host"),
        (json!({ "url": format!("https://store.example/{}", "a".repeat(2100)) }), "2048"),
        (json!({ "url": "https://store.example/x", "every_hours": 2 }), "6 hours"),
        (json!({ "url": "https://store.example/x", "every_hours": 1000 }), "720"),
        (json!({ "url": "https://store.example/x", "target": "abc" }), "amount"),
        (json!({ "url": "https://store.example/x", "target": "0" }), "above"),
        (json!({ "url": "https://store.example/x", "target": "-5" }), "amount"),
        (json!({ "url": "https://store.example/x", "variant": "x".repeat(201) }), "200"),
        (json!({ "url": "https://store.example/x", "price": 5 }), "not valid"),
    ];
    for (b, says) in refused {
        let r = add(b.clone());
        assert_eq!(r.status, 400, "{b} -> {}", r.body);
        assert!(error(&r).contains(says), "{b} -> {}", r.body);
    }
    let before = body(&get(&a, "/api/watchlist"))["rows"].as_array().unwrap().len();
    assert_eq!(before, 5, "nothing refused was added");
    let r = add(json!({ "url": " https://store.example/products/desk-lamp ", "variant": " Brass ", "target": "$45.5", "every_hours": 24 }));
    assert_eq!(r.status, 200, "{}", r.body);
    let item = &body(&r)["item"];
    assert_eq!(item["url"], "https://store.example/products/desk-lamp");
    assert_eq!(item["variant"], "Brass");
    assert_eq!(item["target_cents"], 4550);
    assert_eq!(item["check_every_hours"], 24);
    let r = add(json!({ "url": "https://store.example/products/mug" }));
    assert_eq!(body(&r)["item"]["check_every_hours"], 12, "12 hours unless chosen");
    assert!(body(&r)["item"]["target_cents"].is_null());
    assert_eq!(body(&get(&a, "/api/watchlist"))["rows"].as_array().unwrap().len(), 7);
}

#[test]
fn money_parsing() {
    assert_eq!(parse_money("45"), Ok(Some(4500)));
    assert_eq!(parse_money("45.5"), Ok(Some(4550)));
    assert_eq!(parse_money("45.05"), Ok(Some(4505)));
    assert_eq!(parse_money(" $1,299.00 "), Ok(Some(129_900)));
    assert_eq!(parse_money(".5"), Ok(Some(50)));
    assert_eq!(parse_money("7."), Ok(Some(700)));
    assert_eq!(parse_money(""), Ok(None));
    assert_eq!(parse_money("  "), Ok(None));
    for bad in ["abc", "4.555", "-3", "1e3", "4 5", ".", "12345678", "4.5.6", "\u{0661}"] {
        assert!(parse_money(bad).is_err(), "{bad}");
    }
}

// Review 1, #15: the window checks a typed number but passes it on as typed (trimmed). Dashes
// can matter (LaserShip's "-1" suffix); the backend normalises with shop_track.
#[test]
fn tracking_numbers_are_checked_not_rewritten() {
    assert_eq!(clean_tracking_number(" 1LS7119013618127-1 "), Ok("1LS7119013618127-1".into()));
    assert_eq!(clean_tracking_number(" 1z 999-aa1 0123456784 "), Ok("1z 999-aa1 0123456784".into()));
    assert!(clean_tracking_number("").is_err());
    assert!(clean_tracking_number("1234567").is_err());
    assert!(clean_tracking_number("--------1234567").is_err(), "dashes don't count towards the length");
    assert!(clean_tracking_number("1Z999<b>AA1</b>").is_err());
    assert!(clean_tracking_number("1Z999AA1\n0123456784").is_err());
    assert!(clean_tracking_number(&"9".repeat(41)).is_err());
    assert!(clean_tracking_number(&format!("{}-{}", "9".repeat(20), "9".repeat(20))).is_ok(), "40 letters and digits");
}

/// The fake backend, noting every tracking number the window passes on.
struct RecordingTracking(FakeBackend, std::sync::Mutex<Vec<String>>);

impl Backend for RecordingTracking {
    fn watchlist(&self) -> Result<Vec<WatchRow>, String> {
        self.0.watchlist()
    }
    fn price_history(&self, id: i64) -> Result<Vec<PricePoint>, String> {
        self.0.price_history(id)
    }
    fn add_watch(&self, w: &NewWatch) -> Result<WatchItem, String> {
        self.0.add_watch(w)
    }
    fn deactivate_watch(&self, id: i64) -> Result<(), String> {
        self.0.deactivate_watch(id)
    }
    fn check_now(&self, id: i64) -> Result<CheckOutcome, String> {
        self.0.check_now(id)
    }
    fn offer_groups(&self) -> Result<Vec<OfferGroup>, String> {
        self.0.offer_groups()
    }
    fn ranked_offers(&self, g: &str) -> Result<Vec<RankedOffer>, String> {
        self.0.ranked_offers(g)
    }
    fn orders(&self) -> Result<Vec<Order>, String> {
        self.0.orders()
    }
    fn shipments(&self) -> Result<Vec<ShipmentView>, String> {
        self.0.shipments()
    }
    fn add_tracking(&self, n: &str, k: Option<&str>) -> Result<TrackingAdded, String> {
        self.1.lock().unwrap().push(n.to_string());
        self.0.add_tracking(n, k)
    }
    fn deadlines(&self, d: u32) -> Result<Vec<Deadline>, String> {
        self.0.deadlines(d)
    }
    fn mark_deadline_done(&self, id: i64) -> Result<(), String> {
        self.0.mark_deadline_done(id)
    }
    fn mail_rows(&self) -> Result<crate::MailRows, String> {
        self.0.mail_rows()
    }
    fn mail_change(&self, id: u32, change: &crate::MailChange) -> Result<(), String> {
        self.0.mail_change(id, change)
    }
    fn alerts(&self, u: bool) -> Result<Vec<Alert>, String> {
        self.0.alerts(u)
    }
    fn mark_alert_seen(&self, id: i64) -> Result<(), String> {
        self.0.mark_alert_seen(id)
    }
    fn find(&self, q: &str) -> Result<Vec<FindHit>, String> {
        self.0.find(q)
    }
    fn keys_status(&self) -> Result<Vec<KeyStatus>, String> {
        self.0.keys_status()
    }
}

#[test]
fn the_window_passes_tracking_numbers_on_with_their_dashes() {
    let backend = Arc::new(RecordingTracking(FakeBackend::new(), std::sync::Mutex::new(Vec::new())));
    let a = App::new(backend.clone(), PORT);
    post(&a, "/api/track/add", r#"{"number":" 1LS7119013618127-1 "}"#);
    post(&a, "/api/track/add", r#"{"number":"1z999aa1 0123456785"}"#);
    assert_eq!(*backend.1.lock().unwrap(), ["1LS7119013618127-1", "1z999aa1 0123456785"]);
}

#[test]
fn check_now_returns_a_snapshot_or_a_stop() {
    let a = app();
    let v = body(&post(&a, "/api/watch/check", r#"{"id":4}"#));
    assert_eq!(v["result"], "stopped");
    assert!(v["message"].as_str().unwrap().contains("own browser"));
    assert!(v.get("snapshot").is_none());
    let v = body(&post(&a, "/api/watch/check", r#"{"id":1}"#));
    assert_eq!(v["result"], "snapshot");
    assert_eq!(v["snapshot"]["price_cents"], 5089);
    assert_eq!(v["snapshot"]["url"], "https://www.gearshop.test/products/acme-lamp9-v2-jar-body");
    assert_eq!(post(&a, "/api/watch/check", r#"{"id":0}"#).status, 400);
    assert_eq!(post(&a, "/api/watch/check", "not json").status, 400);
    let r = post(&a, "/api/watch/check", r#"{"id":999}"#);
    assert_eq!((r.status, error(&r)), (500, "No watched item has id 999.".to_string()));
}

#[test]
fn stopping_a_watch_removes_it_from_the_list() {
    let a = app();
    assert_eq!(post(&a, "/api/watch/stop", r#"{"id":3}"#).status, 200);
    let rows = body(&get(&a, "/api/watchlist"))["rows"].as_array().unwrap().clone();
    assert!(rows.iter().all(|r| r["item"]["id"] != 3));
    assert_eq!(post(&a, "/api/watch/stop", r#"{"id":3}"#).status, 500, "already stopped");
}

#[test]
fn adding_a_tracking_number_detects_the_carrier() {
    let a = app();
    let r = post(&a, "/api/track/add", r#"{"number":"1z999aa1 0123456785"}"#);
    assert_eq!(r.status, 200, "{}", r.body);
    let added = &body(&r)["added"];
    assert_eq!(added["tracking_no"], "1Z999AA10123456785");
    assert_eq!(added["carrier"], "ups");
    assert!(added["link"].as_str().unwrap().starts_with("https://www.ups.com/"));
    assert!(added["order_key"].is_null());
    let r = post(&a, "/api/track/add", r#"{"number":"123456789099","order_key":"order:books.example:B-7781"}"#);
    assert_eq!(body(&r)["added"]["carrier"], "fedex");
    assert_eq!(body(&r)["added"]["order_key"], "order:books.example:B-7781");
    let ships = body(&get(&a, "/api/shipments"));
    assert!(ships["shipments"].as_array().unwrap().iter().any(|s| s["shipment"]["tracking_no"] == "1Z999AA10123456785"));
    assert_eq!(post(&a, "/api/track/add", r#"{"number":""}"#).status, 400);
    assert_eq!(post(&a, "/api/track/add", r#"{"number":"abc"}"#).status, 400);
    assert_eq!(post(&a, "/api/track/add", r#"{"number":"1Z<script>"}"#).status, 400);
    let r = post(&a, "/api/track/add", r#"{"number":"ZZ12345678"}"#);
    assert_eq!(r.status, 500, "the backend says it is no known format");
    assert!(error(&r).contains("ZZ12345678"));
}

#[test]
fn live_find_shows_results_and_names_failures() {
    let a = app();
    let v = body(&post(&a, "/api/find", r#"{"query":"  lamp9 "}"#));
    assert_eq!(v["query"], "lamp9");
    let results = v["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|h| h["store_name"].is_string() && h["product"]["title"].is_string()));
    // Review 1, #14: a catalog hit is a view, not a stored read's snapshot: no `source` or
    // `read_at` to pass for one, and the time it must stop being shown.
    for h in results {
        let p = h["product"].as_object().unwrap();
        assert!(!p.contains_key("source") && !p.contains_key("read_at"), "{h}");
        assert!(p["live_until_ms"].as_i64().is_some_and(|t| t > 0), "{h}");
        assert!(p["price_cents"].is_i64() && p["currency"].is_string() && p["url"].is_string(), "{h}");
    }
    assert_eq!(body(&post(&a, "/api/find", r#"{"query":"zzz"}"#))["results"].as_array().unwrap().len(), 0);
    assert_eq!(post(&a, "/api/find", r#"{"query":"   "}"#).status, 400);
    assert_eq!(post(&a, "/api/find", &json!({ "query": "a".repeat(201) }).to_string()).status, 400);
    let r = post(&a, "/api/find", r#"{"query":"error"}"#);
    assert_eq!((r.status, error(&r)), (500, "The catalog search did not answer (HTTP 503).".to_string()));
}

// ------------------------------------------------------------------------------- a real socket

fn spawn(backend: Arc<dyn Backend>) -> u16 {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let app = Arc::new(App::new(backend, port));
    let server = Arc::new(server);
    std::thread::spawn(move || run(server, app));
    port
}

fn raw(port: u16, request: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(request.as_bytes()).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn the_real_server_checks_host_and_sends_the_headers() {
    let port = spawn(Arc::new(FakeBackend::new()));
    let out = raw(port, "GET /api/watchlist HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n");
    assert!(out.starts_with("HTTP/1.1 421"), "{out}");
    assert!(!out.contains("LAMP9"), "no data in a refusal");
    let out = raw(port, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
    assert!(out.starts_with("HTTP/1.1 200"), "{out}");
    let head = out.split("\r\n\r\n").next().unwrap().to_ascii_lowercase();
    assert!(head.contains(&format!("content-security-policy: {}", CSP.to_ascii_lowercase())), "{head}");
    assert!(head.contains("x-content-type-options: nosniff"));
    assert!(head.contains("content-type: text/html; charset=utf-8"));
    assert!(!head.contains("access-control-allow-origin"), "no CORS, ever");
    let body = r#"{"query":"lamp9"}"#.to_string();
    let req = format!(
        "POST /api/find HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Shop-Hub: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let out = raw(port, &req);
    assert!(out.starts_with("HTTP/1.1 200"), "{out}");
    assert!(out.contains("GadgetGeek"));
    let req = req.replace(&format!("Origin: http://127.0.0.1:{port}"), "Origin: https://evil.example");
    assert!(raw(port, &req).starts_with("HTTP/1.1 403"));
}

#[test]
fn the_real_server_refuses_large_bodies() {
    let port = spawn(Arc::new(FakeBackend::new()));
    let body = format!(r#"{{"query":"{}"}}"#, "a".repeat(MAX_BODY));
    let req = format!(
        "POST /api/find HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Shop-Hub: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let out = raw(port, &req);
    assert!(out.starts_with("HTTP/1.1 413"), "{}", &out[..out.len().min(300)]);
}

// ------------------------------------------------------------------------------- the page itself

/// The page parses nothing as markup and runs nothing inline.
#[test]
fn assets_never_parse_data_as_markup() {
    for (name, text) in [("index.html", INDEX), ("app.js", APP_JS), ("app.css", APP_CSS)] {
        for banned in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval(", "new Function", "createContextualFragment", "DOMParser", "srcdoc", "javascript:"] {
            assert!(!text.contains(banned), "{name} contains {banned}");
        }
    }
    for banned in ["setAttribute(\"on", "setAttribute('on", ".onclick", ".onload", ".onerror", ".onsubmit", "setAttribute(\"style", "setAttribute(\"href"] {
        assert!(!APP_JS.contains(banned), "app.js contains {banned}");
    }
}

#[test]
fn the_html_has_no_inline_handlers_scripts_or_styles() {
    let lower = INDEX.to_ascii_lowercase();
    // Inline event handler attributes: ` on<letters>=` inside a tag.
    let bytes = lower.as_bytes();
    let mut in_tag = false;
    for (i, b) in bytes.iter().enumerate() {
        match b {
            b'<' => in_tag = true,
            b'>' => in_tag = false,
            b' ' | b'\n' | b'\t' if in_tag && lower[i + 1..].starts_with("on") => {
                let name: String = lower[i + 1..].chars().take_while(|c| c.is_ascii_alphabetic()).collect();
                let after = &lower[i + 1 + name.len()..];
                assert!(!(name.len() > 2 && after.trim_start().starts_with('=')), "inline handler {name} in index.html");
            }
            _ => {}
        }
    }
    assert!(!lower.contains(" style="), "inline style attribute");
    assert!(!lower.contains("<style"), "inline style block");
    // Every script tag loads a file from this server and has no body.
    let mut rest = lower.as_str();
    let mut scripts = 0;
    while let Some(p) = rest.find("<script") {
        let tag_end = rest[p..].find('>').unwrap() + p;
        let tag = &rest[p..=tag_end];
        assert!(tag.contains("src=\"/"), "script without a local src: {tag}");
        assert!(rest[tag_end + 1..].starts_with("</script>"), "inline script body after {tag}");
        scripts += 1;
        rest = &rest[tag_end + 1..];
    }
    assert_eq!(scripts, 1);
    for outside in ["src=\"http", "href=\"http", "src=\"//", "href=\"//"] {
        assert!(!lower.contains(outside), "index.html loads {outside}");
    }
    assert!(!APP_CSS.contains("@import") && !APP_CSS.contains("url("), "the stylesheet loads nothing");
    assert!(!APP_CSS.contains("@font-face"), "system fonts only");
}

#[test]
fn every_new_tab_link_drops_the_opener_and_referrer() {
    let blank = APP_JS.matches("\"_blank\"").count();
    assert_eq!(blank, 1, "store links are made in one place (extLink)");
    let at = APP_JS.find("a.target = \"_blank\"").unwrap();
    let next_lines = &APP_JS[at..at + 120];
    assert!(next_lines.contains("a.rel = \"noopener noreferrer\""), "{next_lines}");
    assert!(!INDEX.contains("_blank"), "no hard-coded new-tab links");
    // The script only talks to this server.
    assert!(!APP_JS.contains("fetch(\"http") && !APP_JS.contains("fetch('http") && !APP_JS.contains("XMLHttpRequest") && !APP_JS.contains("WebSocket"));
}

#[test]
fn page_words_state_facts_without_coaching() {
    for (name, text) in [("index.html", INDEX), ("app.js", APP_JS)] {
        let lower = text.to_lowercase();
        for word in [" yet", "should", "please", "make sure", "don't forget", "oops", "awesome", "great!"] {
            assert!(!lower.contains(word), "{name} says {word:?}");
        }
    }
}

#[test]
fn the_page_reads_every_route_it_names() {
    // Every /api/ path the script uses exists, so a renamed route cannot leave a dead button.
    let mut rest = APP_JS;
    let mut seen = 0;
    while let Some(p) = rest.find("\"/api/") {
        let s = &rest[p + 1..];
        let end = s.find(['"', '?']).unwrap();
        let path = &s[..end];
        assert!(ROUTES.iter().any(|(_, r)| *r == path), "app.js uses {path}, which is not a route");
        seen += 1;
        rest = &s[end..];
    }
    assert!(seen >= 12, "{seen}");
    assert!(APP_JS.contains(&format!("const MARK = \"{MARKER}\"")));
}

/// Review 2, #8: the window never fills in a currency (a target before the first read is in "the
/// store's currency"), and catalog results carry their `live_until_ms` and are removed at it.
#[test]
fn the_page_guesses_no_currency_and_drops_catalog_results_at_their_expiry() {
    assert!(!APP_JS.contains("\"USD\""), "app.js names no default currency");
    assert!(APP_JS.contains("in the store's currency"));
    assert!(APP_JS.contains("li.dataset.liveUntil = Number.isInteger(p.live_until_ms)"));
    let drop = &APP_JS[APP_JS.find("function dropExpiredFinds()").expect("the expiry sweep")..];
    assert!(drop.contains("li.remove()") && drop.contains("setTimeout(dropExpiredFinds"), "rows go at their time");
    assert!(APP_JS.matches("dropExpiredFinds()").count() >= 4, "after a search, on clear, and on the 30 s tick");
}
