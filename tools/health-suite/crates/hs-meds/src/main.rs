//! `hs-meds`: medications and reminders in a small window with a tray icon and Windows reminders.
//!
//! Two processes share the data file. The reminder process (tray icon, notifications, no window) stays running and uses
//! little memory; the window is its own process, started from the tray and gone when closed (a window keeps its graphics
//! driver loaded, a few hundred MB).
//!
//! Options (all optional):
//!   `--hidden`            start in the tray without opening the window (what "Start with Windows" uses)
//!   `--window`            the window process (the tray starts it)
//!   `--data DIR`          where the data file lives (default `%LOCALAPPDATA%\health-suite`)
//!   `--theme light|dark`  instead of following Windows
//!   `--screenshot PNG`    draw the window once, save it, exit. No tray, no reminders, no registry writes.
//!   `--demo`              with `--screenshot`: fill an empty data folder with sample medications first
//!   `--size WxH`          window size (default 460x640)
//!   `--screen NAME`       with `--screenshot`: today, history, settings or add
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use hs_meds::domain::{Kind, MedInfo, Schedule, add_secs};
use hs_meds::engine::{Action, Core, FakeNotifier, Notifier, parse_activation};
use hs_meds::shell::{self, toast::WinToasts, tray, tz};
use hs_meds::store::crypto::Dpapi;
use hs_meds::store::{Opened, Store};
use hs_meds::ui::{App, Live, Phase, Platform, Shared};
use jiff::Timestamp;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

fn usage(why: &str) -> ! {
    eprintln!(
        "{why}\nusage: hs-meds [--hidden] [--data DIR] [--theme light|dark] [--screenshot PNG [--demo] [--screen today|history|settings|add]] [--size WxH]\nFor the command line, use meds.exe (meds --help)."
    );
    std::process::exit(2);
}

/// The window process's link to Windows and to the reminder process.
struct Real {
    screenshot: bool,
}

impl Platform for Real {
    fn autostart(&self) -> bool {
        shell::autostart_on()
    }
    fn set_autostart(&self, on: bool) -> Result<(), String> {
        if self.screenshot {
            return Ok(());
        }
        shell::set_autostart(on)
    }
    fn open_notification_settings(&self) {
        shell::open_notification_settings();
    }
    fn backup_dir(&self) -> PathBuf {
        shell::backup_dir()
    }
    fn hide(&self) {
        // every write is already committed: closing is ending this process
        std::process::exit(0);
    }
    fn quit(&self) {
        tray::signal_quit();
        std::process::exit(0);
    }
    fn changed(&self) {
        if !self.screenshot {
            tray::signal_sync();
        }
    }
}

/// Sample medications for screenshots: placeholder names only.
fn demo(store: &Store, tz: &jiff::tz::TimeZone) {
    if !store.meds().map(|m| m.is_empty()).unwrap_or(false) {
        return;
    }
    let now = Timestamp::now();
    let t = |h, m| jiff::civil::time(h, m, 0, 0);
    let day_start = hs_meds::domain::local(tz, hs_meds::domain::local_date(tz, now), t(0, 0));
    let past = add_secs(day_start, -86_400);
    let a = store
        .add_med(
            &MedInfo {
                name: "Med A".into(),
                dose: "1 tablet".into(),
                schedule: Schedule::Times(vec![t(8, 0), t(20, 0)]),
                note: "With food".into(),
                supply: Some(hs_meds::domain::Supply { count: 60.0, at: Some(past) }),
                ..Default::default()
            },
            past,
        )
        .unwrap();
    let b = store
        .add_med(
            &MedInfo {
                name: "Med B".into(),
                dose: "2 capsules".into(),
                schedule: Schedule::Every { minutes: 480 },
                per_dose: Some(2.0),
                supply: Some(hs_meds::domain::Supply { count: 20.0, at: Some(past) }),
                ..Default::default()
            },
            past,
        )
        .unwrap();
    store
        .add_med(
            &MedInfo {
                name: "Med C".into(),
                dose: "5 ml".into(),
                schedule: Schedule::AsNeeded { min_gap_minutes: 240, max_per_24h: 4 },
                note: String::new(),
                ..Default::default()
            },
            past,
        )
        .unwrap();
    let morning = add_secs(day_start, 8 * 3600);
    if morning < now {
        store.log(a, Kind::Taken, add_secs(morning, 7 * 60), Some(morning), now).unwrap();
    }
    store.log(b, Kind::Taken, add_secs(now, -5 * 3600 - 20 * 60), None, now).unwrap();
}

struct Args {
    hidden: bool,
    window: bool,
    data: Option<PathBuf>,
    theme: Option<egui::Theme>,
    screenshot: Option<PathBuf>,
    seed: bool,
    size: Option<[f32; 2]>,
    screen: hs_meds::ui::Screen,
}

fn parse_args() -> Args {
    let mut args = std::env::args().skip(1);
    let mut a = Args { hidden: false, window: false, data: None, theme: None, screenshot: None, seed: false, size: None, screen: hs_meds::ui::Screen::Today };
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().unwrap_or_else(|| usage(&format!("{name} needs a value")));
        match arg.as_str() {
            "--hidden" => a.hidden = true,
            "--window" => a.window = true,
            "--data" => a.data = Some(PathBuf::from(value("--data"))),
            "--theme" => {
                a.theme = Some(match value("--theme").as_str() {
                    "light" => egui::Theme::Light,
                    "dark" => egui::Theme::Dark,
                    other => usage(&format!("--theme is light or dark, not {other:?}")),
                })
            }
            "--screenshot" => {
                let p = PathBuf::from(value("--screenshot"));
                if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
                    usage("--screenshot must name a .png file");
                }
                a.screenshot = Some(p);
            }
            "--demo" => a.seed = true,
            "--screen" => {
                a.screen = match value("--screen").as_str() {
                    "today" => hs_meds::ui::Screen::Today,
                    "history" => hs_meds::ui::Screen::History,
                    "settings" => hs_meds::ui::Screen::Settings,
                    "add" => hs_meds::ui::Screen::Edit(Box::default()),
                    other => usage(&format!("--screen is today, history, settings or add, not {other:?}")),
                }
            }
            "--size" => {
                let v = value("--size");
                a.size = Some(
                    v.split_once('x')
                        .and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?]))
                        .unwrap_or_else(|| usage("--size is WIDTHxHEIGHT, for example 460x640")),
                );
            }
            "-h" | "--help" => usage("Medications and reminders, kept on this PC."),
            other => usage(&format!("unknown option {other}")),
        }
    }
    if a.seed && a.screenshot.is_none() {
        usage("--demo is used only with --screenshot");
    }
    a
}

fn data_dir(a: &Args) -> PathBuf {
    a.data.clone().unwrap_or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default().join("health-suite"))
}

fn main() {
    let a = parse_args();
    if a.screenshot.is_some() || a.window {
        window(a);
    } else {
        reminders(a);
    }
}

/// The window process: the data, drawn. Closing it ends the process; reminders go on in the tray.
fn window(a: Args) {
    let shot = a.screenshot.is_some();
    let dir = data_dir(&a);
    let tzone = tz::local();
    // the window takes down a notification itself when a dose is logged here; it never shows one
    let notifier = move || -> Box<dyn Notifier> { if shot { Box::new(FakeNotifier::default()) } else { Box::new(WinToasts::new(mpsc::channel().0)) } };
    let path = dir.join("meds.db");
    let (phase, first_code) = match Store::open(&path, &Dpapi) {
        Ok(Opened::Ready { store, new_code }) => {
            if a.seed {
                demo(&store, &tzone);
            }
            match Core::new(store, tzone.clone()) {
                Ok(core) => (Phase::Ready(Arc::new(Mutex::new(Live { core, notifier: notifier() }))), new_code),
                Err(e) => (Phase::damaged(&path, &e), None),
            }
        }
        Ok(Opened::Locked(l)) => (Phase::Locked { locked: Some(l), code: String::new(), error: None }, None),
        Err(e) => (Phase::damaged(&path, &e), None),
    };
    // screenshots skip the one-time code screen so the picture shows the app
    let first_code = if shot { None } else { first_code };
    let on_ready: Option<Box<dyn FnOnce(Shared)>> = if shot {
        None
    } else {
        Some(Box::new(move |shared: Shared| {
            shared.lock().expect("state lock").notifier = notifier();
        }))
    };
    let icon = egui::IconData { rgba: shell::icon_rgba(64), width: 64, height: 64 };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Medication Reminders")
            .with_inner_size(a.size.unwrap_or([460.0, 640.0]))
            .with_min_inner_size([380.0, 480.0])
            .with_icon(Arc::new(icon)),
        ..Default::default()
    };
    let (theme, screen, shot_path) = (a.theme, a.screen, a.screenshot);
    let result = eframe::run_native(
        "Medications",
        options,
        Box::new(move |cc| {
            if let Some(t) = theme {
                cc.egui_ctx.set_theme(t);
            }
            let mut app = App::new(phase, first_code, Box::new(Real { screenshot: shot }), Box::new(Timestamp::now), on_ready);
            if shot {
                app.screen = screen;
            }
            app.screenshot = shot_path;
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = result {
        eprintln!("the window could not start: {e}");
        std::process::exit(1);
    }
}

/// Starts the window process, or brings it forward if it is open.
struct Opener {
    child: Mutex<Option<std::process::Child>>,
    args: Vec<String>,
}

impl Opener {
    fn open(&self) {
        let mut child = self.child.lock().expect("window lock");
        if let Some(c) = child.as_mut()
            && matches!(c.try_wait(), Ok(None))
        {
            // false while it is still starting: then it comes forward on its own
            tray::focus_process(c.id());
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        *child = std::process::Command::new(exe).arg("--window").args(&self.args).spawn().ok();
    }
}

/// The reminder process: tray icon and notifications, no window.
fn reminders(a: Args) {
    if !shell::first_instance() {
        // already running: that copy opens the window
        tray::signal_running_copy();
        return;
    }
    let dir = data_dir(&a);
    let mut pass = vec!["--data".to_string(), dir.display().to_string()];
    if let Some(t) = a.theme {
        pass.extend(["--theme".into(), if t == egui::Theme::Light { "light".into() } else { "dark".into() }]);
    }
    if let Some([w, h]) = a.size {
        pass.extend(["--size".into(), format!("{w}x{h}")]);
    }
    let opener = Arc::new(Opener { child: Mutex::new(None), args: pass });
    let control = Arc::new(tray::Control::default());
    let (tx, rx) = mpsc::channel::<String>();
    {
        let c = control.clone();
        let _ = control.quit.set(Box::new(move || {
            tray::remove(&c);
            std::process::exit(0);
        }));
        let o = opener.clone();
        let _ = control.open.set(Box::new(move || o.open()));
        let tx = Mutex::new(tx.clone());
        let _ = control.sync.set(Box::new(move || {
            let _ = tx.lock().expect("sync lock").send(SYNC.into());
        }));
    }
    tray::start(control.clone());
    let path = dir.join("meds.db");
    let core = open_core(&path);
    // the window opens at start unless asked not to, and always when the data needs the person (locked, or the code not yet saved)
    let needs_person = core.as_ref().is_none_or(|c| !c.settings.recovery_saved);
    if !a.hidden || needs_person {
        opener.open();
    }
    run_reminders(core, path, tx, rx, control, opener);
}

const SYNC: &str = "sync";

fn open_core(path: &Path) -> Option<Core> {
    match Store::open(path, &Dpapi) {
        Ok(Opened::Ready { store, .. }) => Core::new(store, tz::local()).ok(),
        // locked to another account, or damaged: the window asks what to do, then this process opens it on the next sync
        Ok(Opened::Locked(_)) | Err(_) => None,
    }
}

/// The reminder loop: every 5 seconds, at once on a notification button, and at once when the window wrote something.
fn run_reminders(
    mut core: Option<Core>,
    path: PathBuf,
    tx: mpsc::Sender<String>,
    rx: mpsc::Receiver<String>,
    control: Arc<tray::Control>,
    opener: Arc<Opener>,
) {
    hs_meds::shell::toast::init_thread();
    let mut notifier = WinToasts::new(tx);
    let mut last_tz = std::time::Instant::now();
    let mut last_copy: Option<std::time::Instant> = None;
    let mut tooltip = String::new();
    loop {
        let arg = rx.recv_timeout(Duration::from_secs(5)).ok();
        let now = Timestamp::now();
        if core.is_none() && arg.as_deref() == Some(SYNC) {
            core = open_core(&path);
        }
        let tip = match core.as_mut() {
            None => "Medications · reminders are off: open the window".to_string(),
            Some(core) => {
                if last_tz.elapsed() > Duration::from_secs(60) {
                    core.tz = tz::local();
                    last_tz = std::time::Instant::now();
                }
                if last_copy.is_none_or(|t| t.elapsed() > Duration::from_secs(600)) {
                    // tried again in ten minutes; the command line says why one was not made
                    let _ = core.store().keep_day_copy(&path, &core.tz, now);
                    last_copy = Some(std::time::Instant::now());
                }
                let _ = core.sync(&mut notifier);
                if let Some(a) = arg.as_deref().and_then(parse_activation) {
                    if matches!(a, Action::Open) {
                        opener.open();
                    }
                    core.apply(a, now, &mut notifier);
                }
                core.tick(now, &mut notifier);
                format!("Medications · {}", core.summary(now))
            }
        };
        if tip != tooltip {
            tooltip = tip.clone();
            *control.tooltip.lock().expect("tooltip lock") = tip;
            tray::refresh_tooltip(&control);
        }
    }
}
