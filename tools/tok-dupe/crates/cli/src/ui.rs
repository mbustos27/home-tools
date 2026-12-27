//! The window: a small web server on 127.0.0.1 that only this computer can reach, with the
//! same rules as shop-hub's window:
//! - it binds to 127.0.0.1 only and refuses any request whose Host is not this server;
//! - API requests need this window's own Origin (when the browser sends one) and the
//!   `X-Tok-Dupe` header, which another site's page cannot add without a preflight this server
//!   never answers;
//! - every page text is placed with textContent, so captions are never run as markup.

use crate::gather::{data_dir, gather};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Read;
use tok_core::offers::{Pending, ProductSearch};

pub const PORT: u16 = 8792;
const MARKER: &str = "X-Tok-Dupe";
const MAX_TEXT: usize = 64 * 1024;
pub const MAX_IMAGE: usize = 15 * 1024 * 1024;

const INDEX: &str = include_str!("../assets/index.html");
const CSS: &str = include_str!("../assets/app.css");
const JS: &str = include_str!("../assets/app.js");

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

#[derive(Debug, Clone, Copy, Default)]
pub struct Req<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub host: Option<&'a str>,
    pub origin: Option<&'a str>,
    pub marker: Option<&'a str>,
    pub content_type: Option<&'a str>,
    pub body: &'a [u8],
}

#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
    /// Stop the server after this reply.
    pub close: bool,
}

fn reply(status: u16, content_type: &'static str, body: impl Into<String>) -> Reply {
    Reply { status, content_type, body: body.into(), close: false }
}

fn ok(v: Value) -> Reply {
    reply(200, "application/json; charset=utf-8", v.to_string())
}

fn err(status: u16, msg: &str) -> Reply {
    reply(status, "application/json; charset=utf-8", json!({ "error": msg }).to_string())
}

#[derive(Deserialize)]
struct CraftReq {
    #[serde(default)]
    text: String,
    #[serde(default)]
    screen: Vec<String>,
}

pub fn ali_status() -> String {
    Pending.search("").err().map(|e| e.to_string()).unwrap_or_default()
}

pub struct App {
    pub port: u16,
    /// Does the work for /api/craft and /api/image; replaced in tests.
    pub craft: Box<dyn Fn(&str, Vec<String>) -> Value + Send + Sync>,
    pub ocr: Box<dyn Fn(&[u8], &str) -> Value + Send + Sync>,
}

impl App {
    pub fn live(port: u16) -> App {
        App {
            port,
            craft: Box::new(|text, screen| {
                let g = gather(text, &[], screen, &data_dir());
                json!({ "craft": g.craft, "notes": g.notes, "aliStatus": ali_status() })
            }),
            ocr: Box::new(ocr_bytes),
        }
    }

    fn own_host(&self, host: Option<&str>) -> bool {
        let p = self.port;
        host.is_some_and(|h| h.eq_ignore_ascii_case(&format!("127.0.0.1:{p}")) || h.eq_ignore_ascii_case(&format!("localhost:{p}")))
    }

    fn own_origin(&self, o: &str) -> bool {
        let p = self.port;
        o.eq_ignore_ascii_case(&format!("http://127.0.0.1:{p}")) || o.eq_ignore_ascii_case(&format!("http://localhost:{p}"))
    }

    pub fn route(&self, r: &Req) -> Reply {
        if !self.own_host(r.host) {
            return reply(421, "text/plain; charset=utf-8", "This server answers only http://127.0.0.1 on its own port.");
        }
        let path = r.url.split('?').next().unwrap_or("/");
        match (r.method, path) {
            ("GET", "/") => return reply(200, "text/html; charset=utf-8", INDEX),
            ("GET", "/app.css") => return reply(200, "text/css; charset=utf-8", CSS),
            ("GET", "/app.js") => return reply(200, "text/javascript; charset=utf-8", JS),
            ("GET", "/api/info") => return ok(json!({ "version": env!("CARGO_PKG_VERSION"), "aliStatus": ali_status() })),
            ("POST", _) => {}
            ("GET", _) => return reply(404, "text/plain; charset=utf-8", "Not found."),
            _ => return reply(405, "text/plain; charset=utf-8", "Method not allowed."),
        }
        if r.origin.is_some_and(|o| !self.own_origin(o)) || r.marker != Some("1") {
            return err(403, "Refused: API requests are answered only for this window's own page.");
        }
        match path {
            "/api/craft" => {
                if r.body.len() > MAX_TEXT {
                    return err(413, "The pasted text is longer than 64 KB.");
                }
                let Ok(q) = serde_json::from_slice::<CraftReq>(r.body) else {
                    return err(400, "The request was not readable.");
                };
                if q.text.trim().is_empty() && q.screen.iter().all(|s| s.trim().is_empty()) {
                    return err(400, "Paste a link, share text or caption, or add a screenshot.");
                }
                ok((self.craft)(&q.text, q.screen))
            }
            "/api/image" => {
                let Some(ext) = image_ext(r.content_type.unwrap_or("")) else {
                    return err(415, "That file is not a PNG, JPEG, WebP, BMP or GIF image.");
                };
                if r.body.len() > MAX_IMAGE {
                    return err(413, "The image is larger than 15 MB.");
                }
                ok((self.ocr)(r.body, ext))
            }
            "/api/close" => Reply { close: true, ..ok(json!({ "closed": true })) },
            _ => reply(404, "text/plain; charset=utf-8", "Not found."),
        }
    }
}

/// The file ending for an image's content type; None for anything that is not one of these images.
pub fn image_ext(content_type: &str) -> Option<&'static str> {
    Some(match content_type.split(';').next().unwrap_or("").trim() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        "image/gif" => "gif",
        _ => return None,
    })
}

/// Saves the dropped image to a temporary file, reads its text, and removes the file.
pub fn ocr_bytes(bytes: &[u8], ext: &str) -> Value {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let path = std::env::temp_dir().join(format!("tok-dupe-drop-{}-{stamp}.{ext}", std::process::id()));
    if let Err(e) = std::fs::write(&path, bytes) {
        return json!({ "error": format!("The image could not be saved for reading: {e}") });
    }
    let r = tok_ocr::read_text(&path);
    let _ = std::fs::remove_file(&path);
    match r {
        Ok(t) => json!({ "text": t }),
        Err(tok_ocr::OcrError::Unreadable(_)) => json!({ "error": "That file could not be opened as an image." }),
        Err(e) => json!({ "error": e.to_string() }),
    }
}

fn headers() -> Vec<tiny_http::Header> {
    [
        ("Content-Security-Policy", CSP),
        ("X-Content-Type-Options", "nosniff"),
        ("Cache-Control", "no-store"),
        ("Referrer-Policy", "no-referrer"),
        ("X-Frame-Options", "DENY"),
        ("Cross-Origin-Opener-Policy", "same-origin"),
        ("Cross-Origin-Resource-Policy", "same-origin"),
    ]
    .iter()
    .filter_map(|(k, v)| tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()).ok())
    .collect()
}

/// Serves the window until Ctrl+C or the window's Close button.
pub fn serve(port: u16, open: bool) -> Result<(), String> {
    let url = format!("http://127.0.0.1:{port}/");
    let server = tiny_http::Server::http(("127.0.0.1", port))
        .map_err(|e| format!("Port {port} on 127.0.0.1 is not available ({e}). If the window is already running, it is at {url}"))?;
    println!("tok-dupe window: {url}  (Ctrl+C or the Close button stops it)");
    if open {
        crate::open_url(&url);
    }
    let app = App::live(port);
    for mut req in server.incoming_requests() {
        let header = |name: &str| req.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str().to_string());
        let (host, origin, marker, ctype) = (header("Host"), header("Origin"), header(MARKER), header("Content-Type"));
        let method = req.method().as_str().to_string();
        let url = req.url().to_string();
        let mut body = Vec::new();
        let too_big = if method == "POST" {
            let _ = req.as_reader().take(MAX_IMAGE as u64 + 1).read_to_end(&mut body);
            body.len() > MAX_IMAGE
        } else {
            false
        };
        let out = if too_big {
            err(413, "The request is larger than 15 MB.")
        } else {
            app.route(&Req { method: &method, url: &url, host: host.as_deref(), origin: origin.as_deref(), marker: marker.as_deref(), content_type: ctype.as_deref(), body: &body })
        };
        let mut resp = tiny_http::Response::from_string(out.body).with_status_code(out.status);
        for h in headers() {
            resp.add_header(h);
        }
        if let Ok(h) = tiny_http::Header::from_bytes(&b"Content-Type"[..], out.content_type.as_bytes()) {
            resp.add_header(h);
        }
        let _ = req.respond(resp);
        if out.close {
            println!("Window closed.");
            return Ok(());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        App {
            port: PORT,
            craft: Box::new(|text, screen| json!({ "text": text, "screen": screen })),
            ocr: Box::new(|bytes, ext| json!({ "len": bytes.len(), "ext": ext })),
        }
    }

    fn post<'a>(url: &'a str, body: &'a [u8], ctype: Option<&'a str>) -> Req<'a> {
        Req { method: "POST", url, host: Some("127.0.0.1:8792"), origin: Some("http://127.0.0.1:8792"), marker: Some("1"), content_type: ctype, body }
    }

    #[test]
    fn page_has_the_paste_box_searches_and_close() {
        let r = app().route(&Req { method: "GET", url: "/", host: Some("127.0.0.1:8792"), ..Default::default() });
        assert_eq!(r.status, 200);
        for id in ["id=\"paste\"", "id=\"shots\"", "id=\"find\"", "id=\"ladder\"", "id=\"close\"", "id=\"pref-theme\""] {
            assert!(r.body.contains(id), "missing {id}");
        }
    }

    #[test]
    fn other_hosts_and_other_sites_are_refused() {
        let a = app();
        assert_eq!(a.route(&Req { method: "GET", url: "/", host: Some("evil.example:8792"), ..Default::default() }).status, 421);
        let mut r = post("/api/craft", br#"{"text":"lamp"}"#, None);
        r.origin = Some("https://evil.example");
        assert_eq!(a.route(&r).status, 403);
        r.origin = None;
        r.marker = None;
        assert_eq!(a.route(&r).status, 403, "no marker header");
    }

    #[test]
    fn craft_passes_text_and_screen() {
        let r = app().route(&post("/api/craft", br#"{"text":"lamp","screen":["LED"]}"#, None));
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v, json!({ "text": "lamp", "screen": ["LED"] }));
    }

    #[test]
    fn empty_paste_gets_a_plain_answer() {
        let r = app().route(&post("/api/craft", br#"{"text":"  "}"#, None));
        assert_eq!(r.status, 400);
        assert!(r.body.contains("Paste a link, share text or caption, or add a screenshot."));
    }

    #[test]
    fn images_must_be_images() {
        let a = app();
        assert_eq!(a.route(&post("/api/image", b"x", Some("text/plain"))).status, 415);
        let ok = a.route(&post("/api/image", b"abc", Some("image/png")));
        assert_eq!(serde_json::from_str::<Value>(&ok.body).unwrap(), json!({ "len": 3, "ext": "png" }));
    }

    #[test]
    fn close_stops_the_server() {
        assert!(app().route(&post("/api/close", b"", None)).close);
    }

    #[test]
    fn live_craft_answer_has_what_the_page_reads() {
        let d = std::env::temp_dir().join(format!("tok-dupe-ui-{}", std::process::id()));
        std::env::set_var("TOK_DUPE_HOME", &d);
        let v = (App::live(PORT).craft)("led sunset lamp #roomdecor", vec![]);
        assert_eq!(v["craft"]["ladder"][0]["query"], "led sunset lamp");
        assert_eq!(v["craft"]["hints"][0], "room decor");
        assert!(v["aliStatus"].as_str().unwrap().starts_with("AliExpress API: key pending."));
    }
}
