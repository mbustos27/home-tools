//! The window's server over a real socket: what it answers, what it refuses, what every answer carries, and what the page it serves is allowed to contain.
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use jbod_ui::{Config, Providers, Running, assets, start};

struct Reply {
    status: u16,
    head: String,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<String> {
        self.head.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_string())
        })
    }
}

fn raw(port: u16, request: &str) -> Reply {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(request.as_bytes()).unwrap();
    let mut bytes = Vec::new();
    let _ = s.read_to_end(&mut bytes);
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    Reply { status, head: head.to_string(), body: body.to_string() }
}

fn get(port: u16, path: &str, extra: &str) -> Reply {
    raw(port, &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n{extra}\r\n"))
}

struct Fixture {
    running: Running,
    fail: Arc<AtomicBool>,
    panics: Arc<AtomicBool>,
}

fn fixture() -> Fixture {
    let fail = Arc::new(AtomicBool::new(false));
    let f = fail.clone();
    let panics = Arc::new(AtomicBool::new(false));
    let p = panics.clone();
    let providers = Providers {
        status: Box::new(move || {
            if p.load(Ordering::SeqCst) {
                panic!("a bug in the read");
            }
            if f.load(Ordering::SeqCst) { Err("the inventory could not be read".to_string()) } else { Ok(r#"{"verdict":"OK","drives":[]}"#.to_string()) }
        }),
        detail: Box::new(|kind, arg| match (kind, arg) {
            ("explain", "boom") => Err("no such drive".to_string()),
            ("doctor", _) => Ok(r#"[{"name":"state folder","state":"Ok","detail":"fine"}]"#.to_string()),
            (k, a) => Ok(serde_json::json!({ "kind": k, "arg": a }).to_string()),
        }),
        version: "9.9.9".to_string(),
    };
    let running = start(Config { port: 0, providers, background: false }).unwrap();
    wait_for(&running, |v| v["rev"].as_u64().unwrap_or(0) >= 1);
    Fixture { running, fail, panics }
}

fn envelope(port: u16) -> serde_json::Value {
    serde_json::from_str(&get(port, "/api/status", "").body).unwrap()
}

fn wait_for(running: &Running, ok: impl Fn(&serde_json::Value) -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        if ok(&envelope(running.port())) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the server did not reach the expected state in 10 s");
}

const HEADERS: [&str; 6] =
    ["Content-Security-Policy", "X-Frame-Options", "X-Content-Type-Options", "Referrer-Policy", "Cross-Origin-Resource-Policy", "Cache-Control"];

fn assert_headers(r: &Reply, what: &str) {
    for h in HEADERS {
        assert!(r.header(h).is_some(), "{what} lacks {h}: {}", r.head);
    }
    let csp = r.header("Content-Security-Policy").unwrap();
    assert!(csp.starts_with("default-src 'none'") && csp.contains("script-src 'self'") && csp.contains("style-src 'self'") && !csp.contains("unsafe"), "{csp}");
    assert_eq!(r.header("Cache-Control").as_deref(), Some("no-store"), "{what}");
}

#[test]
fn every_answer_carries_the_security_headers_errors_included() {
    let fx = fixture();
    let p = fx.running.port();
    let post = raw(p, &format!("POST /api/status HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"));
    let wrong_host = raw(p, "GET / HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n");
    let replies = [
        ("/", get(p, "/", "")),
        ("/index.html", get(p, "/index.html", "")),
        ("/style.css", get(p, "/style.css", "")),
        ("/app.js", get(p, "/app.js", "")),
        ("/favicon.svg", get(p, "/favicon.svg", "")),
        ("/api/status", get(p, "/api/status", "")),
        ("/api/doctor", get(p, "/api/doctor", "")),
        ("/api/explain?drive=R", get(p, "/api/explain?drive=R", "")),
        ("404", get(p, "/nothing", "")),
        ("400", get(p, "/api/explain", "")),
        ("502", get(p, "/api/explain?drive=boom", "")),
        ("403", get(p, "/api/status", "Origin: http://evil.example\r\n")),
        ("405", post),
        ("421", wrong_host),
    ];
    for (what, r) in &replies {
        assert_headers(r, what);
    }
    fx.running.stop();
}

#[test]
fn the_page_and_its_files_are_served_with_their_types() {
    let fx = fixture();
    let p = fx.running.port();
    for (path, ctype) in [("/", "text/html"), ("/style.css", "text/css"), ("/app.js", "text/javascript"), ("/favicon.svg", "image/svg+xml")] {
        let r = get(p, path, "");
        assert_eq!(r.status, 200, "{path}");
        assert!(r.header("Content-Type").unwrap().starts_with(ctype), "{path}: {}", r.head);
        assert!(!r.body.is_empty(), "{path}");
    }
    let head = raw(p, &format!("HEAD /app.js HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nConnection: close\r\n\r\n"));
    assert_eq!(head.status, 200);
    assert!(head.body.is_empty(), "HEAD has no body");
    fx.running.stop();
}

#[test]
fn only_get_and_head_are_answered_and_the_answer_says_so() {
    let fx = fixture();
    let p = fx.running.port();
    for method in ["POST", "PUT", "DELETE", "PATCH", "OPTIONS"] {
        let r = raw(p, &format!("{method} /api/status HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"));
        assert_eq!(r.status, 405, "{method}");
        assert_eq!(r.header("Allow").as_deref(), Some("GET, HEAD"), "{method}");
    }
    fx.running.stop();
}

#[test]
fn a_request_for_another_host_name_is_refused() {
    let fx = fixture();
    let p = fx.running.port();
    for host in ["evil.example", "127.0.0.1", "127.0.0.1:1", &format!("evil.example:{p}"), &format!("127.0.0.1.evil.example:{p}")] {
        let r = raw(p, &format!("GET /api/status HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"));
        assert_eq!(r.status, 421, "{host}");
    }
    let r = raw(p, &format!("GET /api/status HTTP/1.1\r\nHost: localhost:{p}\r\nConnection: close\r\n\r\n"));
    assert_eq!(r.status, 200, "localhost is the same machine");
    fx.running.stop();
}

#[test]
fn another_site_cannot_read_the_api_but_the_page_itself_can() {
    let fx = fixture();
    let p = fx.running.port();
    assert_eq!(get(p, "/api/status", "Origin: http://evil.example\r\n").status, 403);
    assert_eq!(get(p, "/api/status", "Origin: null\r\n").status, 403);
    assert_eq!(get(p, "/api/status", "Sec-Fetch-Site: cross-site\r\n").status, 403);
    assert_eq!(get(p, "/api/status", "Sec-Fetch-Site: same-site\r\n").status, 403);
    assert_eq!(get(p, "/api/doctor", "Origin: http://evil.example\r\n").status, 403);
    assert_eq!(get(p, "/api/explain?drive=R", "Origin: http://evil.example\r\n").status, 403);
    let own = format!("Origin: http://127.0.0.1:{p}\r\nSec-Fetch-Site: same-origin\r\n");
    assert_eq!(get(p, "/api/status", &own).status, 200);
    assert_eq!(get(p, "/api/status", "Sec-Fetch-Site: none\r\n").status, 200, "typed into the address bar");
    assert_eq!(get(p, "/", "Sec-Fetch-Site: cross-site\r\n").status, 200, "a link to the page is not a read of the data");
    fx.running.stop();
}

#[test]
fn the_questions_need_a_drive_and_an_error_is_never_an_empty_success() {
    let fx = fixture();
    let p = fx.running.port();
    for path in ["/api/explain", "/api/history", "/api/explain?drive=", "/api/history?drive="] {
        let r = get(p, path, "");
        assert_eq!(r.status, 400, "{path}");
        assert!(r.body.contains("error"), "{path}: {}", r.body);
    }
    let too_long = format!("/api/explain?drive={}", "a".repeat(201));
    assert_eq!(get(p, &too_long, "").status, 400);
    let r = get(p, "/api/explain?drive=boom", "");
    assert_eq!(r.status, 502);
    assert!(r.body.contains("no such drive"), "{}", r.body);
    fx.running.stop();
}

#[test]
fn a_drive_name_is_decoded_once_and_handed_over_as_text() {
    let fx = fixture();
    let p = fx.running.port();
    let v: serde_json::Value = serde_json::from_str(&get(p, "/api/history?drive=Steam%20Games+SSD", "").body).unwrap();
    assert_eq!(v["kind"], "history");
    assert_eq!(v["arg"], "Steam Games SSD");
    let v: serde_json::Value = serde_json::from_str(&get(p, "/api/explain?drive=100%25", "").body).unwrap();
    assert_eq!(v["arg"], "100%");
    let v: serde_json::Value = serde_json::from_str(&get(p, "/api/explain?drive=R%", "").body).unwrap();
    assert_eq!(v["arg"], "R%", "a stray percent sign stays");
    fx.running.stop();
}

#[test]
fn the_status_envelope_says_how_old_the_picture_is_and_keeps_the_last_good_one_when_a_read_fails() {
    let fx = fixture();
    let p = fx.running.port();
    let first = envelope(p);
    assert_eq!(first["version"], "9.9.9");
    assert_eq!(first["status"]["verdict"], "OK");
    assert!(first["error"].is_null());
    assert!(first["ageSeconds"].as_u64().is_some() && first["generatedAtEpoch"].as_u64().unwrap() > 1_700_000_000, "{first}");
    fx.fail.store(true, Ordering::SeqCst);
    let before = first["rev"].as_u64().unwrap();
    assert_eq!(get(p, "/api/status?refresh=1", "").status, 200);
    wait_for(&fx.running, |v| v["rev"].as_u64().unwrap_or(0) > before);
    let after = envelope(p);
    assert_eq!(after["error"], "the inventory could not be read");
    assert_eq!(after["status"]["verdict"], "OK", "the last good picture is still shown, with the failure beside it");
    fx.running.stop();
}

#[test]
fn forced_refreshes_are_spaced_out_so_the_page_cannot_hammer_the_machine() {
    let fx = fixture();
    let p = fx.running.port();
    let start_rev = envelope(p)["rev"].as_u64().unwrap();
    get(p, "/api/status?refresh=1", "");
    wait_for(&fx.running, |v| v["rev"].as_u64().unwrap_or(0) > start_rev);
    let after_first = envelope(p)["rev"].as_u64().unwrap();
    for _ in 0..5 {
        get(p, "/api/status?refresh=1", "");
    }
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(envelope(p)["rev"].as_u64().unwrap(), after_first, "five more asks inside the gap read nothing");
    fx.running.stop();
}

#[test]
fn the_embedded_page_has_no_way_to_run_text_it_did_not_ship_with() {
    for (name, text) in assets() {
        for banned in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval(", "new Function", "setTimeout(\"", "setInterval(\""] {
            assert!(!text.contains(banned), "{name} contains {banned}");
        }
    }
    let html = assets().iter().find(|(n, _)| *n == "index.html").unwrap().1;
    assert!(!html.contains("style="), "no inline style attribute: the policy would refuse it");
    assert!(!html.contains("onclick") && !html.contains("onload"), "no inline handlers");
    for (i, _) in html.match_indices("<script") {
        let tag = &html[i..html[i..].find('>').map(|j| i + j).unwrap()];
        assert!(tag.contains("src=\"/app.js\""), "an inline script: {tag}");
    }
    let css = assets().iter().find(|(n, _)| *n == "style.css").unwrap().1;
    assert!(!css.contains("@import") && !css.contains("url(http"), "nothing is loaded from elsewhere");
    let js = assets().iter().find(|(n, _)| *n == "app.js").unwrap().1;
    // the SVG namespace is an identifier, not an address
    let js_without_namespace = js.replace("http://www.w3.org/2000/svg", "");
    assert!(!js_without_namespace.contains("http://") && !js_without_namespace.contains("https://"), "the page talks only to its own server");
    assert!(!js.contains("method: \"POST\"") && !js.contains("method:\"POST\""), "the page sends nothing but GET");
}

#[test]
fn a_failed_read_does_not_make_the_old_picture_look_new() {
    let fx = fixture();
    let p = fx.running.port();
    let first = envelope(p);
    let ok_at = first["generatedAtEpoch"].as_u64().unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    fx.fail.store(true, Ordering::SeqCst);
    get(p, "/api/status?refresh=1", "");
    wait_for(&fx.running, |v| !v["error"].is_null());
    let after = envelope(p);
    assert_eq!(after["generatedAtEpoch"].as_u64().unwrap(), ok_at, "the picture keeps the time of the read that made it");
    assert!(after["ageSeconds"].as_u64().unwrap() >= 1, "and it keeps getting older: {after}");
    fx.running.stop();
}

#[test]
fn a_read_that_panics_is_a_failed_read_and_the_next_one_still_happens() {
    let fx = fixture();
    let p = fx.running.port();
    let before = envelope(p)["rev"].as_u64().unwrap();
    fx.panics.store(true, Ordering::SeqCst);
    get(p, "/api/status?refresh=1", "");
    wait_for(&fx.running, |v| v["rev"].as_u64().unwrap_or(0) > before);
    let failed = envelope(p);
    assert!(failed["error"].as_str().unwrap().contains("internal error"), "{failed}");
    assert_eq!(failed["collecting"], false, "the flag is cleared, so a refresh is not refused for ever");
    assert_eq!(failed["status"]["verdict"], "OK", "the last good picture is kept");
    fx.panics.store(false, Ordering::SeqCst);
    std::thread::sleep(jbod_ui::FORCE_GAP + Duration::from_millis(200));
    let rev = failed["rev"].as_u64().unwrap();
    assert_eq!(get(p, "/api/status?refresh=1", "").status, 200);
    wait_for(&fx.running, |v| v["rev"].as_u64().unwrap_or(0) > rev && v["error"].is_null());
    fx.running.stop();
}

#[test]
fn a_forced_refresh_says_what_it_did() {
    let fx = fixture();
    let p = fx.running.port();
    assert_eq!(envelope(p)["refresh"], "none");
    let first: serde_json::Value = serde_json::from_str(&get(p, "/api/status?refresh=1", "").body).unwrap();
    assert_eq!(first["refresh"], "started");
    wait_for(&fx.running, |v| v["rev"].as_u64().unwrap_or(0) >= 2 && v["collecting"] == false);
    let second: serde_json::Value = serde_json::from_str(&get(p, "/api/status?refresh=1", "").body).unwrap();
    assert_eq!(second["refresh"], "too-soon");
    fx.running.stop();
}

#[test]
fn only_real_percent_escapes_are_decoded() {
    let fx = fixture();
    let p = fx.running.port();
    for (query, want) in [("%2B1", "+1"), ("%+1", "% 1"), ("%zz", "%zz"), ("%4", "%4"), ("a%7Cb", "a|b")] {
        let v: serde_json::Value = serde_json::from_str(&get(p, &format!("/api/explain?drive={query}"), "").body).unwrap();
        assert_eq!(v["arg"], want, "{query}");
    }
    fx.running.stop();
}
