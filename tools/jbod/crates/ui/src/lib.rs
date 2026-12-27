//! The window's server. It only reads: GET and HEAD, bound to 127.0.0.1, answering with JSON the caller builds and three embedded files. It never runs a command, never writes a file and
//! knows nothing about drives: `Providers` hands it text, so this crate is tested with fixtures and the program decides what the text is.
//!
//! Safety rules (each has a test): the Host header must name this address exactly (a web page on another site cannot reach it through DNS rebinding); an Origin or Sec-Fetch-Site that
//! says another site is refused; every response carries a strict Content-Security-Policy and `no-store`; no `Access-Control-*` header is ever sent; any method but GET or HEAD is 405;
//! only the exact routes below exist.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

const INDEX_HTML: &str = include_str!("../assets/index.html");
const STYLE_CSS: &str = include_str!("../assets/style.css");
const APP_JS: &str = include_str!("../assets/app.js");
const FAVICON_SVG: &str = include_str!("../assets/favicon.svg");

/// How often the collector refreshes the snapshot by itself, and the least gap between two forced refreshes.
pub const REFRESH_EVERY: Duration = Duration::from_secs(25);
pub const FORCE_GAP: Duration = Duration::from_secs(5);

/// The text the server serves. `status` is the whole picture as JSON (called on a background thread: it may take seconds); `detail` answers one drive's question (`explain`, `history`) or
/// the checks (`doctor`) on demand. An `Err` becomes an explicit error answer, never an empty success.
pub type StatusFn = Box<dyn Fn() -> Result<String, String> + Send + Sync>;
pub type DetailFn = Box<dyn Fn(&str, &str) -> Result<String, String> + Send + Sync>;

pub struct Providers {
    pub status: StatusFn,
    pub detail: DetailFn,
    pub version: String,
}

pub struct Config {
    /// 0 asks the system for a free port.
    pub port: u16,
    pub providers: Providers,
    /// Collect once at once and then every `REFRESH_EVERY`; tests set false and use `refresh=1`.
    pub background: bool,
}

/// `ok_epoch` is when the last read that WORKED finished: a failed read changes `error` and `rev` but never the age of the picture that is still shown.
#[derive(Default)]
struct Snapshot {
    json: Option<serde_json::Value>,
    error: Option<String>,
    rev: u64,
    ok_epoch: u64,
}

struct Shared {
    providers: Providers,
    snap: Mutex<Snapshot>,
    wake: Condvar,
    collecting: AtomicBool,
    last_force: Mutex<Option<Instant>>,
    rev: AtomicU64,
    port: u16,
}

pub struct Running {
    server: Arc<Server>,
    shared: Arc<Shared>,
    port: u16,
    stop: Arc<AtomicBool>,
    accept: Option<thread::JoinHandle<()>>,
}

impl Running {
    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }
    /// Block until the server is stopped (it never is, in the program: the process ends).
    pub fn wait(mut self) {
        if let Some(h) = self.accept.take() {
            let _ = h.join();
        }
    }
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.shared.wake.notify_all();
        self.server.unblock();
        if let Some(h) = self.accept.take() {
            let _ = h.join();
        }
    }
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("a header made of fixed ASCII")
}

/// On every response, errors included.
fn security_headers() -> Vec<Header> {
    vec![
        header(
            "Content-Security-Policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; object-src 'none'",
        ),
        header("X-Frame-Options", "DENY"),
        header("X-Content-Type-Options", "nosniff"),
        header("Referrer-Policy", "no-referrer"),
        header("Cross-Origin-Resource-Policy", "same-origin"),
        header("Cache-Control", "no-store"),
    ]
}

fn respond(request: Request, status: u16, content_type: &str, body: &str, extra: &[(&str, &str)]) {
    let head = request.method() == &Method::Head;
    let mut response = Response::from_string(if head { "" } else { body }).with_status_code(StatusCode(status));
    response.add_header(header("Content-Type", content_type));
    for h in security_headers() {
        response.add_header(h);
    }
    for (k, v) in extra {
        response.add_header(header(k, v));
    }
    let _ = request.respond(response);
}

fn text_error(request: Request, status: u16, message: &str) {
    let extra: &[(&str, &str)] = if status == 405 { &[("Allow", "GET, HEAD")] } else { &[] };
    respond(request, status, "text/plain; charset=utf-8", message, extra);
}

fn json_error(request: Request, status: u16, message: &str) {
    let body = serde_json::json!({ "error": message }).to_string();
    respond(request, status, "application/json; charset=utf-8", &body, &[]);
}

fn request_header(request: &Request, name: &str) -> Option<String> {
    request.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str().to_string())
}

/// Percent-decode a query value (`%20`, `+`), nothing else.
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
                out.push(u8::from_str_radix(hex, 16).unwrap_or(b'%'));
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_of(url: &str) -> (String, BTreeMap<String, String>) {
    let (path, q) = url.split_once('?').unwrap_or((url, ""));
    let mut map = BTreeMap::new();
    for pair in q.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(decode(k), decode(v));
    }
    (path.to_string(), map)
}

fn now_epoch() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Clears the "a read is running" flag however the read ends, a panic included.
struct Collecting<'a>(&'a AtomicBool);

impl Drop for Collecting<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn collect_once(shared: &Shared) {
    shared.collecting.store(true, Ordering::SeqCst);
    let _running = Collecting(&shared.collecting);
    // a read that panics is a failed read, said so: the collector goes on and the page is told
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (shared.providers.status)()))
        .unwrap_or_else(|_| Err("reading the drives stopped on an internal error".to_string()))
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).map_err(|e| format!("the status was not JSON: {e}")));
    let mut snap = shared.snap.lock().unwrap_or_else(|e| e.into_inner());
    match result {
        Ok(v) => {
            snap.json = Some(v);
            snap.error = None;
            snap.ok_epoch = now_epoch();
        }
        // keep the last good picture, with its own age, and say the newest attempt failed
        Err(e) => snap.error = Some(e),
    }
    snap.rev = shared.rev.fetch_add(1, Ordering::SeqCst) + 1;
}

/// `refresh` says what a `?refresh=1` did: "none" (not asked), "started", "too-soon" (inside the gap) or "busy" (a read is already running).
fn status_body(shared: &Shared, refresh: &str) -> String {
    let snap = shared.snap.lock().unwrap_or_else(|e| e.into_inner());
    let age = (snap.ok_epoch > 0).then(|| now_epoch().saturating_sub(snap.ok_epoch));
    serde_json::json!({
        "rev": snap.rev,
        "generatedAtEpoch": (snap.ok_epoch > 0).then_some(snap.ok_epoch),
        "ageSeconds": age,
        "collecting": shared.collecting.load(Ordering::SeqCst),
        "refresh": refresh,
        "error": snap.error,
        "version": shared.providers.version,
        "status": snap.json,
    })
    .to_string()
}

fn handle(request: Request, shared: Arc<Shared>) {
    let host_ok = request_header(&request, "Host").is_some_and(|h| h == format!("127.0.0.1:{}", shared.port) || h == format!("localhost:{}", shared.port));
    if !host_ok {
        return text_error(request, 421, "This address is not this window's.");
    }
    if request.method() != &Method::Get && request.method() != &Method::Head {
        return text_error(request, 405, "Only GET and HEAD.");
    }
    let (path, query) = query_of(request.url());
    if path.starts_with("/api/") {
        let own = [format!("http://127.0.0.1:{}", shared.port), format!("http://localhost:{}", shared.port)];
        if request_header(&request, "Origin").is_some_and(|o| !own.contains(&o)) {
            return json_error(request, 403, "Another origin.");
        }
        if request_header(&request, "Sec-Fetch-Site").is_some_and(|s| s != "same-origin" && s != "none") {
            return json_error(request, 403, "Another site.");
        }
    }
    match path.as_str() {
        "/" | "/index.html" => respond(request, 200, "text/html; charset=utf-8", INDEX_HTML, &[]),
        "/style.css" => respond(request, 200, "text/css; charset=utf-8", STYLE_CSS, &[]),
        "/app.js" => respond(request, 200, "text/javascript; charset=utf-8", APP_JS, &[]),
        "/favicon.svg" => respond(request, 200, "image/svg+xml", FAVICON_SVG, &[]),
        "/api/status" => {
            let mut refresh = "none";
            if query.get("refresh").is_some_and(|v| v == "1") {
                let mut last = shared.last_force.lock().unwrap_or_else(|e| e.into_inner());
                refresh = if shared.collecting.load(Ordering::SeqCst) {
                    "busy"
                } else if last.is_none_or(|t| t.elapsed() >= FORCE_GAP) {
                    *last = Some(Instant::now());
                    shared.wake.notify_all();
                    "started"
                } else {
                    "too-soon"
                };
            }
            respond(request, 200, "application/json; charset=utf-8", &status_body(&shared, refresh), &[]);
        }
        "/api/explain" | "/api/history" => {
            let Some(drive) = query.get("drive").filter(|d| !d.is_empty() && d.len() <= 200) else {
                return json_error(request, 400, "Say which drive: ?drive=R");
            };
            let kind = path.trim_start_matches("/api/");
            match (shared.providers.detail)(kind, drive) {
                Ok(body) => respond(request, 200, "application/json; charset=utf-8", &body, &[]),
                Err(e) => json_error(request, 502, &e),
            }
        }
        "/api/doctor" => match (shared.providers.detail)("doctor", "") {
            Ok(body) => respond(request, 200, "application/json; charset=utf-8", &body, &[]),
            Err(e) => json_error(request, 502, &e),
        },
        _ => text_error(request, 404, "Not here."),
    }
}

/// Start the server. It returns at once; the collector and the accept loop run on their own threads.
pub fn start(config: Config) -> Result<Running, String> {
    let server = Server::http(("127.0.0.1", config.port)).map_err(|e| format!("could not listen on 127.0.0.1:{}: {e}", config.port))?;
    let port = server.server_addr().to_ip().map(|a| a.port()).ok_or("the server has no IP address")?;
    let server = Arc::new(server);
    let shared = Arc::new(Shared {
        providers: config.providers,
        snap: Mutex::new(Snapshot::default()),
        wake: Condvar::new(),
        collecting: AtomicBool::new(false),
        last_force: Mutex::new(None),
        rev: AtomicU64::new(0),
        port,
    });
    let stop = Arc::new(AtomicBool::new(false));
    {
        let (shared, stop, background) = (shared.clone(), stop.clone(), config.background);
        thread::spawn(move || {
            collect_once(&shared); // the first picture is read at once; `background` only decides whether it is refreshed on its own
            let gate = Mutex::new(());
            loop {
                let guard = gate.lock().unwrap_or_else(|e| e.into_inner());
                let timeout = if background { REFRESH_EVERY } else { Duration::from_secs(3600) };
                let _ = shared.wake.wait_timeout(guard, timeout).unwrap_or_else(|e| e.into_inner());
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                collect_once(&shared);
            }
        });
    }
    let accept = {
        let (server, shared, stop) = (server.clone(), shared.clone(), stop.clone());
        thread::spawn(move || {
            for request in server.incoming_requests() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let shared = shared.clone();
                // a request that panics ends that request only
                thread::spawn(move || {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(request, shared)));
                });
            }
        })
    };
    Ok(Running { server, shared, port, stop, accept: Some(accept) })
}

/// The embedded files, for tests that check what they contain.
pub fn assets() -> [(&'static str, &'static str); 4] {
    [("index.html", INDEX_HTML), ("style.css", STYLE_CSS), ("app.js", APP_JS), ("favicon.svg", FAVICON_SVG)]
}
