//! shop-hub's window: a small web server on 127.0.0.1 that only this computer can reach. It
//! serves one page (HTML, CSS and JS embedded in the binary) and a JSON API under `/api/` over a
//! [`Backend`], which the command line implements with the real database.
//!
//! Safety (the gift-check / buy-check model):
//! - it binds to 127.0.0.1 only and refuses any request whose Host is not this server (a
//!   DNS-rebinding page arrives with its own host name);
//! - API requests from another origin, or marked cross-site by the browser, are refused, reads
//!   included;
//! - every POST must carry the `X-Shop-Hub: 1` header, a JSON content type and this window's own
//!   Origin, which a page on another site cannot send without a CORS preflight this server never
//!   approves;
//! - every response carries a strict CSP: scripts, styles and requests only from this server, no
//!   inline script, no images from anywhere else, no framing, no form posts;
//! - the page shows store and email text with `textContent` only (a test reads the assets).
//!
//! The window is read-only towards stores: it never posts to a store, and links to stores open
//! in a new tab with `rel="noopener noreferrer"`.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use shop_core::model::{
    Alert, Carrier, Cents, Deadline, Order, PricePoint, ProductSnapshot, RankedOffer, Shipment, TrackingEvent, WatchItem,
    MIN_CHECK_HOURS,
};
use std::io::Read;
use std::sync::Arc;

#[cfg(any(test, feature = "demo"))]
pub mod fake;

const INDEX: &str = include_str!("../assets/index.html");
const APP_JS: &str = include_str!("../assets/app.js");
const APP_CSS: &str = include_str!("../assets/app.css");

/// The window's address is `http://127.0.0.1:8783/` unless another port is given.
pub const DEFAULT_PORT: u16 = 8783;
/// The custom header every API call from the window carries (value `1`).
pub const MARKER: &str = "X-Shop-Hub";
/// The largest POST body accepted.
pub const MAX_BODY: usize = 64 * 1024;
/// The longest request target (path and query) accepted.
pub const MAX_URL: usize = 4096;
/// The longest hours between automatic checks the window accepts (30 days).
pub const MAX_CHECK_HOURS: u32 = 720;
/// Price points sent with each watchlist row (the newest ones), enough for the sparkline.
pub const HISTORY_IN_LIST: usize = 90;
/// Requests answered at once. A live check can wait on a store for minutes; the rest of the
/// window keeps answering meanwhile.
const WORKERS: usize = 4;

/// The policy on every response: everything from this server, nothing inline, nothing framed.
pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; \
font-src 'none'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

// ---------------------------------------------------------------------------------------------
// What the window needs from the rest of shop-hub
// ---------------------------------------------------------------------------------------------

/// Everything the window reads or changes. The command line implements it over the database and
/// the source and tracking crates; [`fake::FakeBackend`] (feature `demo`) holds invented data.
///
/// Errors are plain sentences shown to the user as they are, so they name what failed and, when
/// there is one, what the user can do instead.
pub trait Backend: Send + Sync {
    /// Active watched items, each with its newest price point (None before the first read).
    fn watchlist(&self) -> Result<Vec<WatchRow>, String>;
    /// Every stored price point for one item, oldest first.
    fn price_history(&self, item_id: i64) -> Result<Vec<PricePoint>, String>;
    /// Saves a new watched item. The UI has already checked the URL shape, the hours
    /// (`MIN_CHECK_HOURS..=MAX_CHECK_HOURS`) and the target (above zero).
    fn add_watch(&self, watch: &NewWatch) -> Result<WatchItem, String>;
    /// Stops watching an item (kept in the database with `active = false`).
    fn deactivate_watch(&self, item_id: i64) -> Result<(), String>;
    /// One product read now, under every fetch rule (robots.txt, spacing, Retry-After). A stop
    /// on purpose (bot check, robots.txt, a second 429) is `Ok(CheckOutcome::Stopped)`, not Err.
    fn check_now(&self, item_id: i64) -> Result<CheckOutcome, String>;
    /// The comparison groups that have offers.
    fn offer_groups(&self) -> Result<Vec<OfferGroup>, String>;
    /// One group's offers ranked best first, with the reasons for each rank.
    fn ranked_offers(&self, group: &str) -> Result<Vec<RankedOffer>, String>;
    /// Every order, newest first.
    fn orders(&self) -> Result<Vec<Order>, String>;
    /// Every shipment with its events (newest event first), newest shipment first.
    fn shipments(&self) -> Result<Vec<ShipmentView>, String>;
    /// Saves a tracking number typed in the window: detects the carrier from the number and
    /// builds the carrier's public tracking link. An unrecognised number is an Err.
    fn add_tracking(&self, number: &str, order_key: Option<&str>) -> Result<TrackingAdded, String>;
    /// Open (not done) deadlines that no email row shows, due from today through today + `days`, soonest first.
    fn deadlines(&self, days: u32) -> Result<Vec<Deadline>, String>;
    fn mark_deadline_done(&self, id: i64) -> Result<(), String>;
    /// What email says is due (Inbox Ledger's file), most urgent first, then the rows put away.
    fn mail_rows(&self) -> Result<MailRows, String>;
    fn mail_change(&self, id: u32, change: &MailChange) -> Result<(), String>;
    /// Alerts, newest first: only unseen ones when `unseen_only`.
    fn alerts(&self, unseen_only: bool) -> Result<Vec<Alert>, String>;
    fn mark_alert_seen(&self, id: i64) -> Result<(), String>;
    /// A live product search (Shopify Global Catalog). The results are shown, never stored.
    fn find(&self, query: &str) -> Result<Vec<FindHit>, String>;
    /// Starts the "gear", "gift" or "resale" window unless it is open, and gives its address.
    fn open_tool(&self, _tool: &str) -> Result<String, String> {
        Err("That window is not part of this one.".into())
    }
    /// Which services have keys set. Never the key values.
    fn keys_status(&self) -> Result<Vec<KeyStatus>, String>;
}

/// Deadlines read from email: returns, trials, renewals, bills, failed payments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailRows {
    pub open: Vec<MailRow>,
    /// Done, dismissed, hidden until a day, closed by themselves, or kept for the record.
    pub away: Vec<MailRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailRow {
    pub id: u32,
    /// The heading it goes under: "Now", "This week", "Later".
    pub group: String,
    pub text: String,
    pub note: String,
    pub link: String,
    pub deadline: Option<String>,
    /// For a row put away: "done", "dismissed", "hidden until 2027-01-05", "closed by itself: the date passed".
    pub away: Option<String>,
    /// The day the email is about, for a row with no deadline.
    pub event_date: String,
    /// The deadline is worked out from the store's usual return window.
    pub estimated: bool,
    /// Due within a week, or something that went wrong in the last week.
    pub soon: bool,
    /// A row put away can be opened again. False for one that is only kept for the record.
    pub reopen: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum MailChange {
    Done,
    Dismiss,
    /// Puts a done, dismissed or hidden row back.
    Reopen,
    Snooze {
        until: String,
    },
}

/// One watched item and its newest read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchRow {
    pub item: WatchItem,
    /// The newest price point; None before the first read.
    pub latest: Option<PricePoint>,
    /// Set while checks for this item are stopped (bot check, robots.txt, repeated 429): what
    /// the store answered and what the user can do instead, in plain words.
    #[serde(default)]
    pub stopped: Option<String>,
}

/// A watch to add, as checked by the window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewWatch {
    pub url: String,
    #[serde(default)]
    pub variant: Option<String>,
    #[serde(default)]
    pub target_cents: Option<Cents>,
    pub every_hours: u32,
}

/// What a "check now" found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "kebab-case")]
pub enum CheckOutcome {
    /// The product was read (and the read stored as a price point).
    Snapshot { snapshot: ProductSnapshot },
    /// The check stopped on purpose; the message says why and what the user can do instead.
    Stopped { message: String },
}

/// One comparison group (one exact product) and how many offers it holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferGroup {
    /// The group key, e.g. `lamp9-v2-solid-black`.
    pub group: String,
    /// A readable name for the picker; the key when there is none.
    pub title: String,
    pub offers: u32,
}

/// A shipment with its tracking events, newest event first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShipmentView {
    pub shipment: Shipment,
    #[serde(default)]
    pub events: Vec<TrackingEvent>,
}

/// A tracking number the window added: the carrier detected from the number and its public link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackingAdded {
    pub tracking_no: String,
    pub carrier: Carrier,
    pub link: String,
    #[serde(default)]
    pub order_key: Option<String>,
}

/// One live search result. Shown in the window, never stored.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FindHit {
    pub store_name: String,
    pub product: CatalogHit,
}

/// A Shopify Global Catalog result as the window shows it. Deliberately not a
/// [`ProductSnapshot`]: it has no read source or read time, can't be read back from JSON, and
/// nothing that stores price points takes it (Shopify's catalog terms: shown live, never kept
/// longer than 10 minutes).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CatalogHit {
    pub title: String,
    pub variant: Option<String>,
    pub price_cents: Option<Cents>,
    /// `None` when the catalog doesn't name one.
    pub currency: Option<String>,
    pub in_stock: Option<bool>,
    /// The product page at its store.
    pub url: String,
    /// Shown until then (Unix ms) at most; never kept after.
    pub live_until_ms: i64,
}

/// Whether a service's key is set. Never the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyStatus {
    /// e.g. `ups`, `usps`, `fedex`, `dhl`, `ebay`.
    pub service: String,
    pub configured: bool,
}

// ---------------------------------------------------------------------------------------------
// Serving
// ---------------------------------------------------------------------------------------------

/// Serves the window on `127.0.0.1:port` until the process ends (Ctrl+C), optionally opening it in
/// the default browser. Fails only when the port cannot be used.
pub fn serve(port: u16, backend: Arc<dyn Backend>, open_browser: bool) -> Result<(), String> {
    if port == 0 {
        return Err("Port 0 is not a fixed address. Use a port from 1024 to 65535.".into());
    }
    let url = format!("http://127.0.0.1:{port}/");
    let server = tiny_http::Server::http(("127.0.0.1", port))
        .map_err(|e| format!("Port {port} on 127.0.0.1 is not available ({e}). If the window is already running, it is at {url}"))?;
    println!("shop-hub window: {url}  (Ctrl+C here to stop)");
    if open_browser {
        open_in_browser(&url);
    }
    run(Arc::new(server), Arc::new(App::new(backend, port)));
    Ok(())
}

/// Answers requests on a few threads until the server stops.
pub(crate) fn run(server: Arc<tiny_http::Server>, app: Arc<App>) {
    let workers: Vec<_> = (0..WORKERS)
        .map(|_| {
            let (server, app) = (server.clone(), app.clone());
            std::thread::spawn(move || {
                while let Ok(req) = server.recv() {
                    app.handle(req);
                }
            })
        })
        .collect();
    for w in workers {
        let _ = w.join();
    }
}

/// Opens `url` in the default browser; prints it when that fails.
pub fn open_in_browser(url: &str) {
    #[cfg(windows)]
    let r = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    if r.is_err() {
        println!("Open {url} in your browser.");
    }
}

/// The headers on every response.
pub fn security_headers() -> [(&'static str, &'static str); 8] {
    [
        ("Content-Security-Policy", CSP),
        ("X-Content-Type-Options", "nosniff"),
        ("Cache-Control", "no-store"),
        ("Referrer-Policy", "no-referrer"),
        ("X-Frame-Options", "DENY"),
        ("Cross-Origin-Opener-Policy", "same-origin"),
        ("Cross-Origin-Resource-Policy", "same-origin"),
        ("Permissions-Policy", "camera=(), microphone=(), geolocation=(), payment=()"),
    ]
}

/// The parts of a request the router looks at, so tests can build one without a socket.
#[derive(Debug, Clone, Copy, Default)]
pub struct Request<'a> {
    pub method: &'a str,
    /// Path and query, as sent.
    pub url: &'a str,
    pub host: Option<&'a str>,
    pub origin: Option<&'a str>,
    /// The `X-Shop-Hub` header.
    pub marker: Option<&'a str>,
    pub content_type: Option<&'a str>,
    /// The browser's `Sec-Fetch-Site` header.
    pub fetch_site: Option<&'a str>,
    pub body: &'a str,
}

/// A reply before it becomes an HTTP response.
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
}

const JSON_TYPE: &str = "application/json; charset=utf-8";

fn ok_json(v: Value) -> Reply {
    Reply { status: 200, content_type: JSON_TYPE, body: v.to_string() }
}

fn err_json(status: u16, msg: impl Into<String>) -> Reply {
    Reply { status, content_type: JSON_TYPE, body: json!({ "error": msg.into() }).to_string() }
}

/// A failed answer: the status and the sentence the page shows.
type Fail = (u16, String);
type Answer = Result<Value, Fail>;

fn bad(msg: impl Into<String>) -> Fail {
    (400, msg.into())
}

/// A backend error: shown as it is.
fn be<T>(r: Result<T, String>) -> Result<T, Fail> {
    r.map_err(|e| (500, e))
}

const REFUSED: &str = "Refused: API requests are answered only for this window's own page.";

/// The routes and the methods they take, so a known path with the wrong method is a 405.
const ROUTES: &[(&str, &str)] = &[
    ("GET", "/"),
    ("GET", "/app.js"),
    ("GET", "/app.css"),
    ("GET", "/api/info"),
    ("GET", "/api/watchlist"),
    ("GET", "/api/history"),
    ("POST", "/api/watch/add"),
    ("POST", "/api/watch/stop"),
    ("POST", "/api/watch/check"),
    ("GET", "/api/offer-groups"),
    ("GET", "/api/offers"),
    ("GET", "/api/orders"),
    ("GET", "/api/shipments"),
    ("POST", "/api/track/add"),
    ("GET", "/api/deadlines"),
    ("POST", "/api/deadline/done"),
    ("GET", "/api/mail"),
    ("POST", "/api/mail/change"),
    ("GET", "/api/alerts"),
    ("POST", "/api/alert/seen"),
    ("POST", "/api/find"),
    ("POST", "/api/open"),
    ("GET", "/api/keys"),
];

/// The window: routing and checks over a backend.
pub struct App {
    backend: Arc<dyn Backend>,
    port: u16,
}

impl App {
    pub fn new(backend: Arc<dyn Backend>, port: u16) -> App {
        App { backend, port }
    }

    fn own_host(&self, host: Option<&str>) -> bool {
        let p = self.port;
        host.is_some_and(|h| h.eq_ignore_ascii_case(&format!("127.0.0.1:{p}")) || h.eq_ignore_ascii_case(&format!("localhost:{p}")))
    }

    fn own_origin(&self, origin: &str) -> bool {
        let p = self.port;
        origin.eq_ignore_ascii_case(&format!("http://127.0.0.1:{p}")) || origin.eq_ignore_ascii_case(&format!("http://localhost:{p}"))
    }

    fn handle(&self, mut req: tiny_http::Request) {
        let method = req.method().as_str().to_string();
        let url = req.url().to_string();
        let header = |name: &str| {
            req.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str().to_string())
        };
        let (host, origin, marker, ctype, site) =
            (header("Host"), header("Origin"), header(MARKER), header("Content-Type"), header("Sec-Fetch-Site"));
        let mut body = String::new();
        let mut early = None;
        if method == "POST" {
            let mut buf = Vec::new();
            let _ = req.as_reader().take(MAX_BODY as u64 + 1).read_to_end(&mut buf);
            if buf.len() > MAX_BODY {
                early = Some(err_json(413, format!("The request is larger than {} KB.", MAX_BODY / 1024)));
            } else {
                match String::from_utf8(buf) {
                    Ok(s) => body = s,
                    Err(_) => early = Some(err_json(400, "The request body is not UTF-8 text.")),
                }
            }
        }
        let reply = early.unwrap_or_else(|| {
            let r = Request {
                method: &method,
                url: &url,
                host: host.as_deref(),
                origin: origin.as_deref(),
                marker: marker.as_deref(),
                content_type: ctype.as_deref(),
                fetch_site: site.as_deref(),
                body: &body,
            };
            // One failing request must not take the window down.
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.route(&r)))
                .unwrap_or_else(|_| err_json(500, "The window failed while answering this request (internal error)."))
        });
        let mut resp = tiny_http::Response::from_string(reply.body).with_status_code(reply.status);
        let ct = ("Content-Type", reply.content_type);
        for (k, v) in std::iter::once(ct).chain(security_headers()) {
            if let Ok(h) = tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()) {
                resp.add_header(h);
            }
        }
        let _ = req.respond(resp);
    }

    /// Everything except the socket.
    pub fn route(&self, req: &Request) -> Reply {
        if !self.own_host(req.host) {
            return err_json(421, format!("This window answers only at http://127.0.0.1:{}/.", self.port));
        }
        if req.url.len() > MAX_URL {
            return err_json(414, "The address is too long.");
        }
        let (path, query) = req.url.split_once('?').unwrap_or((req.url, ""));
        if path.starts_with("/api/") {
            if req.origin.is_some_and(|o| !self.own_origin(o)) {
                return err_json(403, REFUSED);
            }
            if req.fetch_site.is_some_and(|s| !s.eq_ignore_ascii_case("same-origin") && !s.eq_ignore_ascii_case("none")) {
                return err_json(403, REFUSED);
            }
            if req.method == "POST" {
                let json_body = req
                    .content_type
                    .and_then(|c| c.split(';').next())
                    .is_some_and(|c| c.trim().eq_ignore_ascii_case("application/json"));
                if req.marker != Some("1") || !json_body || req.origin.is_none() {
                    return err_json(403, REFUSED);
                }
            }
        }
        if !ROUTES.iter().any(|(_, p)| *p == path) {
            return err_json(404, "Not found.");
        }
        if !ROUTES.iter().any(|(m, p)| *m == req.method && *p == path) {
            return err_json(405, "Method not allowed.");
        }
        let text = |ct: &'static str, b: &str| Reply { status: 200, content_type: ct, body: b.to_string() };
        let answer = match path {
            "/" => return text("text/html; charset=utf-8", INDEX),
            "/app.js" => return text("text/javascript; charset=utf-8", APP_JS),
            "/app.css" => return text("text/css; charset=utf-8", APP_CSS),
            "/api/info" => Ok(json!({ "version": env!("CARGO_PKG_VERSION"), "port": self.port, "min_check_hours": MIN_CHECK_HOURS, "max_check_hours": MAX_CHECK_HOURS })),
            "/api/watchlist" => self.watchlist(),
            "/api/history" => self.history(query),
            "/api/watch/add" => self.add_watch(req.body),
            "/api/watch/stop" => id_in(req.body).and_then(|id| be(self.backend.deactivate_watch(id))).map(|_| json!({ "ok": true })),
            "/api/watch/check" => self.check_now(req.body),
            "/api/offer-groups" => be(self.backend.offer_groups()).map(|g| json!({ "groups": g })),
            "/api/offers" => self.offers(query),
            "/api/orders" => be(self.backend.orders()).map(|o| json!({ "orders": o })),
            "/api/shipments" => be(self.backend.shipments()).map(|s| json!({ "shipments": s })),
            "/api/track/add" => self.add_tracking(req.body),
            "/api/deadlines" => self.deadlines(query),
            "/api/deadline/done" => id_in(req.body).and_then(|id| be(self.backend.mark_deadline_done(id))).map(|_| json!({ "ok": true })),
            "/api/mail" => be(self.backend.mail_rows()).map(|m| json!(m)),
            "/api/mail/change" => self.mail_change(req.body),
            "/api/alerts" => self.alerts(query),
            "/api/alert/seen" => id_in(req.body).and_then(|id| be(self.backend.mark_alert_seen(id))).map(|_| json!({ "ok": true })),
            "/api/find" => self.find(req.body),
            "/api/open" => self.open_tool(req.body),
            "/api/keys" => be(self.backend.keys_status()).map(|k| json!({ "keys": k })),
            _ => return err_json(404, "Not found."),
        };
        match answer {
            Ok(v) => ok_json(v),
            Err((status, msg)) => err_json(status, msg),
        }
    }

    /// Watched items, each with its newest price points for the sparkline. A history that could
    /// not be read is named on its row instead of looking like an item with no history.
    fn watchlist(&self) -> Answer {
        let rows = be(self.backend.watchlist())?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let mut v = serde_json::to_value(&row).map_err(|e| (500, e.to_string()))?;
            match self.backend.price_history(row.item.id) {
                Ok(points) => {
                    let skip = points.len().saturating_sub(HISTORY_IN_LIST);
                    v["history"] = json!(points[skip..]);
                    v["history_total"] = json!(points.len());
                    v["history_error"] = Value::Null;
                }
                Err(e) => {
                    v["history"] = json!([]);
                    v["history_total"] = Value::Null;
                    v["history_error"] = json!(e);
                }
            }
            out.push(v);
        }
        Ok(json!({ "rows": out }))
    }

    fn history(&self, query: &str) -> Answer {
        let id = param(query, "item").and_then(|v| v.parse::<i64>().ok()).filter(|i| *i > 0).ok_or_else(|| bad("Which item? (item=N)"))?;
        let points = be(self.backend.price_history(id))?;
        Ok(json!({ "item_id": id, "points": points }))
    }

    fn add_watch(&self, body: &str) -> Answer {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct In {
            url: String,
            #[serde(default)]
            variant: Option<String>,
            /// Dollars as typed, e.g. "45" or "45.00".
            #[serde(default)]
            target: Option<String>,
            #[serde(default)]
            every_hours: Option<u32>,
        }
        let i: In = parse_body(body)?;
        let url = check_product_url(&i.url).map_err(bad)?;
        let variant = match i.variant.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            Some(v) if v.chars().count() > 200 => return Err(bad("The variant name is longer than 200 characters.")),
            Some(v) if v.chars().any(char::is_control) => return Err(bad("The variant name contains control characters.")),
            other => other.map(str::to_string),
        };
        let target_cents = match i.target.as_deref() {
            None => None,
            Some(t) => parse_money(t).map_err(bad)?,
        };
        if target_cents == Some(0) {
            return Err(bad("The target price must be above zero."));
        }
        let every_hours = i.every_hours.unwrap_or(12);
        if every_hours < MIN_CHECK_HOURS {
            return Err(bad(format!("The shortest time between checks is {MIN_CHECK_HOURS} hours.")));
        }
        if every_hours > MAX_CHECK_HOURS {
            return Err(bad(format!("The longest time between checks is {MAX_CHECK_HOURS} hours (30 days).")));
        }
        let item = be(self.backend.add_watch(&NewWatch { url, variant, target_cents, every_hours }))?;
        Ok(json!({ "item": item }))
    }

    fn check_now(&self, body: &str) -> Answer {
        let id = id_in(body)?;
        let outcome = be(self.backend.check_now(id))?;
        serde_json::to_value(outcome).map_err(|e| (500, e.to_string()))
    }

    fn offers(&self, query: &str) -> Answer {
        let group = param(query, "group").map(|g| g.trim().to_string()).filter(|g| !g.is_empty()).ok_or_else(|| bad("Which group? (group=...)"))?;
        if group.chars().count() > 200 {
            return Err(bad("The group name is longer than 200 characters."));
        }
        let offers = be(self.backend.ranked_offers(&group))?;
        Ok(json!({ "group": group, "offers": offers }))
    }

    fn add_tracking(&self, body: &str) -> Answer {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct In {
            number: String,
            #[serde(default)]
            order_key: Option<String>,
        }
        let i: In = parse_body(body)?;
        let number = clean_tracking_number(&i.number).map_err(bad)?;
        let order_key = i.order_key.as_deref().map(str::trim).filter(|k| !k.is_empty());
        if order_key.is_some_and(|k| k.chars().count() > 300 || k.chars().any(char::is_control)) {
            return Err(bad("The order key is not valid."));
        }
        let added = be(self.backend.add_tracking(&number, order_key))?;
        Ok(json!({ "added": added }))
    }

    fn deadlines(&self, query: &str) -> Answer {
        let days = match param(query, "days") {
            None => 30,
            Some(d) => d.parse::<u32>().ok().filter(|d| (1..=3650).contains(d)).ok_or_else(|| bad("days must be a whole number from 1 to 3650."))?,
        };
        let list = be(self.backend.deadlines(days))?;
        Ok(json!({ "days": days, "deadlines": list }))
    }

    fn mail_change(&self, body: &str) -> Answer {
        #[derive(Deserialize)]
        struct In {
            id: u32,
            #[serde(flatten)]
            change: MailChange,
        }
        let i: In = parse_body(body)?;
        be(self.backend.mail_change(i.id, &i.change))?;
        Ok(json!({ "ok": true }))
    }

    fn alerts(&self, query: &str) -> Answer {
        let all = param(query, "all").is_some_and(|v| v == "1" || v == "true");
        let list = be(self.backend.alerts(!all))?;
        Ok(json!({ "all": all, "alerts": list }))
    }

    fn open_tool(&self, body: &str) -> Answer {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct In {
            tool: String,
        }
        let i: In = parse_body(body)?;
        Ok(json!({ "url": be(self.backend.open_tool(&i.tool))? }))
    }

    fn find(&self, body: &str) -> Answer {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct In {
            query: String,
        }
        let i: In = parse_body(body)?;
        let q = i.query.trim();
        if q.is_empty() {
            return Err(bad("The search is empty."));
        }
        if q.chars().count() > 200 || q.chars().any(char::is_control) {
            return Err(bad("The search is longer than 200 characters or contains control characters."));
        }
        let results = be(self.backend.find(q))?;
        Ok(json!({ "query": q, "results": results }))
    }
}

fn parse_body<T: for<'de> Deserialize<'de>>(body: &str) -> Result<T, Fail> {
    serde_json::from_str(body).map_err(|e| bad(format!("The request is not valid: {e}.")))
}

fn id_in(body: &str) -> Result<i64, Fail> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct In {
        id: i64,
    }
    let i: In = parse_body(body)?;
    if i.id <= 0 {
        return Err(bad("The id must be a positive number."));
    }
    Ok(i.id)
}

/// A product page address as typed: `http(s)://host/...`, no spaces, no user name, at most 2048
/// characters. Returns it trimmed.
pub fn check_product_url(raw: &str) -> Result<String, String> {
    let u = raw.trim();
    if u.is_empty() {
        return Err("The product page address is empty.".into());
    }
    if u.len() > 2048 {
        return Err("The address is longer than 2048 characters.".into());
    }
    if u.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("The address contains spaces or control characters.".into());
    }
    let lower = u.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &u[8..]
    } else if lower.starts_with("http://") {
        &u[7..]
    } else {
        return Err("The address must start with https:// or http://.".into());
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err("The address must not carry a user name or password.".into());
    }
    let host = authority.rsplit_once(':').map_or(authority, |(h, port)| if port.chars().all(|c| c.is_ascii_digit()) { h } else { authority });
    let host_ok = host.contains('.')
        && !host.starts_with('.')
        && !host.ends_with('.')
        && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    if !host_ok {
        return Err("The address has no valid host name.".into());
    }
    Ok(u.to_string())
}

/// Dollars as typed ("45", "45.5", "$1,299.00") to cents. Empty is None (no target).
pub fn parse_money(raw: &str) -> Result<Option<Cents>, String> {
    let t: String = raw.trim().trim_start_matches('$').trim().chars().filter(|c| *c != ',').collect();
    if t.is_empty() {
        return Ok(None);
    }
    let wrong = || "The target price must be an amount like 45 or 45.00.".to_string();
    let (whole, frac) = t.split_once('.').unwrap_or((&t, ""));
    if (whole.is_empty() && frac.is_empty()) || frac.len() > 2 || whole.len() > 7 {
        return Err(wrong());
    }
    if !whole.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) {
        return Err(wrong());
    }
    let w: i64 = if whole.is_empty() { 0 } else { whole.parse().map_err(|_| wrong())? };
    let f: i64 = match frac.len() {
        0 => 0,
        1 => frac.parse::<i64>().map_err(|_| wrong())? * 10,
        _ => frac.parse().map_err(|_| wrong())?,
    };
    Ok(Some(w * 100 + f))
}

/// A tracking number as typed, checked but not rewritten: letters, digits, spaces and dashes,
/// with 8 to 40 letters and digits. Returns it trimmed, otherwise as typed: dashes can be part of
/// the number (LaserShip's `-1`), so the backend normalises it (`shop_track`), not the window.
pub fn clean_tracking_number(raw: &str) -> Result<String, String> {
    let n = raw.trim();
    if n.is_empty() {
        return Err("The tracking number is empty.".into());
    }
    let letters_and_digits = n.chars().filter(char::is_ascii_alphanumeric).count();
    let allowed = n.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-');
    if !allowed || !(8..=40).contains(&letters_and_digits) || n.len() > 80 {
        return Err("A tracking number has 8 to 40 letters and digits (spaces and dashes are fine).".into());
    }
    Ok(n.to_string())
}

/// One query parameter, percent-decoded and cut to 1000 characters.
fn param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (decode(k) == key).then(|| decode(v).chars().take(1000).collect())
    })
}

/// Percent-decoding for a query value (`+` is a space).
fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'+' {
            out.push(b' ');
        } else if b == b'%' && i + 2 < bytes.len() {
            match std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                Some(v) => {
                    out.push(v);
                    i += 3;
                    continue;
                }
                None => out.push(b),
            }
        } else {
            out.push(b);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests;
