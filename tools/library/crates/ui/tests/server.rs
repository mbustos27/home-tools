//! The window's server over a real socket: what it answers, what it refuses, what every answer carries, and what the page it serves is allowed to contain.
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use library_ui::{Config, MAX_QUERY, Query, Running, assets, start};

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
    asked: Arc<Mutex<Vec<Query>>>,
}

fn fixture() -> Fixture {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    let provider = Box::new(move |query: &Query| {
        log.lock().unwrap().push(query.clone());
        let q = query.q.as_str();
        match q {
            "boom" => Err("the drive could not be read".to_string()),
            "panic" => panic!("a bug in the read"),
            _ => Ok(serde_json::json!({ "q": q, "rows": [] }).to_string()),
        }
    });
    Fixture { running: start(Config { port: 0, provider }).unwrap(), asked }
}

#[test]
fn the_page_and_its_files_are_served_with_the_right_types() {
    let f = fixture();
    let port = f.running.port();
    for (path, kind) in [
        ("/", "text/html"),
        ("/index.html", "text/html"),
        ("/style.css", "text/css"),
        ("/app.js", "text/javascript"),
        ("/logic.js", "text/javascript"),
        ("/favicon.svg", "image/svg+xml"),
    ] {
        let r = get(port, path, "");
        assert_eq!(r.status, 200, "{path}");
        assert!(r.header("Content-Type").unwrap().starts_with(kind), "{path}");
        assert!(!r.body.is_empty(), "{path}");
    }
    f.running.stop();
}

#[test]
fn every_answer_carries_the_security_headers_and_none_allows_another_site() {
    let f = fixture();
    let port = f.running.port();
    for path in ["/", "/app.js", "/logic.js", "/api/library", "/nope"] {
        let r = get(port, path, "");
        assert!(r.header("Content-Security-Policy").unwrap().contains("default-src 'none'"), "{path}");
        assert_eq!(r.header("Cache-Control").as_deref(), Some("no-store"), "{path}");
        assert_eq!(r.header("X-Content-Type-Options").as_deref(), Some("nosniff"), "{path}");
        assert_eq!(r.header("X-Frame-Options").as_deref(), Some("DENY"), "{path}");
        assert!(!r.head.to_lowercase().contains("access-control-"), "{path}: {}", r.head);
    }
    f.running.stop();
}

#[test]
fn a_host_that_is_not_this_address_is_refused() {
    let f = fixture();
    let port = f.running.port();
    for host in ["evil.example", &format!("evil.example:{port}"), "127.0.0.1", &format!("127.0.0.1:{}", port + 1), ""] {
        let r = raw(port, &format!("GET /api/library HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"));
        assert_eq!(r.status, 421, "host {host:?}");
    }
    let r = raw(port, &format!("GET /api/library HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n"));
    assert_eq!(r.status, 200, "localhost is this machine too");
    assert!(f.asked.lock().unwrap().len() == 1, "a refused request never reaches the provider");
    f.running.stop();
}

#[test]
fn another_origin_or_site_is_refused_on_the_api_and_this_one_is_not() {
    let f = fixture();
    let port = f.running.port();
    assert_eq!(get(port, "/api/library", "Origin: https://evil.example\r\n").status, 403);
    assert_eq!(get(port, "/api/library", "Sec-Fetch-Site: cross-site\r\n").status, 403);
    assert_eq!(get(port, "/api/library", "Sec-Fetch-Site: same-site\r\n").status, 403);
    assert_eq!(get(port, "/api/library", &format!("Origin: http://127.0.0.1:{port}\r\n")).status, 200);
    assert_eq!(get(port, "/api/library", "Sec-Fetch-Site: same-origin\r\n").status, 200);
    assert_eq!(get(port, "/api/library", "Sec-Fetch-Site: none\r\n").status, 200);
    f.running.stop();
}

#[test]
fn only_get_and_head_exist_and_head_has_no_body() {
    let f = fixture();
    let port = f.running.port();
    for method in ["POST", "PUT", "DELETE", "PATCH", "OPTIONS"] {
        let r = raw(port, &format!("{method} /api/library HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"));
        assert_eq!(r.status, 405, "{method}");
        assert_eq!(r.header("Allow").as_deref(), Some("GET, HEAD"));
    }
    let r = raw(port, &format!("HEAD / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
    assert_eq!((r.status, r.body.as_str()), (200, ""));
    assert!(f.asked.lock().unwrap().is_empty());
    f.running.stop();
}

#[test]
fn only_the_exact_routes_exist() {
    let f = fixture();
    let port = f.running.port();
    for path in ["/api", "/api/", "/api/library/x", "/api/status", "/index.htm", "/../etc", "/app.js/", "//"] {
        assert_eq!(get(port, path, "").status, 404, "{path}");
    }
    f.running.stop();
}

#[test]
fn the_search_text_reaches_the_provider_decoded_and_a_long_one_is_refused() {
    let f = fixture();
    let port = f.running.port();
    let r = get(port, "/api/library?q=wiki+pedia%20%26%20more", "");
    assert_eq!(r.status, 200);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&r.body).unwrap()["q"], "wiki pedia & more");
    assert_eq!(f.asked.lock().unwrap().last().unwrap().q, "wiki pedia & more");
    get(port, "/api/library", "");
    assert_eq!(f.asked.lock().unwrap().last().unwrap(), &Query::default());
    let long = "x".repeat(MAX_QUERY + 1);
    assert_eq!(get(port, &format!("/api/library?q={long}"), "").status, 400);
    assert_eq!(get(port, &format!("/api/library?q={}", "x".repeat(MAX_QUERY)), "").status, 200);
    f.running.stop();
}

#[test]
fn the_filters_and_the_fresh_flag_reach_the_provider_and_each_is_length_limited() {
    let f = fixture();
    let port = f.running.port();
    assert_eq!(get(port, "/api/library?shelf=core&state=missing&basis=cc-by-sa&q=x&fresh=1", "").status, 200);
    assert_eq!(
        f.asked.lock().unwrap().last().unwrap(),
        &Query { q: "x".into(), shelf: "core".into(), state: "missing".into(), basis: "cc-by-sa".into(), fresh: true }
    );
    get(port, "/api/library?fresh=yes", "");
    assert!(!f.asked.lock().unwrap().last().unwrap().fresh, "only fresh=1 asks for a new read");
    let long = "x".repeat(MAX_QUERY + 1);
    for name in ["shelf", "state", "basis"] {
        assert_eq!(get(port, &format!("/api/library?{name}={long}"), "").status, 400, "{name}");
    }
    f.running.stop();
}

#[test]
fn a_failed_read_is_an_explicit_error_and_a_panicking_one_does_not_stop_the_server() {
    let f = fixture();
    let port = f.running.port();
    let r = get(port, "/api/library?q=boom", "");
    assert_eq!(r.status, 502);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&r.body).unwrap()["error"], "the drive could not be read");
    let r = get(port, "/api/library?q=panic", "");
    assert_eq!(r.status, 502);
    assert!(r.body.contains("internal error"));
    assert_eq!(get(port, "/api/library?q=fine", "").status, 200, "the next request still works");
    f.running.stop();
}

#[test]
fn the_server_listens_on_this_machine_only() {
    let f = fixture();
    assert!(f.running.url().starts_with("http://127.0.0.1:"));
    f.running.stop();
}

#[test]
fn the_page_loads_nothing_from_another_site_and_builds_no_markup_from_data() {
    for (name, text) in assets() {
        let lower = text.to_lowercase().replace("http://www.w3.org/2000/svg", "");
        assert!(!lower.contains("http://") && !lower.contains("https://"), "{name}: no external address");
        assert!(!lower.contains("@import"), "{name}");
        for banned in [
            "innerhtml",
            "outerhtml",
            "insertadjacenthtml",
            "document.write",
            "eval(",
            "new function",
            "settimeout(\"",
            "localstorage",
            "sessionstorage",
            "indexeddb",
            "domparser",
            "createcontextualfragment",
            "srcdoc",
            "sethtml",
            "importscripts",
            "websocket",
            "xmlhttprequest",
            "sendbeacon",
        ] {
            assert!(!lower.contains(banned), "{name}: {banned}");
        }
        // no inline event handler of any kind (`onclick=`, `onerror=`, ...)
        let bytes = lower.as_bytes();
        for (at, _) in lower.match_indices('=') {
            let before = &lower[..at];
            let word: String = before.chars().rev().take_while(|c| c.is_ascii_alphabetic()).collect::<Vec<_>>().into_iter().rev().collect();
            let preceded_by_space = before.len() > word.len() && bytes[before.len() - word.len() - 1].is_ascii_whitespace();
            assert!(!(name == "index.html" && preceded_by_space && word.starts_with("on") && word.len() > 3), "{name}: inline handler {word}=");
        }
    }
    let html = assets().iter().find(|(n, _)| *n == "index.html").unwrap().1.to_lowercase();
    assert!(!html.contains("<script>") && !html.contains(" onclick=") && !html.contains("style="), "scripts and styles stay in their own files");
}

#[test]
fn the_page_loads_the_rules_before_the_script_that_uses_them() {
    let html = assets().iter().find(|(n, _)| *n == "index.html").unwrap().1;
    let (logic, app) = (html.find("src=\"/logic.js\""), html.find("src=\"/app.js\""));
    assert!(logic.is_some() && app.is_some(), "both scripts are on the page");
    assert!(logic < app, "logic.js must load before app.js, which reads window.Logic at start");
    let app_js = assets().iter().find(|(n, _)| *n == "app.js").unwrap().1;
    assert!(app_js.contains("window.Logic"), "app.js takes its rules from logic.js");
}

#[test]
fn the_pages_scripts_are_valid_javascript() {
    // The scripts are embedded in the program, so a syntax error would ship without anyone seeing it until the page stays blank. Node checks them when this PC has Node.
    let Ok(version) = std::process::Command::new("node").arg("--version").output() else {
        eprintln!("node is not installed here; the scripts' syntax was not checked");
        return;
    };
    assert!(version.status.success());
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in assets().iter().filter(|(n, _)| n.ends_with(".js")) {
        let script = dir.path().join(name);
        std::fs::write(&script, text).unwrap();
        let out = std::process::Command::new("node").arg("--check").arg(&script).output().unwrap();
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
    }
}

#[test]
fn the_pages_rules_pass_their_node_tests() {
    // The wording, flags, tiles, sorting, search marks and filter repair live in logic.js without the DOM so they can be tested; `tests/page_logic.js` does that under Node.
    if std::process::Command::new("node").arg("--version").output().is_err() {
        eprintln!("node is not installed here; the page logic tests did not run");
        return;
    }
    let out = std::process::Command::new("node").arg("tests/page_logic.js").current_dir(env!("CARGO_MANIFEST_DIR")).output().unwrap();
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}
