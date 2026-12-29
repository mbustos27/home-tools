//! One window for every tool that has a page: its own icon and taskbar button, a title bar in the page's color, and the size and place
//! it had last time. A second start brings the open window to the front.
use crate::{engine, open, update, win};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tao::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::windows::{EventLoopBuilderExtWindows, IconExtWindows, WindowBuilderExtWindows, WindowExtWindows};
use tao::window::{Icon, WindowBuilder};
use wry::{WebContext, WebViewBuilder};

/// Asks an open window to look for a page to go to (a private message, WM_APP + 7).
const GO: u32 = 0x8007;

enum Msg {
    Ready(Result<open::Opened, String>),
    Title(String),
    /// The page's background, for the title bar.
    Color(u8, u8, u8),
    Close,
    /// Another start asks this window for a page.
    Go,
    /// A page of a tool is there.
    Loaded,
    /// There is a newer version of Home Tools.
    Newer(String),
    Update,
    NotNow,
    Never,
}

#[derive(Serialize, Deserialize, Clone, Copy)]
struct Place {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    max: bool,
}

/// Runs in every page. The page's own "Close" closes the window, and the title bar follows the page's theme.
const SCRIPT: &str = r#"(() => {
  if (window.top !== window) return;
  const say = (m) => window.ipc.postMessage(m);
  window.close = () => say("close");
  // A page that has to talk to a tab of the usual browser asks for it with data-browser.
  addEventListener("click", (e) => {
    const a = e.target.closest?.("a[data-browser]");
    if (a) { e.preventDefault(); say("browser " + a.href); }
  }, true);
  let last = "";
  const look = () => {
    const see = (e) => e && getComputedStyle(e).backgroundColor;
    const head = document.querySelector("body > header, header");
    const c = [head, document.body, document.documentElement].map(see).find((c) => c && !/, 0\)$|transparent/.test(c)) || "";
    if (c && c !== last) say("color " + (last = c));
  };
  const start = () => {
    look();
    new MutationObserver(() => setTimeout(look, 60)).observe(document.documentElement, { attributes: true, subtree: true, attributeFilter: ["class", "data-theme", "style"] });
    matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => setTimeout(look, 60));
    addEventListener("load", look);
  };
  document.readyState === "loading" ? addEventListener("DOMContentLoaded", start) : start();
})();"#;

/// Says at the bottom of a page that there is a newer version. In a tree of its own, so neither style reaches the other.
const NEWER: &str = r#"((v) => {
  if (window.top !== window || !document.body || document.getElementById("home-tools-update")) return;
  const host = document.createElement("div"), root = host.attachShadow({ mode: "closed" });
  host.id = "home-tools-update";
  host.style.cssText = "all:initial;position:fixed;right:16px;bottom:16px;z-index:2147483647";
  const box = document.createElement("div");
  box.setAttribute("role", "status");
  box.style.cssText = "display:flex;flex-wrap:wrap;align-items:center;gap:8px;max-width:calc(100vw - 32px);box-sizing:border-box;padding:10px 10px 10px 16px;border-radius:14px;background:#2a1217;border:1px solid #b06a7a;color:#f8eff0;font:600 14px system-ui,'Segoe UI',sans-serif;box-shadow:0 6px 24px rgba(0,0,0,.35)";
  const text = document.createElement("span");
  text.textContent = "Home Tools " + v + " is available";
  text.style.marginRight = "6px";
  box.append(text);
  for (const [name, what] of [["Update", "update"], ["Not now", "not now"], ["Stop checking", "never"]]) {
    const b = document.createElement("button");
    b.type = "button";
    b.textContent = name;
    b.style.cssText = "font:inherit;min-height:34px;padding:0 14px;border-radius:10px;cursor:pointer;" + (what === "update" ? "background:#f96985;color:#24060f;border:1px solid #f96985" : "background:transparent;color:#f8eff0;border:1px solid #6b5157");
    b.onclick = () => { host.remove(); window.ipc.postMessage(what); };
    box.append(b);
  }
  root.append(box);
  document.body.append(host);
})"#;

/// "color rgb(1, 2, 3)" as numbers.
fn color(text: &str) -> Option<(u8, u8, u8)> {
    let inner = text
        .strip_prefix("color rgb")?
        .trim_start_matches('a')
        .strip_prefix('(')?
        .strip_suffix(')')?;
    let mut n = inner.split(',').map(|p| p.trim().parse::<u8>().ok());
    Some((n.next()??, n.next()??, n.next()??))
}

/// The page this window is for. Anything else opens in the browser.
fn is_own(url: &str, page: &str) -> bool {
    url == page.trim_end_matches('/') || url.starts_with(page) || url == "about:blank" || url.starts_with("data:text/html")
}

/// Only links a page may hand to Windows.
fn is_link(url: &str) -> bool {
    ["http://", "https://", "mailto:"].iter().any(|s| url.starts_with(s))
}

/// A page that does not belong in this window: a tool's page gets a window of its own, the rest goes to the browser.
fn elsewhere(url: &str, from: &str) {
    if open::local(url).is_some() {
        if let Ok(me) = std::env::current_exe() {
            let _ = std::process::Command::new(me).args(["page", url, "--beside", from]).spawn();
        }
    } else if is_link(url) {
        let _ = win::open(url);
    }
}

fn waiting(name: &str, dark: bool) -> String {
    let (bg, ink) = if dark { ("#170508", "#d3bfc1") } else { ("#fff6f3", "#633a41") };
    let name = name.replace('&', "&amp;").replace('<', "&lt;");
    format!(
        "<!doctype html><title>{name}</title><body style='margin:0;height:100vh;display:grid;place-items:center;background:{bg};color:{ink};font:17px system-ui,\"Segoe UI\"'>Opening {name}"
    )
}

pub struct Shown<'a> {
    /// Names the window for Windows and for its kept size: the tool's folder, or its port.
    pub id: &'a str,
    pub name: &'a str,
    /// The tool's address, `http://127.0.0.1:PORT/`.
    pub own: String,
    /// The page to show if the window is open already; none leaves it where it is.
    pub go: Option<&'a str>,
    /// The title bar says what the page calls itself.
    pub titled: bool,
    pub icon: PathBuf,
}

pub fn run(s: Shown, job: impl FnOnce() -> Result<open::Opened, String> + Send + 'static) -> Result<(), String> {
    let Shown {
        id: folder,
        name,
        own,
        go,
        titled,
        icon,
    } = s;
    let class = format!("HomeTools.{folder}");
    let home = win::local_app_data().join("home-tools").join("windows");
    std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    let asked = home.join(format!("{folder}.go"));
    // Only a page with more than the bare address moves an open window: what is typed in it stays otherwise.
    let part = go.filter(|u| *u != own);
    if win::is_open(&class) {
        if let Some(u) = part {
            std::fs::write(&asked, u).map_err(|e| format!("{}: {e}", asked.display()))?;
        }
        win::bring_forward(&class, GO);
        return Ok(());
    }
    win::own_taskbar_button(&class);
    let heard = std::rc::Rc::new(std::cell::OnceCell::<tao::event_loop::EventLoopProxy<Msg>>::new());
    let tell = heard.clone();
    let events = EventLoopBuilder::<Msg>::with_user_event()
        .with_msg_hook(move |m| {
            if win::message(m) == GO
                && let Some(p) = tell.get()
            {
                let _ = p.send_event(Msg::Go);
            }
            false
        })
        .build();
    let _ = heard.set(events.create_proxy());
    let kept: PathBuf = home.join(format!("{folder}.json"));
    let last: Option<Place> = std::fs::read(&kept).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let icon = Icon::from_path(icon, Some(PhysicalSize::new(48, 48))).ok();
    let window = WindowBuilder::new()
        .with_title(name)
        .with_inner_size(LogicalSize::new(1120.0, 820.0))
        .with_min_inner_size(LogicalSize::new(420.0, 380.0))
        .with_visible(false)
        .with_window_classname(&class)
        .with_window_icon(icon.clone())
        .with_taskbar_icon(icon)
        .build(&events)
        .map_err(|e| e.to_string())?;
    // A place on a screen that is no longer there is not used.
    let on_screen = |p: &Place| {
        window.available_monitors().any(|m| {
            let (o, s) = (m.position(), m.size());
            p.x + 80 >= o.x && p.x + 80 < o.x + s.width as i32 && p.y + 10 >= o.y && p.y + 10 < o.y + s.height as i32
        })
    };
    if let Some(p) = last.filter(|p| on_screen(p)) {
        window.set_inner_size(PhysicalSize::new(p.w, p.h));
        window.set_outer_position(PhysicalPosition::new(p.x, p.y));
        window.set_maximized(p.max);
    } else if let Some(m) = window.current_monitor() {
        let (s, o, at) = (m.size(), window.outer_size(), m.position());
        let (w, h) = (o.width.min(s.width * 9 / 10), o.height.min(s.height * 17 / 20));
        window.set_inner_size(PhysicalSize::new(w, h));
        window.set_outer_position(PhysicalPosition::new(
            at.x + ((s.width - w) / 2) as i32,
            at.y + ((s.height - h) / 3) as i32,
        ));
    }
    let dark = window.theme() == tao::window::Theme::Dark;
    let first = if dark { (0x17, 0x05, 0x08) } else { (0xff, 0xf6, 0xf3) };
    win::title_bar(window.hwnd(), first);
    let (said, ready, named) = (events.create_proxy(), events.create_proxy(), events.create_proxy());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let done = job();
        let _ = tx.send(done.clone());
        ready.send_event(Msg::Ready(done))
    });
    // Looked up on the side: the page never waits for it.
    let places = std::env::current_exe()
        .ok()
        .and_then(|me| me.parent().map(|d| engine::Places::around(d, engine::Places::real())));
    let (newer, loaded) = (events.create_proxy(), events.create_proxy());
    if let Some(p) = places.clone() {
        std::thread::spawn(move || update::for_window(&p).map(|v| newer.send_event(Msg::Newer(v))));
    }
    let port = own.clone();
    let from = folder.trim_end_matches("-more").to_string();
    let own_now = std::rc::Rc::new(std::cell::Cell::new(true));
    let (at, called) = (own_now.clone(), name.to_string());
    let mut web = WebContext::new(Some(home.join("web")));
    let page = WebViewBuilder::new_with_web_context(&mut web)
        .with_background_color((first.0, first.1, first.2, 255))
        .with_html(waiting(name, dark))
        .with_initialization_script(SCRIPT)
        .with_ipc_handler(move |r| {
            let m = match r.body().as_str() {
                t if t.starts_with("browser ") => {
                    let url = &t[8..];
                    if is_link(url) {
                        let _ = win::open(url);
                    }
                    None
                }
                "close" => Some(Msg::Close),
                "update" => Some(Msg::Update),
                "not now" => Some(Msg::NotNow),
                "never" => Some(Msg::Never),
                t => color(t).map(|(r, g, b)| Msg::Color(r, g, b)),
            };
            if let Some(m) = m {
                let _ = said.send_event(m);
            }
        })
        .with_on_page_load_handler(move |e, u| {
            if matches!(e, wry::PageLoadEvent::Finished) && open::local(&u).is_some() {
                let _ = loaded.send_event(Msg::Loaded);
            }
        })
        .with_document_title_changed_handler(move |t| {
            // Our own page keeps the tool's name. A part of the tool, such as Shop Hub's gift planner, brings its own.
            let own_page = !titled && at.get();
            if own_page {
                let _ = named.send_event(Msg::Title(called.clone()));
            } else if !t.is_empty() && !t.starts_with("about:") && !t.starts_with("data:") {
                let _ = named.send_event(Msg::Title(t));
            }
        })
        .with_navigation_handler({
            let from = from.clone();
            move |u| {
                // A tool may move on to a page of its parts, which has a link back.
                let stays = is_own(&u, &port) || open::local(&u).is_some();
                if stays {
                    own_now.set(is_own(&u, &port));
                } else {
                    elsewhere(&u, &from);
                }
                stays
            }
        })
        .with_new_window_req_handler(move |u, _| {
            elsewhere(&u, &from);
            wry::NewWindowResponse::Deny
        })
        .build(&window);
    let page = match page {
        Ok(p) => p,
        // Without a window the page is still there: the browser shows it.
        Err(_) => {
            drop(window);
            return match rx.recv().map_err(|e| e.to_string())?? {
                open::Opened::Page(url) => win::open(&url),
                open::Opened::Itself => Ok(()),
            };
        }
    };
    window.set_visible(true);
    window.set_focus();
    let mut held = Some((page, web));
    let mut normal = last;
    let (mut there, mut version) = (false, None::<String>);
    events.run(move |e, _, flow| {
        *flow = ControlFlow::Wait;
        match e {
            Event::UserEvent(Msg::Ready(Ok(open::Opened::Page(url)))) => {
                if let Some((page, _)) = &held {
                    let _ = page.load_url(&url);
                }
            }
            // The tool has a window of its own after all.
            Event::UserEvent(Msg::Ready(Ok(open::Opened::Itself))) => *flow = ControlFlow::Exit,
            Event::UserEvent(Msg::Ready(Err(why))) => {
                window.set_visible(false);
                win::say(&why, true);
                *flow = ControlFlow::ExitWithCode(1);
            }
            Event::UserEvent(m @ (Msg::Loaded | Msg::Newer(_))) => {
                match m {
                    Msg::Newer(v) => version = Some(v),
                    _ => there = true,
                }
                if let (true, Some(v), Some((page, _))) = (there, &version, &held) {
                    let _ = page.evaluate_script(&format!("{NEWER}({})", serde_json::json!(v)));
                }
            }
            Event::UserEvent(m @ (Msg::Update | Msg::NotNow | Msg::Never)) => {
                if let (Some(v), Some(p)) = (version.take(), &places) {
                    let done = match m {
                        Msg::NotNow => update::not_now(p, &v),
                        Msg::Never => update::turn(p, false),
                        _ => std::env::current_exe()
                            .and_then(|me| std::process::Command::new(me).args(["update", "--now"]).spawn())
                            .map(|_| ())
                            .map_err(|e| e.to_string()),
                    };
                    if let Err(e) = done {
                        win::say(&e, true);
                    }
                }
            }
            Event::UserEvent(Msg::Title(t)) => window.set_title(&t),
            Event::UserEvent(Msg::Go) => {
                let url = std::fs::read_to_string(&asked).unwrap_or_default();
                let _ = std::fs::remove_file(&asked);
                if let Some((page, _)) = held.as_ref().filter(|_| url.starts_with(&own)) {
                    let _ = page.load_url(&url);
                }
            }
            Event::UserEvent(Msg::Color(r, g, b)) => win::title_bar(window.hwnd(), (r, g, b)),
            Event::WindowEvent {
                event: WindowEvent::Moved(_) | WindowEvent::Resized(_),
                ..
            } if !window.is_minimized() => {
                let max = window.is_maximized();
                match &mut normal {
                    // The size to go back to stays while the window fills the screen.
                    Some(p) if max => p.max = true,
                    _ => {
                        if let Ok(at) = window.outer_position() {
                            let s = window.inner_size();
                            normal = Some(Place {
                                x: at.x,
                                y: at.y,
                                w: s.width,
                                h: s.height,
                                max,
                            });
                        }
                    }
                }
            }
            Event::UserEvent(Msg::Close)
            | Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if let Some(p) = normal {
                    let _ = std::fs::write(&kept, serde_json::to_vec(&p).expect("plain data"));
                }
                drop(held.take());
                *flow = ControlFlow::Exit;
            }
            _ => {}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_tools_own_page_stays_in_the_window() {
        let page = "http://127.0.0.1:8793/";
        assert!(is_own("http://127.0.0.1:8793/payback?x=1", page) && is_own("http://127.0.0.1:8793", page));
        for u in [
            "http://127.0.0.1:87930/",
            "http://127.0.0.1:8790/",
            "https://example.com/",
            "file:///C:/x",
        ] {
            assert!(!is_own(u, page), "{u}");
        }
        assert!(is_link("https://example.com") && !is_link("file:///C:/x.exe") && !is_link("ms-settings:x"));
    }

    #[test]
    fn only_pages_of_this_computer_get_a_window() {
        assert_eq!(
            open::local("http://127.0.0.1:8781/plan?x=1#a"),
            Some(("http://127.0.0.1:8781/".into(), 8781))
        );
        assert_eq!(open::local("http://127.0.0.1:8781"), Some(("http://127.0.0.1:8781/".into(), 8781)));
        for u in [
            "https://127.0.0.1:1/",
            "http://127.0.0.1:0/",
            "http://127.0.0.1:80@example.com/",
            "http://127.0.0.1/",
            "http://example.com/",
        ] {
            assert_eq!(open::local(u), None, "{u}");
        }
    }

    #[test]
    fn the_title_bar_color_comes_from_the_page() {
        assert_eq!(color("color rgb(23, 5, 8)"), Some((23, 5, 8)));
        assert_eq!(color("color rgba(23, 5, 8, 0.9)"), Some((23, 5, 8)));
        assert_eq!(color("color rgb(300, 5, 8)"), None);
        assert_eq!(color("close"), None);
    }
}
