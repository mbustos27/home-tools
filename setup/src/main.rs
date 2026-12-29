#![cfg_attr(not(test), windows_subsystem = "windows")]
//! Home Tools setup: installs, updates and removes the tools in its own window. The installed copy, home-tools-app.exe, opens tools
//! from the Start menu and uninstalls.
#[allow(dead_code)] // shared with home-tools, which uses the rest
#[path = "../../src/catalog.rs"]
mod catalog;
mod engine;
mod open;
mod shell;
mod update;
mod win;

use engine::{Choice, Pack, Places};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::windows::{IconExtWindows, WindowBuilderExtWindows, WindowExtWindows};
use tao::window::{Icon, Window, WindowBuilder};
use wry::{WebContext, WebViewBuilder};

const HELP: &str = "home-tools-setup.exe               install or update in a window
  --quiet                          no window; the exit code says how it went
  --dir FOLDER                     where the tools go
  --tools NAME,NAME                only these (budget-peek, shop-hub, ...)
  --profile NAME                   Launch Deck and one group: everyday, games, drives
  --no-start-menu  --desktop  --no-startup
  --no-updates                     do not look for a newer version once a day
  --try FOLDER                     keep everything inside FOLDER, to look around

home-tools-app.exe                 the installed copy
  open NAME                        open a tool
  page ADDRESS                     show the page of a running tool
  update                           look for a newer version now, and update to it
  update --check                   print the newer version, if there is one; asks GitHub once a day
  update --on | --off              the daily look
  uninstall [--quiet] [--tools ..] remove the tools; their data stays";

enum Msg {
    Page(String),
    Step(String),
    Show(Value),
    Opened(Result<(), String>),
    /// The new installer is downloaded.
    Fetched(PathBuf),
}

/// What the window is for.
enum Job {
    Setup(Option<Box<Pack>>, Choice),
    Uninstall,
    /// A tool that takes a while to open.
    Opening(String),
    /// A newer version. True: the download starts at once.
    Update(bool),
}

struct Args(Vec<String>);

impl Args {
    fn has(&self, name: &str) -> bool {
        self.0.iter().any(|a| a == name)
    }
    /// The tools named with --tools or --profile.
    fn tools(&self) -> Result<Option<Vec<String>>, String> {
        if let Some(p) = self.after("--profile") {
            return engine::profile(p).map(Some);
        }
        let Some(list) = self.after("--tools") else { return Ok(None) };
        let list: Vec<String> = list.split(',').map(|s| s.trim().to_string()).collect();
        list.iter().try_for_each(|t| open::find(t).map(|_| ()))?;
        Ok(Some(list))
    }
    fn after(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .position(|a| a == name)
            .and_then(|i| self.0.get(i + 1))
            .map(String::as_str)
    }
}

fn main() -> ExitCode {
    let args = Args(std::env::args().skip(1).collect());
    let quiet = args.has("--quiet");
    match run(&args, quiet) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            if !quiet {
                win::say(&e, true);
            }
            ExitCode::FAILURE
        }
    }
}

/// Clears what earlier runs left in the temporary folder because it was still in use then.
fn sweep() {
    let old = |e: &std::fs::DirEntry| {
        e.metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|a| a > Duration::from_secs(3600)))
    };
    for e in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten().filter(old) {
        let name = e.file_name().to_string_lossy().into_owned();
        let ours = |start: &str, end: &str| {
            name.strip_prefix(start)
                .and_then(|n| n.strip_suffix(end))
                .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        };
        if ours("home-tools-setup-", "") || ours("home-tools-update-", "") {
            let _ = std::fs::remove_dir_all(e.path());
        } else if ours("home-tools-removed-", ".exe") || ours("home-tools-open-", ".txt") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

fn run(args: &Args, quiet: bool) -> Result<(), String> {
    sweep();
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let here = me.parent().unwrap_or(Path::new(".")).to_path_buf();
    let first = args.0.first().map(String::as_str).unwrap_or("");
    if let Some(pid) = args.after("--after") {
        win::wait_for(pid.parse().unwrap_or(0));
    }
    let mut p = match args.after("--try") {
        Some(d) => Places::scratch(&std::path::absolute(d).map_err(|e| e.to_string())?),
        None => Places::real(),
    };
    match first {
        "help" | "--help" | "-h" => {
            println!("{HELP}");
            return Ok(());
        }
        // Started by an uninstall that could not remove its own program.
        "clean" => {
            if let [_, dir, pid] = &args.0[..] {
                engine::clean(Path::new(dir), pid.parse().unwrap_or(0));
            }
            return Ok(());
        }
        "pack" => {
            return match &args.0[..] {
                [_, zip, out] => engine::pack(&me, Path::new(zip), Path::new(out), None),
                [_, zip, out, tool] => engine::pack(&me, Path::new(zip), Path::new(out), Some(tool)),
                _ => Err("pack ZIP OUT [NAME]".into()),
            };
        }
        // Launch Deck started the tool already and asks for its page. `--beside`: a link in a tool's window that opens a second one.
        "page" => {
            let url = args.0.get(1).ok_or("page ADDRESS [NAME]")?;
            let Some((own, port)) = open::local(url) else {
                return Err(format!("{url}: not a page of a tool on this computer"));
            };
            if !win_can_open() {
                return win::open(url);
            }
            let beside = args.has("--beside");
            let given = args.0.get(2).filter(|n| !n.starts_with("--")).cloned();
            let known = open::whose(url);
            if !beside && known.as_ref().is_some_and(|k| k.2) && win::front_by_title(&known.as_ref().expect("checked").1) {
                return Ok(());
            }
            let id = known.as_ref().map_or(format!("port-{port}"), |k| k.0.clone());
            // A page of a part of a tool shows that tool's icon.
            let icon = |of: &str| Some(here.join("icons").join(format!("{of}.ico"))).filter(|i| i.is_file());
            let from = args.0.iter().skip_while(|a| *a != "--beside").nth(1);
            let icon = icon(&id).or_else(|| icon(from?)).unwrap_or_default();
            let name = given.or(known.map(|k| k.1));
            let to = url.clone();
            return shell::run(
                shell::Shown {
                    id: &if beside && url.trim_end_matches('/') != own.trim_end_matches('/') {
                        format!("{id}-more")
                    } else {
                        id
                    },
                    titled: beside || name.is_none(),
                    name: name.as_deref().unwrap_or("Home Tools"),
                    own,
                    go: Some(url),
                    icon,
                },
                move || Ok(open::Opened::Page(to)),
            );
        }
        "open" => return open_tool(args.0.get(1).map_or("", |s| s), &here),
        _ => {}
    }
    let pack = engine::payload(&me).map(Pack::read).transpose()?.map(Box::new);
    if pack.is_none() {
        if engine::record(&here).is_some() {
            p = Places::around(&here, p);
        }
        if engine::record(&p.dir).is_none() {
            return Err("This program shows the tools' windows. Run home-tools.exe start in this folder, or install Home Tools with home-tools-setup.exe.".into());
        }
        if first == "update" {
            if args.has("--on") || args.has("--off") {
                return update::turn(&p, args.has("--on"));
            }
            if args.has("--check") {
                if let Some(v) = update::daily(&p) {
                    println!("{v}");
                }
                return Ok(());
            }
            if win_can_open() {
                return window(Job::Update(args.has("--now")), p, me);
            }
            // Without a page to show, a question and the installer's own words.
            let Some(v) = update::ask(&p)? else {
                win::say("This is the newest version of Home Tools.", false);
                return Ok(());
            };
            if win::ask(&format!("Update Home Tools to {v}?")) {
                update::start(&update::fetch(&p, |_, _| {})?, &p)?;
            }
            return Ok(());
        }
        if quiet || first == "uninstall" && !win_can_open() {
            let had = engine::record(&p.dir).map(|r| r.choice.tools).unwrap_or_default();
            return engine::uninstall(&p, &args.tools()?.unwrap_or(had)).map(|_| ());
        }
        return window(Job::Uninstall, p, me);
    }
    if let Some(d) = args.after("--dir") {
        p.dir = std::path::absolute(d).map_err(|e| e.to_string())?;
    }
    let offers = pack.as_ref().map(|p| p.offers()).unwrap_or_default();
    let old = engine::record(&p.dir).map(|r| r.choice);
    let mut c = old.unwrap_or_else(Choice::all);
    c.tools.retain(|t| offers.contains(t));
    if offers.len() == 1 || c.tools.is_empty() {
        c.tools = offers.clone();
    }
    if let Some(t) = args.tools()? {
        c.tools = t;
        if let Some(other) = c.tools.iter().find(|t| !offers.contains(t)) {
            return Err(format!("{other} is not in this setup file."));
        }
    }
    c.menu &= !args.has("--no-start-menu");
    c.desktop |= args.has("--desktop");
    c.startup &= !args.has("--no-startup");
    if quiet || !win_can_open() {
        let ask = format!("Install {} tools in {}?", c.tools.len(), p.dir.display());
        if !quiet && !win::ask(&ask) {
            return Ok(());
        }
        let done = engine::install(&mut pack.expect("checked above"), &me, &p, &c, |_| {})?;
        if args.has("--no-updates") {
            update::turn(&p, false)?;
        }
        done.notes.iter().for_each(|n| eprintln!("{n}"));
        if !quiet {
            win::say("Home Tools is installed. The tools are in the Start menu.", false);
        }
        return Ok(());
    }
    AUTO.with(|a| a.set(args.has("--update") && engine::record(&p.dir).is_some()));
    window(Job::Setup(pack, c), p, me)
}

/// The window needs WebView2, which Windows 11 has and Windows 10 nearly always.
fn win_can_open() -> bool {
    wry::webview_version().is_ok()
}

/// A tool with a page gets our window. One with its own window is started, and a slow one gets a small window that says so.
fn open_tool(folder: &str, dir: &Path) -> Result<(), String> {
    let (name, l) = open::find(folder)?;
    let (tx, rx) = std::sync::mpsc::channel();
    let (n, d) = (name.clone(), dir.to_path_buf());
    let own_window = l.opens_itself == Some(true);
    // It runs already: its own window comes forward. Without one, for example after it was started with no window, ours shows its page.
    let up = l.port.is_some_and(open::up);
    if own_window && up && win::front_by_title(&name) {
        return Ok(());
    }
    let places = Places::around(dir, Places::real());
    if l.port.is_some() && (!own_window || up) {
        if win_can_open() {
            let icon = dir.join("icons").join(format!("{folder}.ico"));
            let own = open::page(folder)?;
            return shell::run(
                shell::Shown {
                    id: folder,
                    name: &name,
                    own,
                    go: None,
                    titled: false,
                    icon,
                },
                move || open::open(&n, &l, &d),
            );
        }
        return match open::open(&n, &l, &d)? {
            open::Opened::Page(url) => win::open(&url),
            open::Opened::Itself => Ok(()),
        };
    }
    // A second start of a tool with its own window: the tool brings its window forward itself.
    std::thread::spawn(move || tx.send(open::open(&n, &l, &d).map(|_| ())));
    if let Ok(r) = rx.recv_timeout(Duration::from_millis(1500)) {
        if r.is_ok() && folder != catalog::LAUNCHER {
            update::offer(&places);
        }
        return r;
    }
    if !win_can_open() {
        return rx.recv().map_err(|e| e.to_string())?;
    }
    OPENING.with(|o| *o.borrow_mut() = Some(rx));
    window(Job::Opening(name), places, dir.join(engine::APP))
}

// The installer was started by an update: it begins at once.
thread_local!(static AUTO: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
thread_local!(static OPENING: std::cell::RefCell<Option<std::sync::mpsc::Receiver<Result<(), String>>>> = const { std::cell::RefCell::new(None) });

fn start_state(job: &Job, p: &Places) -> Value {
    let names = |group: &str| match group {
        "everyday" => "Every day",
        "games" => "Games",
        _ => "Drives",
    };
    let old = engine::record(&p.dir);
    let had = old.as_ref().map(|r| r.choice.tools.clone()).unwrap_or_default();
    // The tools this window is about: those in the setup file, or the installed ones when removing.
    let (sizes, choice, offers) = match job {
        Job::Setup(Some(pack), c) => (pack.sizes(), c.clone(), pack.offers()),
        _ => (
            Default::default(),
            Choice {
                tools: had.clone(),
                ..Choice::all()
            },
            had,
        ),
    };
    let tools: Vec<Value> = catalog::load()
        .iter()
        .map(|t| json!({ "id": t.folder, "name": t.name, "about": t.about, "group": names(&t.group), "bytes": sizes.get(&t.folder), "offer": offers.contains(&t.folder), "on": choice.tools.contains(&t.folder) }))
        .collect();
    let mut state = json!({
        "screen": match job { Job::Setup(..) => "welcome", Job::Uninstall => "remove", Job::Opening(_) => "opening", Job::Update(_) => "update" },
        "auto": AUTO.with(|a| a.get()) || matches!(job, Job::Update(true)),
        "updates": !update::kept(p).off,
        "opening": if let Job::Opening(n) = job { n } else { "" },
        "version": engine::VERSION,
        "tools": tools,
        "base": sizes.get(""),
        "menu": choice.menu, "desktop": choice.desktop, "startup": choice.startup,
    });
    state
        .as_object_mut()
        .expect("made above")
        .extend(there(p, &offers).as_object().cloned().unwrap_or_default());
    state
}

/// What is in the install folder already. `old` is the version of the tools this window is about.
fn there(p: &Places, offers: &[String]) -> Value {
    let rec = engine::record(&p.dir);
    json!({
        "dir": p.dir,
        "old": rec.as_ref().and_then(|r| r.oldest(offers)),
        "retired": rec.as_ref().map(engine::retired).unwrap_or_default(),
        "installed": rec.map(|r| r.choice.tools),
        "otherStartup": engine::other_startup(p),
    })
}

struct App {
    window: Window,
    me: PathBuf,
    p: Places,
    pack: Option<Box<Pack>>,
    /// The tools in the setup file.
    offers: Vec<String>,
    proxy: EventLoopProxy<Msg>,
    /// Files are being moved: the window stays open.
    busy: bool,
    /// Started by an update: Launch Deck is closed for it without a question, and started again.
    auto: bool,
    deck_ran: bool,
}

fn window(job: Job, p: Places, me: PathBuf) -> Result<(), String> {
    let events = EventLoopBuilder::<Msg>::with_user_event().build();
    let proxy = events.create_proxy();
    let small = matches!(job, Job::Opening(_));
    let (w, h) = if small { (380.0, 230.0) } else { (780.0, 600.0) };
    let window = WindowBuilder::new()
        .with_title("Home Tools")
        .with_inner_size(LogicalSize::new(w, h))
        .with_decorations(false)
        .with_undecorated_shadow(true)
        .with_resizable(false)
        .with_visible(false)
        .with_window_icon(Icon::from_resource(1, None).ok())
        .build(&events)
        .map_err(|e| e.to_string())?;
    if let Some(m) = window.current_monitor() {
        let (s, o) = (m.size(), window.outer_size());
        let at = m.position();
        window.set_outer_position(tao::dpi::PhysicalPosition::new(
            at.x + (s.width.saturating_sub(o.width) / 2) as i32,
            at.y + (s.height.saturating_sub(o.height) / 2) as i32,
        ));
    }
    win::round_corners(window.hwnd());
    let dark = window.theme() == tao::window::Theme::Dark;
    let state = start_state(&job, &p);
    let scratch = std::env::temp_dir().join(format!("home-tools-setup-{}", std::process::id()));
    let mut web = WebContext::new(Some(scratch.clone()));
    let said = events.create_proxy();
    let html = include_str!("../assets/index.html").replace("<!--HOUSE-->", include_str!("../../docs/images/house.svg"));
    let page = WebViewBuilder::new_with_web_context(&mut web)
        .with_background_color(if dark { (0x17, 0x05, 0x08, 255) } else { (0xff, 0xf6, 0xf3, 255) })
        .with_html(html)
        .with_ipc_handler(move |r| {
            let _ = said.send_event(Msg::Page(r.body().clone()));
        })
        .with_navigation_handler(|u| u.starts_with("about:") || u.starts_with("data:"))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .build(&window)
        .map_err(|e| format!("The window did not open: {e}"))?;
    let pack = if let Job::Setup(pack, _) = job { pack } else { None };
    if let Some(rx) = OPENING.with(|o| o.borrow_mut().take()) {
        let px = proxy.clone();
        std::thread::spawn(move || px.send_event(Msg::Opened(rx.recv().unwrap_or(Ok(())))));
    }
    let offers = pack.as_ref().map(|p| p.offers()).unwrap_or_default();
    let mut app = App {
        offers,
        window,
        me,
        p,
        pack,
        proxy,
        busy: false,
        auto: AUTO.with(|a| a.get()),
        deck_ran: false,
    };
    let mut web = Some((page, web));
    events.run(move |e, _, flow| {
        *flow = ControlFlow::Wait;
        let show = |v: &Value| {
            if let Some((page, _)) = &web {
                let _ = page.evaluate_script(&format!("setup.show({v})"));
            }
        };
        let mut quit = None;
        match e {
            Event::UserEvent(Msg::Page(text)) => {
                let v: Value = serde_json::from_str(&text).unwrap_or_default();
                if v["do"] == "ready" {
                    show(&state);
                    app.window.set_visible(true);
                    app.window.set_focus();
                } else if let Some(v) = app.act(&v) {
                    if v["quit"] == true { quit = Some(0) } else { show(&v) }
                }
            }
            Event::UserEvent(Msg::Step(tool)) => show(&json!({ "step": tool })),
            Event::UserEvent(Msg::Show(v)) => {
                app.busy = false;
                show(&v);
                if std::mem::take(&mut app.deck_ran) {
                    let deck = app.p.dir.join(catalog::exe(catalog::LAUNCHER));
                    let _ = std::process::Command::new(deck).arg("--hidden").spawn();
                }
            }
            Event::UserEvent(Msg::Fetched(setup)) => match update::start(&setup, &app.p) {
                Ok(()) => quit = Some(0),
                Err(e) => show(&json!({ "screen": "failed", "why": e })),
            },
            Event::UserEvent(Msg::Opened(r)) => {
                if r.is_ok() {
                    update::offer(&app.p);
                }
                if let Err(e) = &r {
                    app.window.set_visible(false);
                    win::say(e, true);
                }
                quit = Some(r.is_err() as i32);
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } if !app.busy => quit = Some(0),
            _ => {}
        }
        if let Some(code) = quit {
            drop(web.take());
            let _ = std::fs::remove_dir_all(&scratch); // the browser part may still hold a file; the temporary folder is cleared by Windows
            *flow = ControlFlow::ExitWithCode(code);
        }
    })
}

impl App {
    /// One thing the page asked for, and what it shows next.
    fn act(&mut self, v: &Value) -> Option<Value> {
        let failed = |e: String| Some(json!({ "screen": "failed", "why": e }));
        match v["do"].as_str()? {
            "drag" => {
                let _ = self.window.drag_window();
            }
            "min" => self.window.set_minimized(true),
            "quit" if !self.busy => return Some(json!({ "quit": true })),
            "pick" => {
                self.p.dir = engine::settle(&win::pick_folder(self.window.hwnd(), &self.p.dir)?);
                return Some(there(&self.p, &self.offers));
            }
            "install" if !self.busy => {
                let c: Choice = match serde_json::from_value(v["choice"].clone()) {
                    Ok(c) => c,
                    Err(e) => return failed(e.to_string()),
                };
                self.deck_ran |= self.auto && engine::deck_runs(&self.p.dir);
                if let Some(ask) = self.ask_to_close(v, &self.offers) {
                    return Some(ask);
                }
                if let Some(on) = v["updates"].as_bool()
                    && on == update::kept(&self.p).off
                    && let Err(e) = update::turn(&self.p, on)
                {
                    return failed(e);
                }
                let mut pack = self.pack.take()?;
                self.busy = true;
                let ran = self.deck_ran;
                let (p, me, px, bytes) = (self.p.clone(), self.me.clone(), self.proxy.clone(), engine::payload(&self.me));
                self.pack = bytes.and_then(|b| Pack::read(b).ok()).map(Box::new); // for another try
                std::thread::spawn(move || {
                    let step = |t: &str| {
                        let _ = px.send_event(Msg::Step(t.into()));
                    };
                    let done = engine::install(&mut pack, &me, &p, &c, step);
                    let _ = px.send_event(Msg::Show(match done {
                        Ok(d) => json!({ "screen": "done", "deckKept": d.deck_kept, "deckRan": ran, "notes": d.notes }),
                        Err(e) => json!({ "screen": "failed", "why": e }),
                    }));
                });
            }
            "updates" => {
                if let Err(e) = update::turn(&self.p, v["on"] == true) {
                    return failed(e);
                }
            }
            "look" => {
                let (p, px) = (self.p.clone(), self.proxy.clone());
                std::thread::spawn(move || {
                    let _ = px.send_event(Msg::Show(match update::ask(&p) {
                        Ok(v) => json!({ "newest": v }),
                        Err(e) => json!({ "newest": null, "wrong": e }),
                    }));
                });
            }
            "fetch" => {
                let (p, px) = (self.p.clone(), self.proxy.clone());
                std::thread::spawn(move || {
                    let mut last = 0;
                    let said = px.clone();
                    let got = update::fetch(&p, |n, all| {
                        // A few hundred steps are enough for the bar.
                        if n - last > all / 300 || n == all {
                            last = n;
                            let _ = said.send_event(Msg::Show(json!({ "got": n, "all": all })));
                        }
                    });
                    let _ = px.send_event(match got {
                        Ok(f) => Msg::Fetched(f),
                        Err(e) => Msg::Show(json!({ "screen": "failed", "why": e })),
                    });
                });
            }
            "uninstall" if !self.busy => {
                let which: Vec<String> = serde_json::from_value(v["tools"].clone()).unwrap_or_default();
                if which.is_empty() {
                    return failed("No tool is chosen.".into());
                }
                if let Some(ask) = self.ask_to_close(v, &which) {
                    return Some(ask);
                }
                return match engine::uninstall(&self.p, &which) {
                    Ok(r) => Some(json!({ "screen": "removed", "left": r.left })),
                    Err(e) => failed(e),
                };
            }
            "open" => {
                let at = match v["what"].as_str()? {
                    "deck" => self.p.dir.join("launch-deck.exe"),
                    "menu" => self.p.menu.clone(),
                    _ => self.p.dir.clone(),
                };
                if let Some(tool) = v["tool"].as_str() {
                    let started = std::process::Command::new(self.p.dir.join(engine::APP))
                        .args(["open", tool])
                        .spawn();
                    return started.map_or_else(|e| failed(e.to_string()), |_| Some(json!({ "quit": true })));
                }
                if let Err(e) = win::open(&at.to_string_lossy()) {
                    return failed(e);
                }
                if v["what"] == "deck" {
                    return Some(json!({ "quit": true }));
                }
            }
            _ => {}
        }
        None
    }

    /// Asks first when tools run from the folder. With `close` in the message they are closed.
    fn ask_to_close(&self, v: &Value, which: &[String]) -> Option<Value> {
        if v["close"] == true
            && let Err(e) = engine::close_running(&self.p.dir, which)
        {
            return Some(json!({ "screen": "failed", "why": e }));
        }
        let mut names = engine::running_names(&self.p.dir, which);
        if self.auto && names.iter().all(|n| n == "Launch Deck") {
            engine::close_deck(&self.p.dir);
            names = engine::running_names(&self.p.dir, which);
        }
        (!names.is_empty()).then(|| json!({ "screen": "busy", "running": names, "then": v["do"] }))
    }
}
