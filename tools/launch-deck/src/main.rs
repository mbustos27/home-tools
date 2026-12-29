#![cfg_attr(not(test), windows_subsystem = "windows")]
//! launch-deck: one shortcut opens a search box over your own tools, apps, games and project folders.

mod alert;
mod cli;
mod close;
mod config;
mod items;
mod rank;
mod start;
mod today;
mod update;
mod win;

use config::Config;
use items::{Item, Kind, Target};
use rank::Used;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tao::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::windows::{WindowBuilderExtWindows, WindowExtWindows};
use tao::window::{Window, WindowBuilder};
use wry::{MemoryUsageLevel, WebView, WebViewBuilder, WebViewExtWindows};

const WIDTH: f64 = 680.0;
const HEIGHT: f64 = 540.0;
const ROWS: usize = 40;
/// Apps and games are looked up again when the window opens after this long.
const STALE: Duration = Duration::from_secs(10 * 60);

pub enum Msg {
    Signal(win::Signal),
    Page(String),
    Loaded(Vec<Item>),
    /// The tools that run, and those of them with a newer program on the disk.
    Running(HashSet<usize>, HashSet<usize>),
    /// It runs; this part of its page is wanted.
    Started(usize, String),
    Today(Vec<today::Row>),
    /// The newer version of Home Tools, if there is one.
    Newer(Option<String>),
    Failed(usize, String),
    Closed(Vec<(String, Result<(), String>)>),
    Restarted(Vec<(usize, Result<(), String>)>),
}

type Icons = Arc<Mutex<HashMap<String, Option<String>>>>;

struct Deck {
    dir: PathBuf,
    cfg: Config,
    items: Vec<Item>,
    used: Used,
    running: HashSet<usize>,
    starting: HashSet<usize>,
    closing: HashSet<usize>,
    restarting: HashSet<usize>,
    outdated: HashSet<usize>,
    today: Vec<today::Row>,
    newer: Option<String>,
    asked: Option<Instant>,
    /// Every Today row, not only the soonest.
    all_today: bool,
    query: String,
    note: String,
    shown: bool,
    loaded: Option<Instant>,
    icons: Icons,
    window: Window,
    page: WebView,
    proxy: EventLoopProxy<Msg>,
}

fn today_id(r: &today::Row) -> String {
    format!("today:{}:{}", r.tool, r.text)
}

fn today() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() / 86400)
        .unwrap_or(0)
}

impl Deck {
    fn js(&self, call: &str, arg: Value) {
        let _ = self.page.evaluate_script(&format!("deck.{call}({arg})"));
    }

    fn rows(&self) {
        let found = rank::search(&self.items, &self.query, &self.used, today(), ROWS);
        let mut rows: Vec<Value> = found
            .into_iter()
            .map(|i| {
                let it = &self.items[i];
                let state = match it.target {
                    Target::Tool(t) if self.starting.contains(&t) => "starting",
                    Target::Tool(t) if self.closing.contains(&t) => "closing",
                    Target::Tool(t) if self.restarting.contains(&t) => "restarting",
                    _ if it.missing && !matches!(it.target, Target::Tool(t) if self.running.contains(&t)) => "not built",
                    Target::Tool(t) if self.running.contains(&t) && self.outdated.contains(&t) => "update ready",
                    Target::Tool(t) if self.running.contains(&t) => "running",
                    Target::Startup => if win::starts_with_windows() { "on" } else { "off" },
                    Target::Updates if self.newer.is_some() => "new version",
                    _ => "",
                };
                json!({"id": it.id, "kind": it.kind.label(), "name": it.name, "about": it.about, "state": state, "folder": it.folder.is_some()})
            })
            .collect();
        let words = self.query.trim();
        if words.is_empty() && self.cfg.today {
            let now = win::local_now();
            let (shown, more) = today::choose(&self.today, self.all_today, now);
            let mut top: Vec<Value> = shown
                .into_iter()
                .filter_map(|r| {
                    let t = self.cfg.tool.get(r.tool)?;
                    let (due, urgent) = today::label(r.due.as_deref(), now);
                    Some(json!({"id": today_id(r), "kind": "Today", "name": r.text, "about": t.name, "state": "", "side": due, "urgent": urgent, "folder": false}))
                })
                .collect();
            if more > 0 {
                top.push(json!({"id": "more today", "kind": "Today", "name": format!("{more} more"), "about": "", "state": "", "side": "", "folder": false}));
            }
            rows.splice(0..0, top);
        }
        if !words.is_empty() && !self.cfg.web_search.is_empty() {
            rows.push(json!({"id": "web", "kind": "Web", "name": format!("Search the web for “{words}”"), "about": "", "state": "", "folder": false}));
        }
        self.js("rows", json!({"q": self.query, "rows": rows}));
        let mut up: Vec<usize> = self.running.iter().copied().filter(|n| *n < self.cfg.tool.len()).collect();
        up.sort_unstable();
        let up: Vec<Value> = up
            .into_iter()
            .map(|n| {
                let t = &self.cfg.tool[n];
                json!({
                    "n": n, "name": t.name, "stays": t.keep_running, "newer": self.outdated.contains(&n),
                    "closing": self.closing.contains(&n), "restarting": self.restarting.contains(&n),
                })
            })
            .collect();
        self.js("up", json!(up));
    }

    fn note(&mut self, text: &str) {
        self.note = text.into();
        self.js("note", json!(text));
    }

    fn send_icons(&self) {
        let map: HashMap<&str, &str> = self
            .items
            .iter()
            .filter_map(|i| Some((i.id.as_str(), i.icon.as_deref()?)))
            .collect();
        self.js("icons", json!(map));
    }

    /// Looks for games and apps on another thread.
    fn load(&mut self) {
        self.loaded = Some(Instant::now());
        let (cfg, icons, proxy) = (self.cfg.clone(), self.icons.clone(), self.proxy.clone());
        std::thread::spawn(move || {
            let mut games = win::steam_folder().map(|s| items::steam_games(s.as_ref())).unwrap_or_default();
            let data = std::env::var("ProgramData").unwrap_or_default();
            games.extend(items::epic_games(
                &PathBuf::from(data).join("Epic/EpicGamesLauncher/Data/Manifests"),
            ));
            let mut icons = icons.lock().unwrap_or_else(|e| e.into_inner());
            // Names first, so they can be searched at once; pictures follow.
            for draw in [false, true] {
                let mut games = games.clone();
                for d in &cfg.games_in {
                    games.extend(win::shortcuts(&config::expand(d), Kind::Game, &mut icons, draw));
                }
                let mut apps = win::apps(&mut icons, draw);
                for d in &cfg.apps_in {
                    apps.extend(win::shortcuts(&config::expand(d), Kind::App, &mut icons, draw));
                }
                let _ = proxy.send_event(Msg::Loaded(items::merge(&cfg, games, apps)));
            }
        });
    }

    fn look_for_running(&self) {
        let tools = self.cfg.tool.clone();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let up = close::running(&tools);
            let newer = close::all_outdated(&tools, &up);
            let _ = proxy.send_event(Msg::Running(up, newer));
        });
    }

    fn ask_today(&self) {
        if self.cfg.today {
            let (tools, proxy) = (self.cfg.tool.clone(), self.proxy.clone());
            std::thread::spawn(move || {
                today::fetch(&tools, today::EACH, |rows| {
                    let _ = proxy.send_event(Msg::Today(rows));
                })
            });
        }
    }

    /// Asks the package's own program, which asks GitHub once a day. Outside the package there is none, and nothing is asked.
    fn ask_newer(&mut self) {
        if let Some(app) = update::app()
            && self.asked.is_none_or(|t| t.elapsed() > STALE)
        {
            self.asked = Some(Instant::now());
            let proxy = self.proxy.clone();
            std::thread::spawn(move || proxy.send_event(Msg::Newer(update::newer(&app))));
        }
    }

    fn update(&mut self, now: bool) {
        self.asked = None; // the switch or the version may be another one afterwards
        match update::app()
            .ok_or("Home Tools is not installed here.".into())
            .and_then(|a| update::open(&a, now))
        {
            Ok(()) => self.hide(),
            Err(e) => self.note(&e),
        }
    }

    fn show(&mut self) {
        if self.shown {
            self.window.set_focus();
            let _ = self.page.focus();
            return;
        }
        // On the screen the mouse is on, a little above the middle.
        let at = self.window.cursor_position().unwrap_or(PhysicalPosition::new(0.0, 0.0));
        let screen = self.window.monitor_from_point(at.x, at.y).or_else(|| self.window.primary_monitor());
        let (p, s, k) = screen.map_or((PhysicalPosition::new(0, 0), PhysicalSize::new(1280, 720), 1.0), |m| {
            (m.position(), m.size(), m.scale_factor())
        });
        let (w, h) = ((WIDTH * k) as i32, (HEIGHT * k) as i32);
        let (x, y) = (p.x + (s.width as i32 - w) / 2, p.y + ((s.height as i32 - h) as f64 * 0.35) as i32);
        self.shown = true;
        self.all_today = false;
        self.query.clear();
        let _ = self.page.set_memory_usage_level(MemoryUsageLevel::Normal);
        self.js("opened", json!(self.cfg.hotkey));
        self.rows();
        win::show(self.window.hwnd(), x, y, w, h);
        let _ = self.page.set_bounds(wry::Rect {
            position: PhysicalPosition::new(0, 0).into(),
            size: PhysicalSize::new(w, h).into(),
        });
        let _ = self.page.focus();
        if !self.cfg.alert_with.is_empty()
            && let Some(why) = alert::trouble(&self.dir)
        {
            self.note(&format!("A phone alert was not sent: {why}"));
        }
        self.look_for_running();
        self.ask_today();
        self.ask_newer();
        if self.loaded.is_none_or(|t| t.elapsed() > STALE) {
            self.load();
        }
    }

    fn hide(&mut self) {
        if self.shown {
            self.shown = false;
            win::hide(self.window.hwnd());
            let _ = self.page.set_memory_usage_level(MemoryUsageLevel::Low);
            if !self.note.starts_with("config.toml") && !self.note.starts_with("Another program") {
                self.note("");
            }
        }
    }

    fn reload(&mut self) {
        let (cfg, wrong) = config::load(&self.dir);
        if wrong.is_none() {
            if cfg.hotkey != self.cfg.hotkey
                && let Ok((m, k)) = config::parse_hotkey(&cfg.hotkey)
            {
                win::rekey(m, k);
            }
            self.cfg = cfg;
            self.running.clear();
            self.closing.clear();
            self.restarting.clear();
            self.outdated.clear();
            self.today.clear();
        }
        self.items = items::merge(&self.cfg, vec![], vec![]);
        self.note(&wrong.unwrap_or_else(|| "Settings read again.".into()));
        self.load();
        self.look_for_running();
        self.ask_today();
        self.js("opened", json!(self.cfg.hotkey));
        self.query.clear();
        self.rows();
    }

    /// Closes these tools at the same time; one answer comes when all are done.
    fn close(&mut self, which: Vec<usize>) {
        let which: Vec<usize> = which.into_iter().filter(|n| self.idle(*n) && self.closing.insert(*n)).collect();
        if which.is_empty() {
            return;
        }
        let tools: Vec<_> = which.iter().map(|n| self.cfg.tool[*n].clone()).collect();
        self.rows();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let jobs: Vec<_> = tools
                .into_iter()
                .map(|t| (t.name.clone(), std::thread::spawn(move || close::close(&t))))
                .collect();
            let done = jobs
                .into_iter()
                .map(|(n, j)| {
                    let r = j.join().unwrap_or_else(|_| Err(format!("Closing {n} stopped unexpectedly.")));
                    (n, r)
                })
                .collect();
            let _ = proxy.send_event(Msg::Closed(done));
        });
    }

    /// It runs, and nothing is being done to it.
    fn idle(&self, n: usize) -> bool {
        self.running.contains(&n) && ![&self.starting, &self.closing, &self.restarting].iter().any(|s| s.contains(&n))
    }

    /// Closes these tools and starts them again. Their pages stay as they are in the browser.
    fn restart(&mut self, which: Vec<usize>) {
        let which: Vec<usize> = which.into_iter().filter(|n| self.idle(*n)).collect();
        if which.is_empty() {
            return;
        }
        self.restarting.extend(&which);
        self.rows();
        let jobs: Vec<_> = which.iter().map(|n| (*n, self.cfg.tool[*n].clone())).collect();
        let (proxy, log) = (self.proxy.clone(), self.dir.join("log"));
        std::thread::spawn(move || {
            let jobs: Vec<_> = jobs
                .into_iter()
                .map(|(n, t)| {
                    let log = log.clone();
                    (n, std::thread::spawn(move || again(&t, &log)))
                })
                .collect();
            let done = jobs
                .into_iter()
                .map(|(n, j)| (n, j.join().unwrap_or_else(|_| Err("Restarting stopped unexpectedly.".into()))))
                .collect();
            let _ = proxy.send_event(Msg::Restarted(done));
        });
    }

    fn close_all(&mut self) {
        let (stay, go): (Vec<usize>, Vec<usize>) = self.running.iter().partition(|n| self.cfg.tool[**n].keep_running);
        if go.is_empty() {
            self.note(if stay.is_empty() {
                "No tool is running."
            } else {
                "Only tools set to keep running are open."
            });
        }
        self.close(go);
    }

    fn open(&mut self, what: &str) {
        match win::open(what) {
            Ok(()) => self.hide(),
            Err(e) => self.note(&e),
        }
    }

    fn open_today(&mut self, r: today::Row) {
        let Some(t) = self.cfg.tool.get(r.tool) else { return };
        if r.open.starts_with("https://") {
            self.open(&r.open);
        } else if t.run.is_empty() {
            let folder = t.folder();
            self.open(&folder.to_string_lossy());
        } else {
            self.start(r.tool, r.open);
        }
    }

    fn start(&mut self, n: usize, part: String) {
        let t = self.cfg.tool[n].clone();
        if t.missing() {
            self.note(&format!(
                "{} is not built: {} is missing. Ctrl+Enter opens its folder.",
                t.name,
                t.program().display()
            ));
        } else if !self.closing.contains(&n) && !self.restarting.contains(&n) && self.starting.insert(n) {
            self.note(&format!("Starting {}…", t.name));
            self.rows();
            let (proxy, log) = (self.proxy.clone(), self.dir.join("log"));
            std::thread::spawn(move || {
                let _ = proxy.send_event(match start::start(&t, &log) {
                    Ok(()) => Msg::Started(n, part),
                    Err(e) => Msg::Failed(n, e),
                });
            });
        }
    }

    /// Opens a row. False: launch-deck should quit.
    fn act(&mut self, id: &str, folder: bool) -> bool {
        if id == "web" {
            let url = self.cfg.web_search.replace("{}", &percent(self.query.trim()));
            self.open(&url);
            return true;
        }
        if id == "more today" {
            self.all_today = true;
            self.rows();
            return true;
        }
        if let Some(r) = self.today.iter().find(|r| today_id(r) == id).cloned() {
            self.open_today(r);
            return true;
        }
        let Some(it) = self.items.iter().find(|i| i.id == id).cloned() else {
            return true;
        };
        if it.kind != Kind::Command {
            let u = self.used.entry(it.id.clone()).or_default();
            *u = (u.0 + 1, today());
            let _ = std::fs::write(self.dir.join("used.json"), serde_json::to_string(&self.used).unwrap_or_default());
        }
        if folder {
            if let Some(f) = &it.folder {
                self.open(&f.to_string_lossy());
            }
            return true;
        }
        match it.target {
            Target::Open(what) => self.open(&what),
            Target::Settings => self.open(&self.dir.join("config.toml").to_string_lossy()),
            Target::CloseAll => self.close_all(),
            Target::Startup => {
                let on = !win::starts_with_windows();
                self.note(&match win::set_starts_with_windows(on) {
                    Ok(()) if on => format!("launch-deck starts at sign-in. {} opens it.", self.cfg.hotkey),
                    Ok(()) => "launch-deck no longer starts at sign-in.".into(),
                    Err(e) => e,
                });
                self.rows();
            }
            Target::Updates => self.update(false),
            Target::Reload => self.reload(),
            Target::Quit => return false,
            Target::Tool(n) => self.start(n, String::new()),
        }
        true
    }

    /// A message from the page. False: quit.
    fn page_said(&mut self, body: &str) -> bool {
        let v: Value = serde_json::from_str(body).unwrap_or_default();
        match v["t"].as_str() {
            Some("ready") => {
                self.send_icons();
                self.rows();
                self.js("opened", json!(self.cfg.hotkey));
                self.js("note", json!(self.note));
            }
            Some("q") => {
                self.query = v["q"].as_str().unwrap_or("").into();
                self.rows();
            }
            Some("open") => return self.act(v["id"].as_str().unwrap_or(""), v["folder"] == true),
            Some("close") => {
                if let Some(Target::Tool(n)) = self.items.iter().find(|i| i.id == v["id"]).map(|i| i.target.clone()) {
                    self.close(vec![n]);
                } else if let Some(n) = v["n"].as_u64() {
                    self.close(vec![n as usize]);
                }
            }
            Some("restart") => {
                if let Some(Target::Tool(n)) = self.items.iter().find(|i| i.id == v["id"]).map(|i| i.target.clone()) {
                    self.restart(vec![n]);
                }
            }
            Some("restart updated") => self.restart(self.outdated.iter().copied().collect()),
            Some("close all") => self.close_all(),
            Some("update") => self.update(true),
            Some("hide") => self.hide(),
            _ => {}
        }
        true
    }

    /// False: quit.
    fn handle(&mut self, m: Msg) -> bool {
        use win::Signal::*;
        match m {
            Msg::Signal(Hotkey) if self.shown => self.hide(),
            Msg::Signal(Hotkey) if self.cfg.quiet_in_full_screen && win::full_screen_in_front() => {}
            Msg::Signal(Hotkey | Show) => self.show(),
            Msg::Signal(Settings) => self.open(&self.dir.join("config.toml").to_string_lossy()),
            Msg::Signal(Quit) => return false,
            Msg::Signal(Front(h)) => {
                if self.shown && h != self.window.hwnd() {
                    self.hide();
                }
            }
            Msg::Signal(HotkeyTaken) => {
                let t = format!(
                    "Another program uses {}. Set a different hotkey in the settings file, then choose Reload settings.",
                    self.cfg.hotkey
                );
                self.note(&t);
            }
            Msg::Page(b) => return self.page_said(&b),
            Msg::Loaded(items) => {
                self.items = items;
                self.send_icons();
                self.rows();
            }
            Msg::Running(up, newer) => {
                self.running = up;
                self.outdated = newer;
                self.rows();
            }
            Msg::Today(rows) => {
                if rows != self.today {
                    self.today = rows;
                    self.rows();
                }
            }
            Msg::Newer(v) => {
                self.js("newer", json!(v));
                self.newer = v;
                self.rows();
            }
            Msg::Started(n, part) => {
                self.starting.remove(&n);
                self.running.insert(n);
                let t = &self.cfg.tool[n];
                if t.port != 0 && !t.opens_itself {
                    let url = t.url() + part.trim_start_matches('/');
                    if let Err(e) = start::show(t, &url) {
                        self.note(&e);
                        return true;
                    }
                }
                self.hide();
                self.note("");
                self.rows();
            }
            Msg::Closed(done) => {
                let note = done_note("Closed", &done);
                self.running.retain(|n| {
                    let name = &self.cfg.tool[*n].name;
                    !done.iter().any(|(d, r)| d == name && r.is_ok())
                });
                self.closing.retain(|n| !done.iter().any(|(d, _)| *d == self.cfg.tool[*n].name));
                self.note(&note);
                self.rows();
                if !self.shown && done.iter().any(|(_, r)| r.is_err()) {
                    win::notify(&note);
                }
                self.look_for_running();
            }
            Msg::Restarted(done) => {
                let mut named = vec![];
                for (n, r) in done {
                    self.restarting.remove(&n);
                    self.outdated.remove(&n);
                    if let Some(t) = self.cfg.tool.get(n) {
                        named.push((t.name.clone(), r));
                    }
                }
                let note = done_note("Restarted", &named);
                self.note(&note);
                self.rows();
                if !self.shown && named.iter().any(|(_, r)| r.is_err()) {
                    win::notify(&note);
                }
                self.look_for_running();
            }
            Msg::Failed(n, why) => {
                self.starting.remove(&n);
                self.note(&why);
                self.rows();
                if !self.shown {
                    win::notify(&why); // never takes the keyboard from whatever is in front by now
                }
            }
        }
        true
    }
}

/// Closes a tool and starts it again; one that could not start again is left as it is.
fn again(t: &config::Tool, log: &std::path::Path) -> Result<(), String> {
    if t.missing() {
        return Err(format!("{} was left running: {} is missing.", t.name, t.program().display()));
    }
    close::close(t)?;
    start::start(t, log)
}

/// "Closed Budget and Payback." plus why any other still runs.
fn done_note(did: &str, done: &[(String, Result<(), String>)]) -> String {
    let names: Vec<&str> = done.iter().filter(|(_, r)| r.is_ok()).map(|(n, _)| n.as_str()).collect();
    let mut out = match names.as_slice() {
        [] => String::new(),
        [one] => format!("{did} {one}."),
        [a, b] => format!("{did} {a} and {b}."),
        more => format!("{did} {} tools.", more.len()),
    };
    for why in done.iter().filter_map(|(_, r)| r.as_ref().err()) {
        out.push(' ');
        out.push_str(why);
    }
    out.trim().into()
}

fn percent(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = cli::run(&args) {
        std::process::exit(code);
    }
    let hidden = args.iter().any(|a| a == "--hidden");
    if win::wake_other() {
        return;
    }
    close::hear_ctrl_c();
    let dir = config::data_dir();
    let (cfg, wrong) = config::load(&dir);
    let events = EventLoopBuilder::<Msg>::with_user_event().build();
    let proxy = events.create_proxy();
    let window = WindowBuilder::new()
        .with_title("launch-deck")
        .with_inner_size(LogicalSize::new(WIDTH, HEIGHT))
        .with_decorations(false)
        .with_undecorated_shadow(false) // tao's shadow leaves a white edge; Windows 11 adds its own with the round corners
        .with_resizable(false)
        .with_always_on_top(true)
        .with_skip_taskbar(true)
        .with_visible(false)
        .with_focused(false) // started hidden, it must not take the keyboard
        .build(&events)
        .expect("a window");
    let mut web = wry::WebContext::new(Some(dir.join("webview")));
    let to_main = proxy.clone();
    let page = WebViewBuilder::new_with_web_context(&mut web)
        .with_background_color((0x17, 0x05, 0x08, 255))
        .with_focused(false)
        .with_html(include_str!("../assets/index.html"))
        .with_ipc_handler(move |r| {
            let _ = to_main.send_event(Msg::Page(r.body().clone()));
        })
        .with_navigation_handler(|u| u.starts_with("about:") || u.starts_with("data:"))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .build(&window)
        .expect("Windows' web view (WebView2)");

    let (mods, key) = config::parse_hotkey(&cfg.hotkey).unwrap_or((1, 0x20));
    let to_main = proxy.clone();
    win::listen(mods, key, move |s| {
        let _ = to_main.send_event(Msg::Signal(s));
    });

    let used = std::fs::read_to_string(dir.join("used.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let mut deck = Deck {
        items: items::merge(&cfg, vec![], vec![]),
        dir,
        cfg,
        used,
        running: HashSet::new(),
        starting: HashSet::new(),
        closing: HashSet::new(),
        restarting: HashSet::new(),
        outdated: HashSet::new(),
        today: vec![],
        newer: None,
        asked: None,
        all_today: false,
        query: String::new(),
        note: wrong.unwrap_or_default(),
        shown: false,
        loaded: None,
        icons: Icons::default(),
        window,
        page,
        proxy,
    };
    alert::watch(deck.dir.clone());
    deck.load();
    events.run(move |e, _, flow| {
        let _keep = &web;
        *flow = ControlFlow::Wait;
        let stay = match e {
            Event::NewEvents(StartCause::Init) => {
                if !hidden {
                    deck.show();
                }
                true
            }
            Event::UserEvent(m) => deck.handle(m),
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                deck.hide(); // Alt+F4 closes the window, not the program
                true
            }
            _ => true,
        };
        if !stay {
            win::drop_tray();
            *flow = ControlFlow::Exit;
        }
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_note_says_what_closed_and_what_did_not() {
        let ok = |n: &str| (n.to_string(), Ok(()));
        assert_eq!(super::done_note("Closed", &[ok("A")]), "Closed A.");
        assert_eq!(super::done_note("Closed", &[ok("A"), ok("B"), ok("C")]), "Closed 3 tools.");
        assert_eq!(
            super::done_note("Closed", &[ok("A"), ("B".into(), Err("B did not close.".into()))]),
            "Closed A. B did not close."
        );
    }

    #[test]
    fn typed_text_is_safe_in_an_address() {
        assert_eq!(super::percent("a b&c=é"), "a%20b%26c%3D%C3%A9");
    }
}
