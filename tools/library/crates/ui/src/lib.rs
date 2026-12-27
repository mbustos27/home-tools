//! The window's server. It only reads: GET and HEAD, bound to 127.0.0.1, answering with JSON the caller builds and four embedded files. It never runs a command, never writes a file and knows
//! nothing about the library: `Provider` hands it text, so this crate is tested with fixtures and the program decides what the text is.
//!
//! Safety rules (each has a test): the Host header must name this address exactly (a web page on another site cannot reach it through DNS rebinding); an Origin or Sec-Fetch-Site that says
//! another site is refused; every response carries a strict Content-Security-Policy and `no-store`; no `Access-Control-*` header is ever sent; any method but GET or HEAD is 405; only the
//! exact routes below exist.
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

const INDEX_HTML: &str = include_str!("../assets/index.html");
const STYLE_CSS: &str = include_str!("../assets/style.css");
const APP_JS: &str = include_str!("../assets/app.js");
const LOGIC_JS: &str = include_str!("../assets/logic.js");
const FAVICON_SVG: &str = include_str!("../assets/favicon.svg");

/// The longest search text the server accepts.
pub const MAX_QUERY: usize = 200;

/// What one request asks for. Every text is at most `MAX_QUERY` characters; an empty one means "any". `fresh` asks for a new read of the drive instead of one a moment old.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub q: String,
    pub shelf: String,
    pub state: String,
    pub basis: String,
    pub fresh: bool,
}

/// Answers one read of the library as JSON text. An `Err` becomes an explicit error answer, never an empty success.
pub type Provider = Box<dyn Fn(&Query) -> Result<String, String> + Send + Sync>;

pub struct Config {
    /// 0 asks the system for a free port.
    pub port: u16,
    pub provider: Provider,
}

pub struct Running {
    server: Arc<Server>,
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
        self.server.unblock();
        if let Some(h) = self.accept.take() {
            let _ = h.join();
        }
    }
}

struct Shared {
    provider: Provider,
    port: u16,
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
        "/logic.js" => respond(request, 200, "text/javascript; charset=utf-8", LOGIC_JS, &[]),
        "/favicon.svg" => respond(request, 200, "image/svg+xml", FAVICON_SVG, &[]),
        "/api/library" => {
            let text = |name: &str| query.get(name).cloned().unwrap_or_default();
            let asked =
                Query { q: text("q"), shelf: text("shelf"), state: text("state"), basis: text("basis"), fresh: query.get("fresh").is_some_and(|v| v == "1") };
            if [&asked.q, &asked.shelf, &asked.state, &asked.basis].iter().any(|t| t.chars().count() > MAX_QUERY) {
                return json_error(request, 400, "The search text is too long.");
            }
            // a read that panics is a failed read, said so: the server goes on
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (shared.provider)(&asked)))
                .unwrap_or_else(|_| Err("reading the library stopped on an internal error".to_string()));
            match result {
                Ok(body) => respond(request, 200, "application/json; charset=utf-8", &body, &[]),
                Err(e) => json_error(request, 502, &e),
            }
        }
        _ => text_error(request, 404, "Not here."),
    }
}

/// Start the server. It returns at once; the accept loop runs on its own thread.
pub fn start(config: Config) -> Result<Running, String> {
    let server = Server::http(("127.0.0.1", config.port)).map_err(|e| format!("could not listen on 127.0.0.1:{}: {e}", config.port))?;
    let port = server.server_addr().to_ip().map(|a| a.port()).ok_or("the server has no IP address")?;
    let server = Arc::new(server);
    let shared = Arc::new(Shared { provider: config.provider, port });
    let stop = Arc::new(AtomicBool::new(false));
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
    Ok(Running { server, port, stop, accept: Some(accept) })
}

/// The embedded files, for tests that check what they contain.
pub fn assets() -> [(&'static str, &'static str); 5] {
    [("index.html", INDEX_HTML), ("style.css", STYLE_CSS), ("logic.js", LOGIC_JS), ("app.js", APP_JS), ("favicon.svg", FAVICON_SVG)]
}
