//! The buy-check window: a small web server on 127.0.0.1 that only this computer can
//! reach, serving one page and a JSON API over the same core the command line uses.
//!
//! Safety: it binds to 127.0.0.1 only; it refuses requests whose Host isn't this
//! server (blocks DNS-rebinding pages); every POST must carry the `X-Buy-Check`
//! header and JSON, which a page on another site can't send without a CORS
//! preflight this server never approves; and the page loads no outside scripts.

use buy_check_core::ledger::{Entry, Event, Ledger};
use buy_check_core::model::{Item, Setup};
use buy_check_core::{cli as core_cli, links, paste, report, rules, Edition};
use buy_check_ebay::{keys, Client, Condition, Https, Search};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

const INDEX: &str = include_str!("../web/index.html");
const APP_JS: &str = include_str!("../web/app.js");
const STYLE: &str = include_str!("../web/style.css");

pub fn port(edition: Edition) -> u16 {
    match edition {
        Edition::Personal => 8772,
        Edition::Business => 8773,
    }
}

pub mod autostart;

/// Runs one command line, without the program's own name, and returns its exit code.
pub fn command(edition: Edition, args: &[String]) -> i32 {
    // eBay and detection live in their own crates so the core stays free of network and process code.
    match args.first().map(String::as_str) {
        Some("ebay") => buy_check_ebay::cli::main(edition, &args[1..]),
        Some("ui") => main(edition, &args[1..]),
        Some("autostart") => match autostart::cli(&args[1..]) {
            Ok(text) => {
                println!("{}", text.trim_end());
                0
            }
            Err(e) => {
                eprintln!("{} autostart: {e}", edition.program());
                2
            }
        },
        Some("detect") => match buy_check_detect::cli(edition, &args[1..]) {
            Ok(text) => {
                print!("{text}");
                0
            }
            Err(e) => {
                eprintln!("{} detect: {e}", edition.program());
                2
            }
        },
        _ => core_cli::main(edition, args),
    }
}

/// `buy-personal ui [--no-open]`: serves until the window's terminal is closed.
pub fn main(edition: Edition, args: &[String]) -> i32 {
    let open = !args.iter().any(|a| a == "--no-open");
    let url = format!("http://127.0.0.1:{}/", port(edition));
    match serve(edition, || {
        println!("{} window: {url}  (Ctrl+C here to stop)", edition.program());
        if open {
            open_browser(&url);
        }
    }) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{}: {e}. If buy-check is already running, use {url}", edition.program());
            if let Some(v) = autostart::running_version(port(edition)).filter(|v| v != env!("CARGO_PKG_VERSION")) {
                eprintln!(
                    "The buy-check running there is version {v}; this one is {}. Run `{} autostart on` to install this build.",
                    env!("CARGO_PKG_VERSION"),
                    edition.program()
                );
            }
            if open {
                open_browser(&url);
            }
            2
        }
    }
}

/// Serves one edition until the window's Quit button is pressed. `ready` runs once
/// the port is open. An error means the port couldn't be opened (often because
/// buy-check is already running in the background).
pub fn serve(edition: Edition, ready: impl FnOnce()) -> Result<(), String> {
    let port = port(edition);
    let server = tiny_http::Server::http(("127.0.0.1", port)).map_err(|e| format!("can't use port {port} ({e})"))?;
    ready();
    let app = App::new(edition, port);
    for req in server.incoming_requests() {
        // One bad request mustn't take the whole server down.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.handle(req)));
        if app.quit.get() {
            break;
        }
    }
    Ok(())
}

pub fn open_browser(url: &str) {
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

pub struct App {
    pub edition: Edition,
    pub port: u16,
    /// One eBay client for the window's lifetime, so its app token is reused
    /// instead of fetched again for every search. The server is single-threaded.
    ebay: std::cell::RefCell<Option<Client<Https>>>,
    /// Extensions that asked to connect and haven't been allowed yet.
    pending: std::cell::RefCell<Vec<String>>,
    /// The last product page the extension checked, for "Load from browser".
    last_page: std::cell::RefCell<Option<Item>>,
    /// Set by the window's Quit button; the server stops after replying.
    quit: std::cell::Cell<bool>,
}

/// `chrome-extension://<32 letters a-p>` → the id. Opera uses the same scheme.
fn extension_id(origin: &str) -> Option<String> {
    let id = origin.strip_prefix("chrome-extension://")?.trim_end_matches('/');
    (id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))).then(|| id.to_string())
}

fn paired_path() -> Result<PathBuf, String> {
    Ok(buy_check_core::edition::base_dir()?.join("extensions.json"))
}

fn paired_ids() -> Vec<String> {
    paired_path()
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("allowed").and_then(|a| a.as_array()).cloned())
        .map(|a| a.iter().filter_map(|x| x.as_str()).filter_map(|s| extension_id(&format!("chrome-extension://{s}"))).collect())
        .unwrap_or_default()
}

impl App {
    pub fn new(edition: Edition, port: u16) -> Self {
        App {
            edition,
            port,
            ebay: std::cell::RefCell::new(None),
            pending: std::cell::RefCell::new(Vec::new()),
            last_page: std::cell::RefCell::new(None),
            quit: std::cell::Cell::new(false),
        }
    }

    fn is_paired(&self, id: &str) -> bool {
        paired_ids().iter().any(|p| p == id)
    }

    fn note_pending(&self, id: &str) {
        let mut p = self.pending.borrow_mut();
        if !p.iter().any(|x| x == id) {
            p.push(id.to_string());
            if p.len() > 5 {
                p.remove(0);
            }
        }
    }

    /// Allow or ignore an extension that asked to connect (window only).
    fn pair(&self, body: &str) -> Result<Value, String> {
        #[derive(Deserialize)]
        struct In {
            id: String,
            allow: bool,
        }
        let i: In = serde_json::from_str(body).map_err(|e| format!("bad request: {e}"))?;
        let id = extension_id(&format!("chrome-extension://{}", i.id)).ok_or("not an extension id")?;
        if !self.pending.borrow().contains(&id) && i.allow {
            return Err("that extension hasn't asked to connect".into());
        }
        self.pending.borrow_mut().retain(|p| *p != id);
        // Allow adds it; "no" also removes an extension allowed earlier.
        let mut ids = paired_ids();
        let before = ids.len();
        if i.allow && !ids.contains(&id) {
            ids.push(id);
        } else if !i.allow {
            ids.retain(|p| *p != id);
        }
        if ids.len() != before {
            let path = paired_path()?;
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            std::fs::write(&path, json!({ "allowed": ids }).to_string()).map_err(|e| format!("can't save {}: {e}", path.display()))?;
        }
        Ok(json!({ "ok": true }))
    }

    /// The extension sends what it read off a product page; this reads it into an
    /// item, checks it, and returns the verdict. Nothing is saved.
    fn page_check(&self, body: &str) -> Result<Value, String> {
        #[derive(Deserialize)]
        struct In {
            page: buy_check_core::extract::PageFacts,
        }
        let i: In = serde_json::from_str(body).map_err(|e| format!("bad request: {e}"))?;
        i.page.validate()?;
        let mut read = buy_check_core::extract::to_item(&i.page, &buy_check_core::date::today());
        // On eBay, the official API is more reliable than the page for price, seller and condition.
        if i.page.site == "ebay" {
            if let Ok((id, var)) = buy_check_ebay::cli::item_ref(&i.page.url) {
                match self.with_ebay(|c| c.item(&id, var.as_deref(), None)) {
                    Ok(api) => {
                        let it = &mut read.item;
                        it.price = api.price.or(it.price);
                        it.shipping = api.shipping.or(it.shipping);
                        it.seller = api.seller.or(it.seller.take());
                        it.condition = api.condition.or(it.condition.take());
                        it.returns_accepted = api.returns_accepted.or(it.returns_accepted);
                        it.delivery_date = api.delivery_date.or(it.delivery_date.take());
                        it.model = it.model.take().or(api.model);
                        it.auction = api.auction.or(it.auction);
                        read.notes.push("Price, seller, condition and returns from eBay's API.".into());
                    }
                    Err(e) => read.notes.push(format!("eBay API not used: {e}")),
                }
            }
        }
        read.item.validate()?;
        let dir = self.dir()?;
        let setup: Setup = core_cli::load_setup(&dir)?;
        let ledger = Ledger::load(&core_cli::ledger_path(&dir))?;
        let mut out = rules::check(self.edition, &read.item, &setup, &ledger);
        let (mut key, mut head, mut rest) = report::verdict(&out);
        // Not a kind of product the checks know (a towel rack, a lamp): there's
        // nothing to compare with your gear, so say so instead of asking questions.
        // Real warnings about the offer (third-party seller, used, already owned) stay.
        if read.item.category.is_none() {
            out.findings.retain(|f| matches!(f.level, rules::Level::Blocker | rules::Level::Caution));
            out.needs.clear();
            (key, head, rest) = ("none", "Nothing to check", "buy-check only checks tech gear against your setup.");
        }
        *self.last_page.borrow_mut() = Some(read.item.clone());
        Ok(json!({
            "edition": self.edition.slug(),
            "item": read.item,
            "read": read.notes,
            "verdict": { "key": key, "head": head, "rest": rest },
            "needs": out.needs,
            "findings": out.findings,
            "landed": out.landed(&read.item),
            "partial": out.landed_is_partial(&read.item),
            "history_url": read.item.asin.as_ref().map(|a| format!("https://camelcamelcamel.com/product/{a}")),
        }))
    }

    /// The same model, new, on eBay through the official API: the cheapest total
    /// delivered, and how it compares with this page. Needs eBay keys and a model
    /// number; a title-only search would compare different products.
    fn page_compare(&self, body: &str) -> Result<Value, String> {
        #[derive(Deserialize)]
        struct In {
            item: Item,
        }
        let i: In = serde_json::from_str(body).map_err(|e| format!("bad request: {e}"))?;
        let item = i.item;
        let Some(model) = item.model.as_deref().map(str::trim).filter(|m| !m.is_empty()) else {
            return Ok(json!({ "available": false, "reason": "No model number on this page to compare by." }));
        };
        // Brand words before the part number don't help a search ("DataBay D4--100200A").
        let query = model.split_whitespace().last().unwrap_or(model).to_string();
        let want = norm_id(&query);
        if want.len() < 5 {
            return Ok(json!({ "available": false, "reason": "The model number is too short to search by." }));
        }
        let base = buy_check_core::edition::base_dir()?;
        if keys::find(&base)?.is_none() {
            return Ok(json!({ "available": false, "reason": "Add eBay keys (eBay tab in the window) to compare prices." }));
        }
        let search = Search { query: query.clone(), condition: Condition::New, max_price: None, near: None, limit: 20 };
        let hits = self.with_ebay(|c| c.search(&search))?;
        let same = same_model_cheapest_first(hits, &want);
        let here = item.price.map(|p| p + item.shipping.unwrap_or(0.0));
        let Some(best) = same.first() else {
            return Ok(json!({ "available": true, "found": false, "query": query }));
        };
        let total = best.price.unwrap_or(0.0) + best.shipping.unwrap_or(0.0);
        Ok(json!({
            "available": true,
            "found": true,
            "query": query,
            "count": same.len(),
            "best": {
                "title": best.title, "total": total, "price": best.price, "shipping": best.shipping,
                "shipping_known": best.shipping.is_some(), "seller": best.seller, "feedback": best.feedback, "url": best.url,
            },
            "here": here,
            // Only a real saving when eBay's shipping is known.
            "saving": if best.shipping.is_some() { here.map(|h| h - total) } else { None },
        }))
    }

    fn with_ebay<R>(&self, f: impl FnOnce(&Client<Https>) -> Result<R, String>) -> Result<R, String> {
        let mut slot = self.ebay.borrow_mut();
        if slot.is_none() {
            let base = buy_check_core::edition::base_dir()?;
            let k = keys::find(&base)?.ok_or("no eBay keys yet: see the eBay tab for where to put them")?;
            *slot = Some(Client::new(k, Https::default()));
        }
        f(slot.as_ref().expect("set above"))
    }
}

/// A reply before it becomes an HTTP response, so tests can look at it.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
}

fn ok_json(v: Value) -> Reply {
    Reply { status: 200, content_type: "application/json; charset=utf-8", body: v.to_string() }
}

fn err_json(status: u16, msg: impl Into<String>) -> Reply {
    Reply { status, content_type: "application/json; charset=utf-8", body: json!({ "error": msg.into() }).to_string() }
}

impl App {
    fn handle(&self, mut req: tiny_http::Request) {
        let method = req.method().as_str().to_string();
        let url = req.url().to_string();
        let header = |name: &str| {
            req.headers()
                .iter()
                .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
                .map(|h| h.value.as_str().to_string())
        };
        let (host, marker, ctype, origin) = (header("Host"), header("X-Buy-Check"), header("Content-Type"), header("Origin"));
        let mut body = String::new();
        if method == "POST" {
            // 1 MB is far more than any item or search needs.
            let _ = req.as_reader().take(1_000_000).read_to_string(&mut body);
        }
        let reply = self.route(&method, &url, host.as_deref(), marker.as_deref(), ctype.as_deref(), origin.as_deref(), &body);
        let mut resp = tiny_http::Response::from_string(reply.body).with_status_code(reply.status);
        for (k, v) in [
            ("Content-Type", reply.content_type),
            ("X-Content-Type-Options", "nosniff"),
            ("Cache-Control", "no-store"),
            ("Referrer-Policy", "no-referrer"),
            ("X-Frame-Options", "DENY"),
            (
                "Content-Security-Policy",
                "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
            ),
        ] {
            if let Ok(h) = tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()) {
                resp.add_header(h);
            }
        }
        let _ = req.respond(resp);
    }

    /// Everything except the socket, so it can be tested directly.
    #[allow(clippy::too_many_arguments)]
    pub fn route(
        &self,
        method: &str,
        url: &str,
        host: Option<&str>,
        marker: Option<&str>,
        ctype: Option<&str>,
        origin: Option<&str>,
        body: &str,
    ) -> Reply {
        let own = [format!("127.0.0.1:{}", self.port), format!("localhost:{}", self.port)];
        if !host.is_some_and(|h| own.iter().any(|o| o.eq_ignore_ascii_case(h))) {
            return err_json(421, "wrong host");
        }
        let (path, query) = url.split_once('?').unwrap_or((url, ""));
        // Reads carry your gear and history: another origin (such as another
        // extension with access to 127.0.0.1) may not read them either.
        if method == "GET" && path.starts_with("/api/") {
            if let Some(o) = origin {
                if !own.iter().any(|h| o.eq_ignore_ascii_case(&format!("http://{h}"))) {
                    return err_json(403, "requests must come from the buy-check page");
                }
            }
        }
        if method == "POST" {
            if marker != Some("1") || !ctype.is_some_and(|c| c.starts_with("application/json")) {
                return err_json(403, "requests must come from the buy-check page");
            }
            if let Some(o) = origin {
                let ours = own.iter().any(|h| o.eq_ignore_ascii_case(&format!("http://{h}")));
                // The browser extension may use exactly one endpoint, and only once you've
                // allowed it in this window.
                if !ours {
                    match extension_id(o) {
                        Some(id) if path == "/api/page-check" || path == "/api/page-compare" => {
                            if !self.is_paired(&id) {
                                self.note_pending(&id);
                                return Reply {
                                    status: 403,
                                    content_type: "application/json; charset=utf-8",
                                    body: json!({ "error": "Open the buy-check window and allow this browser extension.", "pair": true }).to_string(),
                                };
                            }
                        }
                        _ => return err_json(403, "requests must come from the buy-check page"),
                    }
                }
            }
        }
        let result = match (method, path) {
            ("POST", "/api/page-check") => self.page_check(body),
            ("POST", "/api/pair") => self.pair(body),
            ("POST", "/api/page-compare") => self.page_compare(body),
            ("POST", "/api/quit") => {
                self.quit.set(true);
                Ok(json!({ "ok": true }))
            }
            ("POST", "/api/autostart") => set_autostart(body, self.port),
            ("GET", "/api/last-page") => Ok(json!({ "item": *self.last_page.borrow() })),
            ("GET", "/") => return Reply { status: 200, content_type: "text/html; charset=utf-8", body: INDEX.into() },
            ("GET", "/app.js") => return Reply { status: 200, content_type: "text/javascript; charset=utf-8", body: APP_JS.into() },
            ("GET", "/style.css") => return Reply { status: 200, content_type: "text/css; charset=utf-8", body: STYLE.into() },
            ("GET", "/api/state") => self.state(),
            ("GET", "/api/report") => self.report(query),
            ("POST", "/api/check") => self.check(body),
            ("POST", "/api/link") => link(body),
            ("POST", "/api/paste") => paste(body),
            ("POST", "/api/record") => self.record(body),
            ("POST", "/api/ebay/search") => ebay_search(body, self),
            ("POST", "/api/ebay/item") => ebay_item(body, self),
            ("POST", "/api/detect") => detect(),
            ("POST", "/api/detect/apply") => self.detect_apply(),
            ("POST", "/api/open-folder") => self.open_folder(),
            ("GET", _) | ("POST", _) => return err_json(404, "not found"),
            _ => return err_json(405, "method not allowed"),
        };
        match result {
            Ok(v) => ok_json(v),
            Err(e) => err_json(400, e),
        }
    }

    fn dir(&self) -> Result<PathBuf, String> {
        self.edition.data_dir()
    }

    fn state(&self) -> Result<Value, String> {
        let dir = self.dir()?;
        let (setup, setup_error) = match core_cli::load_setup(&dir) {
            Ok(s) => (Some(s), None),
            Err(e) => (None, Some(e)),
        };
        let ledger = Ledger::load(&core_cli::ledger_path(&dir))?;
        let owned: Vec<Value> = rules::accessory_kinds()
            .into_iter()
            .map(|(k, label)| {
                let listed: u32 = setup
                    .as_ref()
                    .map(|s| s.gear.iter().filter(|g| g.kind.eq_ignore_ascii_case(k)).map(|g| g.qty).sum())
                    .unwrap_or(0);
                json!({ "kind": k, "label": label, "qty": listed.saturating_add(ledger.owned_qty(k)) })
            })
            .filter(|v| v["qty"].as_u64().unwrap_or(0) > 0)
            .collect();
        let base = buy_check_core::edition::base_dir()?;
        let ebay = match keys::find(&base) {
            Ok(Some(k)) => json!({ "keys": true, "sandbox": k.sandbox, "from": k.from }),
            Ok(None) => json!({ "keys": false, "path": keys::keys_path(&base).display().to_string() }),
            Err(e) => json!({ "keys": false, "error": e, "path": keys::keys_path(&base).display().to_string() }),
        };
        Ok(json!({
            "edition": self.edition.slug(),
            "program": self.edition.program(),
            "data_dir": dir.display().to_string(),
            "hardware": setup.as_ref().and_then(|s| s.hardware.as_ref()).map(|h| json!({
                "board": h.board, "cpu": h.cpu, "ram": h.ram, "nvme": h.nvme, "sata": h.sata,
                "gpus": h.discrete_gpus(), "bluetooth": h.bluetooth, "read_on": h.read_on,
                "below_rated": h.memory_below_rated(),
            })),
            "hardware_error": setup.as_ref().and_then(|s| s.hardware_error.clone()),
            "version": env!("CARGO_PKG_VERSION"),
            "setup": setup,
            "setup_error": setup_error,
            "owned": owned,
            "ledger": ledger.entries,
            "reports": list_files(&dir.join("reports"), ".md"),
            "ebay": ebay,
            "categories": rules::CATEGORIES,
            "ports": rules::PORT_IDS,
            "kinds": rules::accessory_kinds().into_iter().map(|(k, l)| json!({"kind": k, "label": l})).collect::<Vec<_>>(),
            "pending_extensions": *self.pending.borrow(),
            "paired_extensions": paired_ids(),
            "has_last_page": self.last_page.borrow().is_some(),
            "autostart": autostart::is_on(),
            "background": std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned())).is_some_and(|s| s == "buy-check-bg"),
        }))
    }

    fn check(&self, body: &str) -> Result<Value, String> {
        #[derive(Deserialize)]
        struct In {
            item: Value,
            #[serde(default)]
            save: bool,
        }
        let input: In = serde_json::from_str(body).map_err(|e| format!("bad request: {e}"))?;
        let item: Item = serde_json::from_value(clean_item(input.item)).map_err(|e| format!("item: {e}"))?;
        item.validate()?;
        let dir = self.dir()?;
        let setup: Setup = core_cli::load_setup(&dir)?;
        let ledger = Ledger::load(&core_cli::ledger_path(&dir))?;
        let out = rules::check(self.edition, &item, &setup, &ledger);
        let md = report::markdown(self.edition, &item, &out, &buy_check_core::date::today());
        let saved = if input.save { Some(core_cli::save_check(&dir, &item, &out, &md)?.display().to_string()) } else { None };
        let (key, head, rest) = report::verdict(&out);
        Ok(json!({
            "verdict": { "key": key, "head": head, "rest": rest },
            "needs": out.needs,
            "findings": out.findings,
            "landed": out.landed(&item),
            "partial": out.landed_is_partial(&item),
            "link": item.url.as_deref().and_then(|u| links::clean(u).ok()).map(|c| json!({"url": c.url, "note": c.note})),
            "saved": saved,
        }))
    }

    fn record(&self, body: &str) -> Result<Value, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct In {
            event: String,
            title: String,
            #[serde(default)]
            kind: Option<String>,
            #[serde(default)]
            qty: Option<u32>,
            #[serde(default)]
            price: Option<f64>,
            #[serde(default)]
            asin: Option<String>,
            #[serde(default)]
            model: Option<String>,
            #[serde(default)]
            note: Option<String>,
        }
        let i: In = serde_json::from_str(body).map_err(|e| format!("bad request: {e}"))?;
        let event = match i.event.as_str() {
            "bought" => Event::Bought,
            "returned" => Event::Returned,
            "used" => Event::Used,
            other => return Err(format!("unknown event {other:?}")),
        };
        let title = i.title.trim().to_string();
        if title.is_empty() {
            return Err("give the item's name".into());
        }
        let qty = i.qty.unwrap_or(1);
        if qty == 0 {
            return Err("quantity must be at least 1".into());
        }
        if i.price.is_some_and(|p| !p.is_finite() || p < 0.0) {
            return Err("price must be a positive number".into());
        }
        let blank = |s: Option<String>| s.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let entry = Entry {
            date: buy_check_core::date::today(),
            event,
            title,
            kind: blank(i.kind),
            qty,
            price: i.price,
            asin: blank(i.asin),
            model: blank(i.model),
            note: blank(i.note),
        };
        Ledger::append(&core_cli::ledger_path(&self.dir()?), &entry)?;
        Ok(json!({ "ok": true }))
    }

    fn report(&self, query: &str) -> Result<Value, String> {
        let name = query
            .split('&')
            .find_map(|p| p.strip_prefix("name="))
            .map(decode)
            .ok_or("which report?")?;
        let dir = self.dir()?.join("reports");
        // Only names from the listing: no paths, no tricks.
        if !list_files(&dir, ".md").contains(&name) {
            return Err("no such report".into());
        }
        let text = std::fs::read_to_string(dir.join(&name)).map_err(|e| format!("can't read the report: {e}"))?;
        Ok(json!({ "name": name, "markdown": text }))
    }

    fn detect_apply(&self) -> Result<Value, String> {
        // The parts inside are saved even for a board the table doesn't know yet, and
        // the ports are still saved if reading the parts fails.
        let parts = buy_check_detect::read_hardware().and_then(|hw| buy_check_detect::save_hardware(self.edition, &hw)).err();
        let d = buy_check_detect::detect()?;
        let b = d.board.ok_or("Saved what's inside the PC, but this motherboard isn't in the boards table yet, so its ports weren't")?;
        let done = buy_check_detect::apply(self.edition, &b.ports)?;
        Ok(json!({ "ports": done.ports, "kept": done.kept, "backup": done.backup.display().to_string(), "parts_error": parts }))
    }

    fn open_folder(&self) -> Result<Value, String> {
        let dir = self.dir()?;
        #[cfg(windows)]
        let r = std::process::Command::new("explorer").arg(&dir).spawn();
        #[cfg(target_os = "macos")]
        let r = std::process::Command::new("open").arg(&dir).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let r = std::process::Command::new("xdg-open").arg(&dir).spawn();
        r.map_err(|e| format!("can't open the folder: {e}"))?;
        Ok(json!({ "ok": true }))
    }
}

/// The form sends empty strings and empty lists for blanks; drop them so the item
/// reads as "unknown" rather than "known to be empty".
fn clean_item(v: Value) -> Value {
    match v {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(_, v)| match v {
                    Value::Null => false,
                    Value::String(s) => !s.trim().is_empty(),
                    _ => true,
                })
                .map(|(k, v)| match v {
                    Value::String(s) => (k, Value::String(s.trim().to_string())),
                    other => (k, other),
                })
                .collect(),
        ),
        other => other,
    }
}

/// Fixed-price listings whose title carries the model number, cheapest total first.
fn same_model_cheapest_first(hits: Vec<buy_check_ebay::map::Hit>, want: &str) -> Vec<buy_check_ebay::map::Hit> {
    let mut same: Vec<_> = hits.into_iter().filter(|h| norm_id(&h.title).contains(want) && h.price.is_some() && !h.auction).collect();
    let total = |h: &buy_check_ebay::map::Hit| h.price.unwrap_or(f64::MAX) + h.shipping.unwrap_or(0.0);
    same.sort_by(|a, b| total(a).total_cmp(&total(b)));
    same
}

/// Letters and digits only, upper case: "D4-100200A" and "d4 100200a" compare equal.
fn norm_id(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect()
}

fn set_autostart(body: &str, own_port: u16) -> Result<Value, String> {
    #[derive(Deserialize)]
    struct In {
        on: bool,
    }
    let i: In = serde_json::from_str(body).map_err(|e| format!("bad request: {e}"))?;
    let msg = if i.on { autostart::turn_on_from(Some(own_port))? } else { autostart::turn_off(false)? };
    Ok(json!({ "message": msg }))
}

/// Reads a listing's pasted text into an item for the form. Nothing is saved or fetched.
fn paste(body: &str) -> Result<Value, String> {
    #[derive(Deserialize)]
    struct In {
        text: String,
        #[serde(default)]
        url: String,
    }
    let i: In = serde_json::from_str(body).map_err(|e| format!("bad request: {e}"))?;
    let read = paste::to_item(&i.text, &i.url, &buy_check_core::date::today())?;
    Ok(json!({ "item": read.item, "read": read.notes }))
}

fn link(body: &str) -> Result<Value, String> {
    #[derive(Deserialize)]
    struct In {
        url: String,
    }
    let i: In = serde_json::from_str(body).map_err(|e| format!("bad request: {e}"))?;
    let raw = i.url.trim();
    // "ebay.com/itm/…" pasted without a scheme gets one; anything with its own
    // scheme ("javascript:…") is left as is and refused by the cleaner.
    let has_scheme = raw.split(['/', '.']).next().is_some_and(|first| first.contains(':'));
    let with_scheme = if raw.contains("://") || has_scheme { raw.to_string() } else { format!("https://{raw}") };
    let c = links::clean(&with_scheme)?;
    let ebay = buy_check_ebay::cli::item_ref(raw).is_ok();
    Ok(json!({ "url": c.url, "asin": c.asin, "note": c.note, "ebay": ebay, "seller": paste::private_seller(&c.url, "") }))
}

fn ebay_search(body: &str, app: &App) -> Result<Value, String> {
    #[derive(Deserialize)]
    struct In {
        query: String,
        #[serde(default)]
        condition: String,
        #[serde(default)]
        max_price: Option<f64>,
        #[serde(default)]
        zip: Option<String>,
        #[serde(default)]
        radius: Option<u32>,
        #[serde(default)]
        limit: Option<u32>,
    }
    let i: In = serde_json::from_str(body).map_err(|e| format!("bad request: {e}"))?;
    let s = Search {
        query: i.query,
        condition: match i.condition.as_str() {
            "new" => Condition::New,
            "used" => Condition::Used,
            _ => Condition::Any,
        },
        max_price: i.max_price,
        near: i.zip.filter(|z| !z.trim().is_empty()).map(|z| (z.trim().to_string(), i.radius.unwrap_or(25))),
        limit: i.limit.unwrap_or(20),
    };
    let hits = app.with_ebay(|c| c.search(&s))?;
    Ok(json!({ "hits": hits }))
}

fn ebay_item(body: &str, app: &App) -> Result<Value, String> {
    #[derive(Deserialize)]
    struct In {
        link: String,
        #[serde(default)]
        zip: Option<String>,
    }
    let i: In = serde_json::from_str(body).map_err(|e| format!("bad request: {e}"))?;
    let (id, var) = buy_check_ebay::cli::item_ref(&i.link)?;
    let zip = i.zip.filter(|z| z.len() == 5 && z.bytes().all(|b| b.is_ascii_digit()));
    let item = app.with_ebay(|c| c.item(&id, var.as_deref(), zip.as_deref()))?;
    Ok(json!({ "item": item }))
}

fn detect() -> Result<Value, String> {
    let d = buy_check_detect::detect()?;
    let inside = buy_check_detect::read_hardware().map(|h| buy_check_detect::describe_hardware(&h)).unwrap_or_else(|e| format!("Couldn't read the parts inside: {e}"));
    Ok(json!({
        "maker": d.maker,
        "product": d.product,
        "inside": inside,
        "board": d.board.map(|b| json!({
            "maker": b.maker, "ports": b.ports, "front": b.front, "note": b.note, "source": b.source, "checked": b.checked
        })),
    }))
}

/// File names in a folder with this suffix, newest name first.
fn list_files(dir: &Path, suffix: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.path().is_file())
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.ends_with(suffix))
                .collect()
        })
        .unwrap_or_default();
    names.sort_unstable_by(|a, b| b.cmp(a));
    names
}

/// Percent-decoding for a query value.
fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'+' {
            out.push(b' ');
        } else if b == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(v) = hex {
                out.push(v);
                i += 3;
                continue;
            }
            out.push(b);
        } else {
            out.push(b);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests;
