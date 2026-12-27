//! The window: a small web server on 127.0.0.1, with the same rules as the other tools' windows.
//! It answers only its own Host. Changes need its own Origin and the X-Resale-Search header.
//! Links are always built here; the page can never ask it to open an address of its own.

use crate::sites::Search;
use crate::{ebay_part, open_url, plan, sites, store};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Read;
use std::path::PathBuf;
use tok_dupe::gather::{data_dir, gather};
use tok_dupe::ui::{image_ext, ocr_bytes, MAX_IMAGE};

pub const PORT: u16 = 8796;
const MARKER: &str = "X-Resale-Search";
const JSON: &str = "application/json; charset=utf-8";
const MAX_BODY: usize = 64 * 1024;
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src https://i.ebayimg.com; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

#[derive(Default)]
pub struct Req<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub host: Option<&'a str>,
    pub origin: Option<&'a str>,
    pub marker: Option<&'a str>,
    pub content_type: Option<&'a str>,
    pub body: &'a [u8],
}

pub struct Reply {
    pub status: u16,
    pub kind: &'static str,
    pub body: String,
    pub close: bool,
}

#[derive(Deserialize)]
struct Named {
    name: String,
    search: Option<Search>,
}

#[derive(Deserialize)]
struct OpenReq {
    search: Search,
    #[serde(default)]
    pictures: bool,
    /// The saved search this came from, if any.
    name: Option<String>,
}

#[derive(Deserialize)]
struct KeepReq {
    url: String,
    #[serde(default)]
    price: f64,
    shipping: Option<f64>,
    #[serde(default)]
    note: String,
}

#[derive(Deserialize)]
struct DupeReq {
    #[serde(default)]
    text: String,
    /// Text already read from screenshots.
    #[serde(default)]
    screen: Vec<String>,
}

pub struct App {
    pub port: u16,
    pub dir: PathBuf,
    /// Opens a link; replaced in tests.
    pub open: Box<dyn Fn(&str)>,
}

fn text(status: u16, body: &str) -> Reply {
    Reply {
        status,
        kind: "text/plain; charset=utf-8",
        body: body.into(),
        close: false,
    }
}

fn read<T: DeserializeOwned>(b: &[u8]) -> Result<T, String> {
    serde_json::from_slice(b).map_err(|_| "The request was not readable.".into())
}

/// The text in a screenshot, read by the OCR built into Windows.
fn read_image(r: &Req) -> Result<Value, String> {
    let ext = image_ext(r.content_type.unwrap_or("")).ok_or("That file is not a PNG, JPEG, WebP, BMP or GIF image.")?;
    let v = ocr_bytes(r.body, ext);
    match v["error"].as_str() {
        Some(e) => Err(e.into()),
        None => Ok(v),
    }
}

impl App {
    fn own(&self, h: &str) -> bool {
        ["127.0.0.1", "localhost"]
            .iter()
            .any(|n| h.eq_ignore_ascii_case(&format!("{n}:{}", self.port)))
    }

    pub fn route(&self, r: &Req) -> Reply {
        if !r.host.is_some_and(|h| self.own(h)) {
            return text(421, "This server answers only http://127.0.0.1 on its own port.");
        }
        let page = |kind, body: &str| Reply {
            status: 200,
            kind,
            body: body.into(),
            close: false,
        };
        match (r.method, r.url.split('?').next().unwrap_or("/")) {
            ("GET", "/") => return page("text/html; charset=utf-8", include_str!("../assets/index.html")),
            ("GET", "/app.css") => return page("text/css; charset=utf-8", include_str!("../assets/app.css")),
            ("GET", "/app.js") => return page("text/javascript; charset=utf-8", include_str!("../assets/app.js")),
            ("POST", _) => {}
            ("GET", _) => return text(404, "Not found."),
            _ => return text(405, "Method not allowed."),
        }
        if r.origin.is_some_and(|o| !o.strip_prefix("http://").is_some_and(|h| self.own(h))) || r.marker != Some("1") {
            return text(403, "Refused: requests are answered only for this window's own page.");
        }
        let image = r.url == "/api/image";
        if r.body.len() > if image { MAX_IMAGE } else { MAX_BODY } {
            let e = if image {
                "The image is larger than 15 MB."
            } else {
                "The text is longer than 64 KB."
            };
            return Reply {
                status: 413,
                kind: JSON,
                body: json!({ "error": e }).to_string(),
                close: false,
            };
        }
        let answer = if image { read_image(r) } else { self.api(r.url, r.body) };
        let (status, v) = match answer {
            Ok(v) => (200, v),
            Err(e) => (400, json!({ "error": e })),
        };
        Reply {
            status,
            kind: JSON,
            body: v.to_string(),
            close: r.url == "/api/close",
        }
    }

    fn api(&self, path: &str, body: &[u8]) -> Result<Value, String> {
        let dir = &self.dir;
        match path {
            "/api/state" => {}
            "/api/find" => {
                let s: Search = read(body)?;
                let (links, pictures) = plan(dir, &s)?;
                return Ok(json!({ "links": links, "pictures": pictures }));
            }
            "/api/ebay" => {
                let s: Search = read(body)?;
                return Ok(ebay_part(dir, &s, &plan(dir, &s)?.0));
            }
            "/api/dupe" => {
                let q: DupeReq = read(body)?;
                if q.text.trim().is_empty() && q.screen.iter().all(|s| s.trim().is_empty()) {
                    return Err("Paste a link, share text or caption, or add a screenshot.".into());
                }
                let g = gather(&q.text, &[], q.screen, &data_dir());
                return Ok(json!({ "craft": g.craft, "notes": g.notes }));
            }
            // A page can open only one tab per click, so the program opens them.
            "/api/open" => {
                let q: OpenReq = read(body)?;
                let (links, pictures) = plan(dir, &q.search)?;
                if q.pictures {
                    (self.open)(&pictures);
                } else {
                    links.iter().for_each(|l| (self.open)(&l.url));
                }
                if let Some(n) = q.name {
                    store::change(dir, |d| {
                        d.mark_opened(&n);
                        Ok(())
                    })?;
                }
            }
            "/api/save" => {
                let q: Named = read(body)?;
                let s = q.search.ok_or("The request was not readable.")?;
                plan(dir, &s)?;
                store::change(dir, |d| d.save(&q.name, s))?;
            }
            "/api/forget" => {
                let q: Named = read(body)?;
                store::change(dir, |d| d.forget(&q.name))?;
            }
            "/api/keep" => {
                let q: KeepReq = read(body)?;
                let all = sites::all(&store::config(dir)?)?;
                store::change(dir, |d| d.keep(&all, &q.url, q.price, q.shipping, &q.note))?;
            }
            "/api/drop" => {
                let q: KeepReq = read(body)?;
                store::change(dir, |d| d.drop_kept(&q.url))?;
            }
            "/api/close" => return Ok(json!({ "closed": true })),
            _ => return Err("Not found.".into()),
        }
        let d = store::load(dir)?;
        let all: Vec<_> = sites::all(&store::config(dir)?)?
            .iter()
            .map(|s| json!({ "id": s.id, "name": s.name, "off": s.off }))
            .collect();
        Ok(json!({ "version": env!("CARGO_PKG_VERSION"), "sites": all, "saved": d.saved, "kept": d.kept }))
    }
}

pub fn serve(port: u16, open: bool, dir: PathBuf) -> Result<(), String> {
    let url = format!("http://127.0.0.1:{port}/");
    let server = tiny_http::Server::http(("127.0.0.1", port))
        .map_err(|e| format!("Port {port} on 127.0.0.1 is not available ({e}). If the window is already running, it is at {url}"))?;
    println!("resale-search window: {url}  (Ctrl+C or the Close button stops it)");
    if open {
        open_url(&url);
    }
    let app = App {
        port,
        dir,
        open: Box::new(open_url),
    };
    for mut req in server.incoming_requests() {
        let header = |n: &str| {
            req.headers()
                .iter()
                .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(n))
                .map(|h| h.value.as_str().to_string())
        };
        let (host, origin, marker, kind) = (header("Host"), header("Origin"), header(MARKER), header("Content-Type"));
        let (method, path) = (req.method().as_str().to_string(), req.url().to_string());
        let mut body = Vec::new();
        let _ = req.as_reader().take(MAX_IMAGE as u64 + 1).read_to_end(&mut body);
        let out = app.route(&Req {
            method: &method,
            url: &path,
            host: host.as_deref(),
            origin: origin.as_deref(),
            marker: marker.as_deref(),
            content_type: kind.as_deref(),
            body: &body,
        });
        let mut resp = tiny_http::Response::from_string(out.body).with_status_code(out.status);
        for (k, v) in [
            ("Content-Type", out.kind),
            ("Content-Security-Policy", CSP),
            ("X-Content-Type-Options", "nosniff"),
            ("Cache-Control", "no-store"),
            ("Referrer-Policy", "no-referrer"),
            ("Cross-Origin-Opener-Policy", "same-origin"),
            ("Cross-Origin-Resource-Policy", "same-origin"),
        ] {
            if let Ok(h) = tiny_http::Header::from_bytes(k, v) {
                resp.add_header(h);
            }
        }
        let _ = req.respond(resp);
        if out.close && out.status == 200 {
            println!("Window closed.");
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    fn app(tag: &str) -> (App, Rc<RefCell<Vec<String>>>) {
        let dir = std::env::temp_dir().join(format!("resale-ui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();
        let s = seen.clone();
        (
            App {
                port: PORT,
                dir,
                open: Box::new(move |u| s.borrow_mut().push(u.into())),
            },
            seen,
        )
    }

    fn post(a: &App, url: &str, body: Value) -> (u16, Value) {
        let b = body.to_string();
        let r = a.route(&Req {
            method: "POST",
            url,
            host: Some("127.0.0.1:8796"),
            origin: Some("http://127.0.0.1:8796"),
            marker: Some("1"),
            body: b.as_bytes(),
            ..Default::default()
        });
        (r.status, serde_json::from_str(&r.body).unwrap_or_default())
    }

    #[test]
    fn other_hosts_other_sites_and_unmarked_requests_are_refused() {
        let (a, _) = app("guard");
        let ok = Req {
            method: "POST",
            url: "/api/state",
            host: Some("127.0.0.1:8796"),
            marker: Some("1"),
            ..Default::default()
        };
        assert_eq!(
            a.route(&Req {
                host: Some("evil.example:8796"),
                ..ok
            })
            .status,
            421
        );
        let base = || Req {
            method: "POST",
            url: "/api/state",
            host: Some("127.0.0.1:8796"),
            marker: Some("1"),
            ..Default::default()
        };
        assert_eq!(
            a.route(&Req {
                origin: Some("https://evil.example"),
                ..base()
            })
            .status,
            403
        );
        assert_eq!(a.route(&Req { marker: None, ..base() }).status, 403);
        assert_eq!(a.route(&base()).status, 200);
    }

    #[test]
    fn save_open_all_and_forget() {
        let (a, seen) = app("flow");
        let s = json!({ "words": "doc martens", "max": 60, "sites": ["depop", "grailed"] });
        let (_, v) = post(&a, "/api/save", json!({ "name": "Boots", "search": s }));
        assert_eq!(v["saved"][0]["opened"], Value::Null);
        let (_, v) = post(&a, "/api/open", json!({ "search": s, "name": "Boots" }));
        assert!(v["saved"][0]["opened"].is_u64());
        assert_eq!(seen.borrow().len(), 2, "one tab per picked site");
        post(&a, "/api/open", json!({ "search": s, "pictures": true }));
        assert!(seen.borrow()[2].starts_with("https://www.google.com/search?udm=2"));
        let (_, v) = post(&a, "/api/forget", json!({ "name": "Boots" }));
        assert_eq!(v["saved"], json!([]));
        std::fs::remove_dir_all(&a.dir).unwrap();
    }

    #[test]
    fn a_caption_and_a_screenshot_give_searches() {
        let (a, _) = app("dupe");
        let (st, v) = post(&a, "/api/dupe", json!({ "text": "https://vm.tiktok.com/ZMabc/ led sunset lamp" }));
        assert_eq!((st, v["craft"]["ladder"][0]["query"].as_str().unwrap()), (200, "led sunset lamp"));
        assert_eq!(post(&a, "/api/dupe", json!({ "text": " " })).0, 400);
        let png = include_bytes!("../../tok-dupe/crates/ocr/tests/fixtures/packaging.png");
        let shot = |kind, body: &[u8]| {
            let r = a.route(&Req {
                method: "POST",
                url: "/api/image",
                host: Some("127.0.0.1:8796"),
                marker: Some("1"),
                content_type: Some(kind),
                body,
                ..Default::default()
            });
            (r.status, serde_json::from_str::<Value>(&r.body).unwrap())
        };
        let (st, v) = shot("image/png", png);
        assert_eq!(st, 200);
        let (_, v) = post(&a, "/api/dupe", json!({ "screen": [v["text"]] }));
        assert!(
            v["craft"]["ladder"][0]["query"].as_str().unwrap().contains("portable blender"),
            "{v}"
        );
        assert_eq!(shot("text/plain", b"x").0, 400);
        assert_eq!(shot("image/png", &vec![0; MAX_IMAGE + 1]).0, 413);
        assert_eq!(
            post(&a, "/api/dupe", json!({ "text": "x".repeat(MAX_BODY) })).0,
            413,
            "only a screenshot can be large"
        );
    }

    #[test]
    fn an_empty_search_says_what_is_missing() {
        let (a, seen) = app("empty");
        let (st, v) = post(&a, "/api/find", json!({ "words": " " }));
        assert_eq!((st, v["error"].as_str().unwrap()), (400, "Type what to search for."));
        assert_eq!(post(&a, "/api/open", json!({ "search": { "words": "" } })).0, 400);
        assert!(seen.borrow().is_empty());
    }
}
