//! The window: a small read-only web page on 127.0.0.1 listing the tested drives and their certificates. It never runs a command, never touches a drive and never
//! writes a file; it reads the records folder on each request.
//!
//! Safety rules (each has a test): the Host header must name this address and port exactly (a page on another site cannot reach it through DNS rebinding); an
//! Origin or Sec-Fetch-Site that says another site is refused; only GET and HEAD; only the exact routes below, and a certificate file is served only for a folder
//! the records listing names, never from a path the request builds; every response has a strict Content-Security-Policy with no scripts at all, `nosniff`,
//! `no-store` and no CORS headers.
use std::path::{Path, PathBuf};

use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use crate::cert::esc;
use crate::clock::date_of;
use crate::store::{Listed, Store};

pub const DEFAULT_PORT: u16 = 8778;

#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    Index,
    Api,
    /// A certificate file: folder name and which file.
    Cert(String, CertFile),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertFile {
    Html,
    Json,
    Sha,
}

impl CertFile {
    pub fn name(self) -> &'static str {
        match self {
            CertFile::Html => "certificate.html",
            CertFile::Json => "certificate.json",
            CertFile::Sha => "certificate.sha256",
        }
    }
    fn content_type(self) -> &'static str {
        match self {
            CertFile::Html => "text/html; charset=utf-8",
            CertFile::Json => "application/json; charset=utf-8",
            CertFile::Sha => "text/plain; charset=utf-8",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Reject(pub u16, pub &'static str);

pub struct Req<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub host: Option<&'a str>,
    pub origin: Option<&'a str>,
    pub sec_fetch_site: Option<&'a str>,
}

/// Decide what a request may have. Pure.
pub fn decide(r: &Req, port: u16) -> Result<Route, Reject> {
    let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    match r.host {
        Some(h) if hosts.iter().any(|ok| ok.eq_ignore_ascii_case(h.trim())) => {}
        _ => return Err(Reject(421, "wrong Host: open this window at its 127.0.0.1 address")),
    }
    if let Some(o) = r.origin {
        let o = o.trim();
        if !hosts.iter().any(|h| o.eq_ignore_ascii_case(&format!("http://{h}"))) {
            return Err(Reject(403, "requests from other sites are refused"));
        }
    }
    if let Some(s) = r.sec_fetch_site
        && !matches!(s.trim().to_ascii_lowercase().as_str(), "same-origin" | "none")
    {
        return Err(Reject(403, "requests from other sites are refused"));
    }
    if r.method != "GET" && r.method != "HEAD" {
        return Err(Reject(405, "this window only reads"));
    }
    let path = r.url.split(['?', '#']).next().unwrap_or("");
    match path {
        "/" | "/index.html" => return Ok(Route::Index),
        "/api/drives" => return Ok(Route::Api),
        _ => {}
    }
    let rest = path.strip_prefix("/cert/").ok_or(Reject(404, "not found"))?;
    let (folder, file) = rest.split_once('/').ok_or(Reject(404, "not found"))?;
    let file = match file {
        "certificate.html" => CertFile::Html,
        "certificate.json" => CertFile::Json,
        "certificate.sha256" => CertFile::Sha,
        _ => return Err(Reject(404, "not found")),
    };
    if folder.is_empty() || !folder.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(Reject(404, "not found"));
    }
    Ok(Route::Cert(folder.to_string(), file))
}

/// Headers on every answer. The page and the cards have no script; the CSP forbids one anyway.
pub fn security_headers(content_type: &str) -> Vec<(&'static str, String)> {
    vec![
        ("Content-Type", content_type.to_string()),
        (
            "Content-Security-Policy",
            "default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'".into(),
        ),
        ("X-Content-Type-Options", "nosniff".into()),
        ("X-Frame-Options", "DENY".into()),
        ("Referrer-Policy", "no-referrer".into()),
        ("Cross-Origin-Resource-Policy", "same-origin".into()),
        ("Cache-Control", "no-store".into()),
    ]
}

const PAGE_CSS: &str = r#"
:root{--bg:#e8effa;--panel:#fbfcfe;--ink:#101c34;--mute:#3e4d69;--line:#cdd6e8;--a:#1f7a4d;--b:#2b5fab;--c:#a06400;--fail:#b3261e;--none:#7a808c;--link:#1251cc}
@media (prefers-color-scheme:dark){:root{--bg:#040915;--panel:#10192a;--ink:#eff2f7;--mute:#bcc5d3;--line:#2a374e;--a:#4cc38a;--b:#7aa7ef;--c:#e0a64a;--fail:#f07167;--none:#8a909b;--link:#7caafe}}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--ink);font:14px/1.45 "Segoe UI",system-ui,-apple-system,Roboto,Helvetica,Arial,sans-serif;-webkit-font-smoothing:antialiased}
main{max-width:980px;margin:0 auto;padding:28px 16px 40px}
header{display:flex;justify-content:space-between;align-items:baseline;gap:12px;flex-wrap:wrap;margin-bottom:16px}
h1{font-size:20px;margin:0}
.sub{color:var(--mute);font-size:13px}
.list{display:grid;gap:10px}
.row{display:grid;grid-template-columns:56px 1fr auto;gap:14px;align-items:center;background:var(--panel);border:1px solid var(--line);border-radius:6px;padding:12px 14px}
.g{width:56px;height:56px;border:2px solid currentColor;border-radius:6px;display:flex;align-items:center;justify-content:center;font-weight:700;font-size:24px}
.g.small{font-size:15px}
.g-A{color:var(--a)}.g-B{color:var(--b)}.g-C{color:var(--c)}.g-Fail{color:var(--fail)}.g-none{color:var(--none);font-size:13px;font-weight:600}
.model{font-weight:650}
.mono{font-family:Consolas,"Cascadia Mono","SF Mono",Menlo,monospace;font-size:12.5px}
.facts{color:var(--mute);font-size:12.5px;margin-top:2px}
.links{display:flex;gap:12px;white-space:nowrap}
a{color:var(--link);text-decoration:none;font-weight:600}
a:hover{text-decoration:underline}
a:focus-visible{outline:2px solid var(--link);outline-offset:2px;border-radius:2px}
.empty{background:var(--panel);border:1px dashed var(--line);border-radius:6px;padding:24px;color:var(--mute)}
.empty code{color:var(--ink)}
footer{margin-top:20px;color:var(--mute);font-size:12px}
@media (max-width:600px){.row{grid-template-columns:48px 1fr}.g{width:48px;height:48px;font-size:20px}.links{grid-column:1/-1}}
"#;

/// The list page. Pure.
pub fn render_index(list: &[Listed], version: &str, error: Option<&str>) -> String {
    let certified = list.iter().filter(|l| l.grade.is_some()).count();
    let mut rows = String::new();
    for l in list {
        let (badge, cls) = match &l.grade {
            Some(g) => (esc(g), format!("g g-{}{}", esc(g), if g.len() > 1 { " small" } else { "" })),
            None => ("SMART".to_string(), "g g-none".to_string()),
        };
        let facts = match (&l.issued_utc, &l.read_pass, &l.wipe) {
            (Some(issued), Some(read), Some(wipe)) => format!("Surface read: {} · Wipe: {} · Certified {}", esc(read), esc(wipe), esc(date_of(issued))),
            _ => "SMART read, no certificate yet".to_string(),
        };
        let links = if l.grade.is_some() {
            let f = esc(&l.folder);
            format!(
                "<a href=\"/cert/{f}/certificate.html\">Card</a><a href=\"/cert/{f}/certificate.json\">JSON</a><a href=\"/cert/{f}/certificate.sha256\">SHA-256</a>"
            )
        } else {
            String::new()
        };
        rows.push_str(&format!(
            "<div class=\"row\"><div class=\"{cls}\" aria-label=\"Grade {badge}\">{badge}</div><div><div class=\"model\">{model} <span class=\"facts\">{cap}</span></div><div class=\"mono\">{serial}</div><div class=\"facts\">{facts}</div></div><div class=\"links\">{links}</div></div>\n",
            model = esc(&l.model),
            cap = esc(&l.capacity),
            serial = esc(&l.serial),
        ));
    }
    let body = if let Some(e) = error {
        format!("<div class=\"empty\">The records could not be read: {}</div>", esc(e))
    } else if list.is_empty() {
        "<div class=\"empty\">No drives tested yet. Start with <code>drive-flipper scan</code> in an admin terminal, then <code>drive-flipper smart --disk N</code>.</div>".to_string()
    } else {
        format!("<div class=\"list\">{rows}</div>")
    };
    format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>Drive Flipper</title><style>{PAGE_CSS}</style></head>\n<body><main><header><h1>Drive Flipper</h1><div class=\"sub\">{n} drive(s) · {certified} certified · read-only · reload to refresh</div></header>\n{body}\n<footer>Drive Flipper {v} · nothing on this page can change a drive</footer></main></body></html>\n",
        n = list.len(),
        v = esc(version),
    )
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("ASCII header")
}

fn send(req: Request, status: u16, content_type: &str, body: Vec<u8>) {
    let head = req.method() == &Method::Head;
    let mut resp = Response::from_data(if head { Vec::new() } else { body }).with_status_code(StatusCode(status));
    for (k, v) in security_headers(content_type) {
        resp.add_header(header(k, &v));
    }
    if status == 405 {
        resp.add_header(header("Allow", "GET, HEAD"));
    }
    let _ = req.respond(resp);
}

fn req_header(req: &Request, name: &str) -> Option<String> {
    req.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str().to_string())
}

/// Answer one request from the records under `root`.
pub fn handle(req: Request, root: &Path, port: u16) {
    let method = req.method().as_str().to_string();
    let url = req.url().to_string();
    let (host, origin, site) = (req_header(&req, "Host"), req_header(&req, "Origin"), req_header(&req, "Sec-Fetch-Site"));
    let route = decide(&Req { method: &method, url: &url, host: host.as_deref(), origin: origin.as_deref(), sec_fetch_site: site.as_deref() }, port);
    let store = Store { root: root.to_path_buf() };
    match route {
        Err(Reject(code, why)) => send(req, code, "text/plain; charset=utf-8", why.as_bytes().to_vec()),
        Ok(Route::Index) => {
            let page = match store.list() {
                Ok(l) => render_index(&l, crate::VERSION, None),
                Err(e) => render_index(&[], crate::VERSION, Some(&e.to_string())),
            };
            send(req, 200, "text/html; charset=utf-8", page.into_bytes());
        }
        Ok(Route::Api) => match store.list() {
            Ok(l) => send(req, 200, "application/json; charset=utf-8", serde_json::to_vec(&l).unwrap_or_default()),
            Err(e) => send(req, 500, "application/json; charset=utf-8", serde_json::json!({ "error": e.to_string() }).to_string().into_bytes()),
        },
        Ok(Route::Cert(folder, file)) => {
            // only a folder the listing itself names, and only if it has a certificate
            let known = store.list().map(|l| l.iter().any(|x| x.folder == folder && x.grade.is_some())).unwrap_or(false);
            if !known {
                return send(req, 404, "text/plain; charset=utf-8", b"not found".to_vec());
            }
            match std::fs::read(store.drives().join(&folder).join(file.name())) {
                Ok(b) => send(req, 200, file.content_type(), b),
                Err(_) => send(req, 404, "text/plain; charset=utf-8", b"not found".to_vec()),
            }
        }
    }
}

/// Bind 127.0.0.1:port (0 = any free port).
pub fn bind(port: u16) -> Result<(Server, u16), String> {
    let server = Server::http(("127.0.0.1", port)).map_err(|e| format!("could not listen on 127.0.0.1:{port}: {e}"))?;
    let real = server.server_addr().to_ip().map(|a| a.port()).ok_or("the server has no IP address")?;
    Ok((server, real))
}

/// Serve until the process ends, one request at a time (it is a one-person window).
pub fn serve(server: Server, port: u16, root: PathBuf) {
    for req in server.incoming_requests() {
        let root = root.clone();
        // a panic in one request must not take the window down
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(req, &root, port)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r<'a>(method: &'a str, url: &'a str, host: Option<&'a str>) -> Req<'a> {
        Req { method, url, host, origin: None, sec_fetch_site: None }
    }

    #[test]
    fn the_host_must_be_this_address_and_port() {
        assert_eq!(decide(&r("GET", "/", Some("127.0.0.1:8778")), 8778), Ok(Route::Index));
        assert_eq!(decide(&r("GET", "/", Some("localhost:8778")), 8778), Ok(Route::Index));
        for bad in [None, Some("evil.example:8778"), Some("127.0.0.1:9999"), Some("127.0.0.1"), Some("127.0.0.1:8778.evil.example")] {
            assert_eq!(decide(&r("GET", "/", bad), 8778).unwrap_err().0, 421, "{bad:?}");
        }
    }

    #[test]
    fn other_sites_are_refused_by_origin_or_fetch_metadata() {
        let mut q = r("GET", "/api/drives", Some("127.0.0.1:8778"));
        q.origin = Some("https://evil.example");
        assert_eq!(decide(&q, 8778).unwrap_err().0, 403);
        q.origin = Some("http://127.0.0.1:8778");
        assert_eq!(decide(&q, 8778), Ok(Route::Api));
        q.sec_fetch_site = Some("cross-site");
        assert_eq!(decide(&q, 8778).unwrap_err().0, 403);
        q.sec_fetch_site = Some("same-origin");
        assert_eq!(decide(&q, 8778), Ok(Route::Api));
    }

    #[test]
    fn only_reads_and_only_known_routes() {
        let h = Some("127.0.0.1:8778");
        assert_eq!(decide(&r("POST", "/", h), 8778).unwrap_err().0, 405);
        assert_eq!(decide(&r("DELETE", "/api/drives", h), 8778).unwrap_err().0, 405);
        assert_eq!(decide(&r("HEAD", "/?x=1", h), 8778), Ok(Route::Index));
        assert_eq!(decide(&r("GET", "/cert/ABC123/certificate.html", h), 8778), Ok(Route::Cert("ABC123".into(), CertFile::Html)));
        for bad in [
            "/cert/../protect.txt",
            "/cert/..%2F..%2Fx/certificate.json",
            "/cert/A/../../x",
            "/cert/A/smart-raw.json",
            "/cert//certificate.json",
            "/cert/A.B/certificate.json",
            "/favicon.ico",
            "/cert/A",
        ] {
            assert_eq!(decide(&r("GET", bad, h), 8778).unwrap_err().0, 404, "{bad}");
        }
    }

    #[test]
    fn the_page_escapes_drive_text_and_has_no_script() {
        let l = vec![Listed {
            folder: "X1".into(),
            model: "<img src=x onerror=alert(1)>".into(),
            serial: "X1".into(),
            capacity: "1.00 TB".into(),
            grade: Some("Fail".into()),
            issued_utc: Some("2026-11-06T00:00:00Z".into()),
            read_pass: Some("clean".into()),
            wipe: Some("not wiped".into()),
            hash: Some("ab".into()),
        }];
        let p = render_index(&l, "0.1.0", None);
        assert!(!p.contains("<img") && p.contains("&lt;img"));
        assert!(!p.contains("<script"));
        assert!(p.contains("/cert/X1/certificate.html"));
        assert!(p.contains("g g-Fail small"));
        assert!(render_index(&[], "0.1.0", None).contains("No drives tested yet"));
        assert!(render_index(&[], "0.1.0", Some("<denied>")).contains("&lt;denied&gt;"));
    }

    #[test]
    fn every_answer_forbids_scripts_framing_and_caching() {
        let h = security_headers("text/html");
        let get = |k: &str| h.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone()).unwrap();
        assert!(get("Content-Security-Policy").contains("default-src 'none'"));
        assert!(!get("Content-Security-Policy").contains("script-src"));
        assert_eq!(get("Cache-Control"), "no-store");
        assert_eq!(get("X-Frame-Options"), "DENY");
        assert!(h.iter().all(|(n, _)| !n.starts_with("Access-Control")));
    }
}
