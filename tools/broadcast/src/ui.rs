//! `broadcast ui`: a read-only window onto `broadcast status`, served on this machine only.
//!
//! Rules: bound to 127.0.0.1; answers only requests addressed to itself (so another site cannot reach it through a
//! DNS trick); GET only; nothing here writes a file or runs anything but read-only git calls. The release check looks
//! only at folders the registry names.
//! The page places every value in the document as text, never as markup, and may load scripts and styles only from
//! this server. Requests are answered one at a time, which is fine for one person on one machine.

use crate::{Row, read, status_rows, today};
use broadcast::hub::Hub;
use broadcast::{Doc, fmt_date};
use chrono::NaiveDate;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub const DEFAULT_PORT: u16 = 8784;
/// A folder with uncommitted files and no edit for this many days is called stalled.
pub const STALL_DAYS: i64 = 14;
/// The header the page's script adds to its own requests.
pub const PAGE_MARKER: &str = "X-Broadcast";
/// Longer addresses are refused before anything is parsed; nothing here needs more.
const MAX_URL: usize = 300;
const INDEX: &str = include_str!("ui/index.html");
const APP_JS: &str = include_str!("ui/app.js");
const APP_CSS: &str = include_str!("ui/app.css");
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

#[derive(Debug, PartialEq)]
pub struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
}

fn plain(status: u16, body: &str) -> Reply {
    Reply { status, content_type: "text/plain; charset=utf-8", body: body.to_owned() }
}

/// What the server needs to know about one request.
pub struct Request<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub host: Option<&'a str>,
    pub origin: Option<&'a str>,
    /// The browser's own statement of where the request came from (`Sec-Fetch-Site`), when it sends one.
    pub fetch_site: Option<&'a str>,
    /// The page's script marks its requests with a header another site cannot add without asking first.
    pub from_page: bool,
}

/// True when the browser says the request came from a different site.
pub fn cross_site(fetch_site: Option<&str>) -> bool {
    fetch_site.is_some_and(|s| !s.eq_ignore_ascii_case("same-origin") && !s.eq_ignore_ascii_case("none"))
}

/// Sent with every answer, errors included.
pub fn headers(content_type: &'static str) -> [(&'static str, &'static str); 5] {
    [
        ("Content-Type", content_type),
        ("X-Content-Type-Options", "nosniff"),
        ("Content-Security-Policy", CSP),
        ("Referrer-Policy", "no-referrer"),
        ("Cache-Control", "no-store"),
    ]
}

/// The whole decision for one request: who may ask, then what they get. No sockets here, so every rule is testable.
pub fn answer(port: u16, r: &Request, data: impl Fn(&str) -> Option<Value>) -> Reply {
    if cross_site(r.fetch_site) {
        return plain(403, "requests from other sites are refused");
    }
    // The data route answers only the page's own script, so a plain link or image tag on another site cannot read it.
    if r.url.starts_with("/api/") && !r.from_page {
        return plain(403, "data routes answer only this window's own page");
    }
    let me = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !r.host.is_some_and(|h| me.iter().any(|m| m.eq_ignore_ascii_case(h))) {
        return plain(403, "this server answers only requests addressed to it on this machine");
    }
    if r.origin.is_some_and(|o| !me.iter().any(|m| o.eq_ignore_ascii_case(&format!("http://{m}")))) {
        return plain(403, "requests from other sites are refused");
    }
    if r.method != "GET" {
        return plain(405, "read-only: GET is the only method");
    }
    if r.url.len() > MAX_URL {
        return plain(414, "address too long");
    }
    let path = r.url.split_once('?').map_or(r.url, |(p, _)| p);
    let page = |content_type, body: &str| Reply { status: 200, content_type, body: body.to_owned() };
    match path {
        "/" => page("text/html; charset=utf-8", INDEX),
        "/app.js" => page("text/javascript; charset=utf-8", APP_JS),
        "/app.css" => page("text/css; charset=utf-8", APP_CSS),
        _ => match r.url.strip_prefix("/api/").and_then(data) {
            Some(v) => page("application/json; charset=utf-8", &v.to_string()),
            None => plain(404, "not found"),
        },
    }
}

/// A name as the page's `encodeURIComponent` writes it, so an asked-for folder is only ever compared, never decoded.
fn encoded(name: &str) -> String {
    name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The release check of one registry folder: release-scrub's own report, or why there is none.
fn check_json(hub: &Hub, query: &str) -> Value {
    let folder = query.split('&').find_map(|p| p.strip_prefix("folder=")).unwrap_or("");
    let Some(f) = hub.projects.iter().flat_map(|p| hub.status_folders(p)).find(|f| encoded(&f.name) == folder) else {
        return json!({"error": "The registry has no such folder."});
    };
    match release_scrub::check(&f.path, query.split('&').any(|p| p == "history=1")) {
        Ok(report) => serde_json::from_str(&report).unwrap_or_else(|e| json!({"error": e.to_string()})),
        Err(e) => json!({"error": e.message}),
    }
}

/// Every session the usage-limit watchdog has a record of, newest first.
pub fn ledgers() -> Vec<(PathBuf, Result<lw::ledger::Ledger, String>)> {
    let dir = std::env::var_os("BROADCAST_WORK_LEDGER").filter(|p| !p.is_empty()).map(PathBuf::from);
    let dir = dir.or_else(|| lw::ledger::resolve_path(None, Some("x")).ok().and_then(|p| p.parent().map(Path::to_path_buf)));
    let files = dir.and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().map(|e| e.path());
    let mut all: Vec<_> = files.filter(|p| p.extension().is_some_and(|x| x == "json")).map(|p| (p.clone(), lw::ledger::Store::new(p).read())).collect();
    // Written with the local offset, so the texts are not in time order when that changed.
    let when = |l: &Result<lw::ledger::Ledger, String>| l.as_ref().ok().and_then(|l| chrono::DateTime::parse_from_rfc3339(&l.updated).ok());
    all.sort_by(|a, b| when(&b.1).cmp(&when(&a.1)).then_with(|| a.0.cmp(&b.0)));
    all
}

fn watchdog_json() -> Value {
    let one = |(path, l): (PathBuf, Result<lw::ledger::Ledger, String>)| match l {
        Err(e) => json!({"file": path.file_name().map(|n| n.to_string_lossy().into_owned()), "error": e}),
        Ok(l) => json!({
            "project": l.project, "updated": l.updated, "unattended": l.run.unattended, "tripped": l.run.herd_tripped,
            "wake": l.wake, "agents": l.agents, "log": l.log.iter().rev().take(20).collect::<Vec<_>>(),
        }),
    };
    json!({"sessions": ledgers().into_iter().map(one).collect::<Vec<_>>()})
}

fn row_json(r: &Row) -> Value {
    let dirty: Option<u32> = r.dirty.parse().ok();
    let stalled = dirty.is_some_and(|n| n > 0) && r.edited_days.is_some_and(|d| d >= STALL_DAYS);
    json!({
        "name": r.folder, "worktree": r.worktree, "branch": r.branch,
        "dirty": dirty, "last": r.last, "edited": r.edited, "editedDays": r.edited_days, "stalled": stalled,
        "subject": r.subject, "handoffs": r.handoffs, "notes": r.notes_live, "damaged": r.damaged,
    })
}

/// Everything the page shows, read fresh from the registry, git and the notes files.
pub fn status_json(hub: &Hub, user_file: &Path, today: NaiveDate) -> Value {
    let mut projects: Vec<Value> = Vec::new();
    let rows = status_rows(hub, None, today);
    for p in &hub.projects {
        let folders: Vec<Value> = rows.iter().filter(|(q, _)| q.key == p.key).map(|(_, r)| row_json(r)).collect();
        projects.push(json!({"key": p.key, "name": p.claude_ai, "folders": folders}));
    }
    let notes: Vec<Value> = match read(user_file).ok().and_then(|s| Doc::parse(&s).ok()) {
        Some(d) => d.live(today).iter().map(|n| json!({"id": n.id, "added": fmt_date(n.added), "until": n.until.map(fmt_date), "text": n.text})).collect(),
        None => Vec::new(),
    };
    json!({
        "ok": true,
        "today": today.format("%Y-%m-%d").to_string(),
        "registry": hub.path.display().to_string(),
        "model": hub.model,
        "stallDays": STALL_DAYS,
        "notes": notes,
        "projects": projects,
    })
}

fn open_in_browser(url: &str) {
    #[cfg(windows)]
    let started = std::process::Command::new("cmd").args(["/C", "start", "", url]).spawn();
    #[cfg(target_os = "macos")]
    let started = std::process::Command::new("open").arg(url).spawn();
    #[cfg(not(any(windows, target_os = "macos")))]
    let started = std::process::Command::new("xdg-open").arg(url).spawn();
    if started.is_err() {
        println!("Could not open a browser; open {url} yourself.");
    }
}

/// Serves until the process is stopped.
pub fn serve(hub: Hub, user_file: PathBuf, port: u16, open: bool) -> Result<(), String> {
    let server = tiny_http::Server::http(("127.0.0.1", port))
        .map_err(|e| format!("cannot listen on 127.0.0.1:{port}: {e}. Another program may be using it; try --port."))?;
    let url = format!("http://127.0.0.1:{port}/");
    println!("broadcast window: {url}  (read-only; Ctrl+C to stop)");
    if open {
        open_in_browser(&url);
    }
    for request in server.incoming_requests() {
        let header = |name: &str| request.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str().to_owned());
        let (host, origin, fetch_site) = (header("Host"), header("Origin"), header("Sec-Fetch-Site"));
        let asked = Request {
            method: request.method().as_str(),
            url: request.url(),
            host: host.as_deref(),
            origin: origin.as_deref(),
            fetch_site: fetch_site.as_deref(),
            from_page: header(PAGE_MARKER).is_some(),
        };
        let reply = answer(port, &asked, |what| {
            let (path, query) = what.split_once('?').unwrap_or((what, ""));
            match path {
                "status" => Some(status_json(&hub, &user_file, today())),
                "check" => Some(check_json(&hub, query)),
                "watchdog" => Some(watchdog_json()),
                _ => None,
            }
        });
        let mut response = tiny_http::Response::from_string(reply.body).with_status_code(reply.status);
        for (name, value) in headers(reply.content_type) {
            if let Ok(h) = tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes()) {
                response.add_header(h);
            }
        }
        let _ = request.respond(response);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: Option<&str> = Some("127.0.0.1:8784");
    fn ask<'a>(method: &'a str, url: &'a str, host: Option<&'a str>, origin: Option<&'a str>, fetch: Option<&'a str>, from_page: bool) -> Request<'a> {
        Request { method, url, host, origin, fetch_site: fetch, from_page }
    }
    fn data(what: &str) -> Option<Value> {
        (what == "status").then(|| json!({"ok": true}))
    }

    #[test]
    fn only_requests_addressed_to_this_machine_are_answered() {
        for host in [None, Some("evil.example"), Some("127.0.0.1:9999"), Some("evil.example:8784"), Some("127.0.0.1.evil.example:8784")] {
            assert_eq!(answer(8784, &ask("GET", "/", host, None, None, false), data).status, 403, "{host:?}");
        }
        for host in [Some("127.0.0.1:8784"), Some("localhost:8784"), Some("LOCALHOST:8784")] {
            assert_eq!(answer(8784, &ask("GET", "/", host, None, None, false), data).status, 200, "{host:?}");
        }
    }

    #[test]
    fn other_sites_and_other_methods_are_refused() {
        let page = Some("http://127.0.0.1:8784");
        assert_eq!(answer(8784, &ask("GET", "/api/status", HOST, Some("http://evil.example"), None, true), data).status, 403);
        assert_eq!(answer(8784, &ask("GET", "/api/status", HOST, page, Some("cross-site"), true), data).status, 403);
        assert_eq!(answer(8784, &ask("GET", "/api/status", HOST, page, Some("same-origin"), true), data).status, 200);
        for m in ["POST", "PUT", "DELETE", "PATCH"] {
            assert_eq!(answer(8784, &ask(m, "/", HOST, None, None, true), data).status, 405, "{m}");
        }
    }

    #[test]
    fn the_data_route_answers_only_the_pages_own_script() {
        assert_eq!(answer(8784, &ask("GET", "/api/status", HOST, None, None, false), data).status, 403);
        let r = answer(8784, &ask("GET", "/api/status", HOST, None, None, true), data);
        assert_eq!((r.status, r.body.as_str()), (200, r#"{"ok":true}"#));
    }

    #[test]
    fn pages_are_served_and_unknown_or_long_addresses_are_not() {
        for (url, ct) in [("/", "text/html"), ("/app.js", "text/javascript"), ("/app.css", "text/css")] {
            let r = answer(8784, &ask("GET", url, HOST, None, None, false), data);
            assert!(r.status == 200 && r.content_type.starts_with(ct) && !r.body.is_empty(), "{url}");
        }
        assert_eq!(answer(8784, &ask("GET", "/nope", HOST, None, None, false), data).status, 404);
        assert_eq!(answer(8784, &ask("GET", "/api/nope", HOST, None, None, true), data).status, 404);
        let long = format!("/{}", "a".repeat(MAX_URL));
        assert_eq!(answer(8784, &ask("GET", &long, HOST, None, None, false), data).status, 414);
    }

    #[test]
    fn every_answer_carries_the_safety_headers() {
        let h = headers("text/plain");
        assert!(h.iter().any(|(k, v)| *k == "Content-Security-Policy" && v.contains("default-src 'none'") && v.contains("script-src 'self'")));
        assert!(h.iter().any(|(k, v)| *k == "Cache-Control" && *v == "no-store"));
        assert!(h.iter().any(|(k, v)| *k == "X-Content-Type-Options" && *v == "nosniff"));
    }

    #[test]
    fn the_page_never_writes_markup_from_data() {
        // Text from commit subjects and notes must reach the document as text only.
        for banned in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval(", "new Function"] {
            assert!(!APP_JS.contains(banned), "app.js uses {banned}");
        }
    }
}
