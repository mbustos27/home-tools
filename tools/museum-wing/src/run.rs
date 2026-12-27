//! The Museum Wing: walk the catrin curator through a pixel-art museum of your games, books and PC.
//!
//!   museum-wing                     open the museum (F11 full screen)
//!   museum-wing --fullscreen
//!   museum-wing plaques [--zim F]   refresh plaque text from the offline Wikipedia
//!   museum-wing --shot out.png [--goto gba] [--col 3] [--row 1]
//!               [--open game|wing|map|read] [--topic "Game Boy"] [--hold 5]
//!                                   capture the real window once and exit (nothing starts)
//!
//! Sources (all read-only; each has a --flag, or a line in %APPDATA%\museum-wing\settings.txt, to point elsewhere):
//!   --pc       %USERPROFILE%\ES-DE                 games you can play here
//!   --handheld     %USERPROFILE%\ES-DE-card\ES-DE      games on the handheld
//!   --library  C:\library                          the offline library
//!   --shelves  %APPDATA%\museum-wing\starter.csv   the library's shelf list
//!   --hardware %APPDATA%\buy-check\personal\hardware.toml
//!   --devices  %USERPROFILE%\.jbod-suite\DEVICES.md
//!   --inventory %USERPROFILE%\.jbod-suite\inventory.json (DEVICES.md if missing)
//!   --gamenight %APPDATA%\GameNight                 the Tonight board

use crate::app;
use crate::app::gfx::{Art, Font};
use crate::app::input::{Input, Pad};
use crate::app::{Museum, Overlay};
use macroquad::prelude::*;
use museum_wing::catalog::{self, Home, HomeDir};
use museum_wing::covers::Loader;
use museum_wing::exhibits::{self, Wing};
use museum_wing::layout::{self, SCREEN_H, SCREEN_W};
use museum_wing::{library, machines, nights, plaques, reader, tonight};
use std::collections::HashMap;
use std::path::{PathBuf};

fn window_conf() -> Conf {
    Conf { window_title: "The Museum Wing".into(), window_width: 1440, window_height: 810, high_dpi: false, window_resizable: true, ..Default::default() }
}

struct Opts {
    flags: HashMap<String, String>,
    fullscreen: bool,
}

impl Opts {
    fn parse(args: &[String]) -> Opts {
        let mut flags = settings();
        let mut fullscreen = false;
        let mut i = 0;
        while i < args.len() {
            if args[i] == "--fullscreen" {
                fullscreen = true;
            } else if let Some(k) = args[i].strip_prefix("--")
                && let Some(v) = args.get(i + 1)
            {
                flags.insert(k.to_string(), v.clone());
                i += 1;
            }
            i += 1;
        }
        Opts { flags, fullscreen }
    }
    fn get(&self, k: &str) -> Option<&str> {
        self.flags.get(k).map(String::as_str)
    }
    fn path(&self, k: &str, default: PathBuf) -> PathBuf {
        self.get(k).map(PathBuf::from).unwrap_or(default)
    }
    fn num(&self, k: &str) -> Option<usize> {
        self.get(k).and_then(|v| v.parse().ok())
    }
}

/// Folders kept between runs: `name = path` lines in `%APPDATA%\museum-wing\settings.txt`, the same names as the flags. A flag wins.
fn settings() -> HashMap<String, String> {
    let text = std::fs::read_to_string(plaques::cache_path().with_file_name("settings.txt")).unwrap_or_default();
    parse_settings(&text)
}

fn parse_settings(text: &str) -> HashMap<String, String> {
    const NAMES: [&str; 8] = ["pc", "handheld", "library", "shelves", "hardware", "inventory", "devices", "gamenight"];
    text.trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_lowercase(), v.trim().trim_matches('"').to_string()))
        .filter(|(k, v)| NAMES.contains(&k.as_str()) && !v.is_empty())
        .collect()
}

fn env_path(var: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).unwrap_or_default()
}

fn plaques_command(args: &[String]) {
    let root = settings().get("library").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\library"));
    let zim = match args.iter().position(|a| a == "--zim").and_then(|i| args.get(i + 1)) {
        Some(p) => Some(PathBuf::from(p)),
        None => plaques::find_wikipedia_zim(&root),
    };
    let Some(zim) = zim else {
        eprintln!("No English Wikipedia ZIM found under {}. Or pass --zim <file>.", root.display());
        std::process::exit(4);
    };
    match plaques::extract(&zim) {
        Ok((found, missing)) => {
            let path = plaques::cache_path();
            let mut all = plaques::read_cache(&path);
            all.extend(found.clone());
            if let Err(e) = plaques::write_cache(&path, &all) {
                eprintln!("Could not save {}: {e}", path.display());
                std::process::exit(1);
            }
            println!("Plaques: {} from {}, saved to {}", found.len(), zim.display(), path.display());
            if !missing.is_empty() {
                println!("Kept the museum's own notes for: {}", missing.join(", "));
            }
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(4);
        }
    }
}

/// Every wing, in visiting order: the game wings by year, then the library, the machines
/// and the nights.
fn build_wings(o: &Opts, live: &std::sync::mpsc::Receiver<Vec<(String, String)>>) -> (Vec<Wing>, Option<PathBuf>, library::Library, app::TonightSrc) {
    let profile = env_path("USERPROFILE");
    let appdata = env_path("APPDATA");
    let mut homes = Vec::new();
    let pc = o.path("pc", profile.join("ES-DE"));
    if pc.join("gamelists").is_dir() {
        homes.push(HomeDir { kind: Home::Pc, dir: pc.clone() });
    }
    let handheld = o.path("handheld", profile.join("ES-DE-card").join("ES-DE"));
    if handheld.join("gamelists").is_dir() {
        homes.push(HomeDir { kind: Home::Handheld, dir: handheld });
    }
    let pc_home = homes.iter().find(|h| h.kind == Home::Pc).map(|h| h.dir.clone());
    let mut cwings = catalog::load(&homes);
    let cache = plaques::read_cache(&plaques::cache_path());
    for w in &mut cwings {
        if let Some(t) = cache.get(w.console.id) {
            w.plaque = t.clone();
            w.plaque_source = "Offline Wikipedia".into();
        }
    }
    let mut wings: Vec<Wing> = cwings.into_iter().map(|w| exhibits::game_wing(w.console, w)).collect();
    let lib = library::load(&o.path("library", PathBuf::from(r"C:\library")), Some(&o.path("shelves", appdata.join(r"museum-wing\starter.csv"))), &library::cache_path());
    wings.push(exhibits::library_wing(&lib));
    // Windows' answer has had the whole game and library load to arrive; wait a little more
    // at most, then go without it.
    let live = live.recv_timeout(std::time::Duration::from_secs(3)).unwrap_or_default();
    let (parts, health) = machines::load(
        &o.path("hardware", appdata.join(r"buy-check\personal\hardware.toml")),
        &o.path("inventory", profile.join(r".jbod-suite\inventory.json")),
        &o.path("devices", profile.join(r".jbod-suite\DEVICES.md")),
        &live,
    );
    if let Some(w) = exhibits::machines_wing(parts, health) {
        wings.push(w);
    }
    // The Tonight board reads Game Night's own state, its play log and the handheld list.
    let gn = o.path("gamenight", appdata.join("GameNight"));
    let up_next_file = tonight::up_next_path();
    let src = app::TonightSrc {
        state: std::fs::read_to_string(gn.join("state.json")).unwrap_or_default(),
        config: std::fs::read_to_string(gn.join("config.json")).unwrap_or_default(),
        nights: nights::load(&gn.join("sessions.json")),
        up_next: tonight::load_up_next(&up_next_file),
        up_next_file,
    };
    (wings, pc_home, lib, src)
}

fn place_for_picture(m: &mut Museum, o: &Opts, worker: &reader::Worker) {
    if let Some(id) = o.get("goto")
        && let Some(i) = m.wings.iter().position(|w| w.id == id)
    {
        m.jump_to_wing(i);
        if let Some(c) = o.num("col") {
            let c = c.min(m.lay[i].columns.saturating_sub(1));
            m.x = m.lay[i].column_center(c);
            m.row = o.num("row").unwrap_or(0);
            if o.get("open") == Some("game")
                && let Some(g) = m.lay[i].game_at(c, m.row)
            {
                m.overlay = Overlay::Card { wing: i, item: g, scroll: 0, confirm: false, msg: None };
            }
        }
        if o.get("open") == Some("wing") {
            m.overlay = Overlay::WingCard { wing: i };
        }
    }
    match o.get("open") {
        Some("map") => m.overlay = Overlay::Map { sel: 0, letter: None },
        Some("tonight") => m.overlay = Overlay::Tonight { sel: 0 },
        Some("find") => {
            let mut v = museum_wing::nav::FindView::new(m.wikipedia.is_some());
            let typed = museum_wing::nav::Input { typed: o.get("query").unwrap_or("zelda").chars().collect(), ..Default::default() };
            v.input(&typed, &m.titles);
            m.overlay = Overlay::Find(Box::new(v));
        }
        Some("read") => m.read_topic(o.get("topic").unwrap_or("Game Boy").to_string(), worker),
        _ => {}
    }
    m.fade = 0.0;
}

/// Opens the museum with these arguments (without the program's own name) and returns when it is closed.
pub fn run(args: Vec<String>) {
    macroquad::Window::from_config(window_conf(), museum(args));
}

async fn museum(args: Vec<String>) {
    if args.first().map(String::as_str) == Some("plaques") {
        plaques_command(&args[1..]);
        return;
    }
    let o = Opts::parse(&args);
    let mut fullscreen = o.fullscreen;
    if fullscreen {
        set_fullscreen(true);
    }
    let shot = o.get("shot").map(PathBuf::from);
    let picture = shot.is_some();
    // Windows' live disk health takes a moment (PowerShell); ask now, use it after the
    // games and library are loaded.
    let (htx, hrx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = htx.send(machines::windows_health());
    });
    // One frame first, so the window never sits blank while the museum loads.
    clear_background(Color::from_rgba(14, 8, 16, 255));
    draw_text("Opening the museum...", 40.0, 60.0, 32.0, Color::from_rgba(242, 196, 64, 255));
    next_frame().await;
    let (wings, pc_home, lib, src) = build_wings(&o, &hrx);
    let mut m = Museum::new(wings, pc_home, lib, !picture, src);
    let mut a = Art::new(&m.wings);
    let f = Font::new();
    let loader = Loader::new(3);
    let worker = reader::Worker::start();
    let mut pad = Pad::new();
    let where_file = app::state_path();
    if picture {
        place_for_picture(&mut m, &o, &worker);
    } else {
        app::load_position(&mut m, &where_file);
    }
    let hold: f64 = o.get("hold").and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let wait = o.num("wait").unwrap_or(150) as u32;

    let rt = render_target(SCREEN_W as u32, SCREEN_H as u32);
    rt.texture.set_filter(FilterMode::Nearest);
    let mut cam_rect = Camera2D::from_display_rect(Rect::new(0.0, 0.0, SCREEN_W, SCREEN_H));
    cam_rect.render_target = Some(rt.clone());

    let mut frames = 0u32;
    let mut last_save = 0.0f64;
    loop {
        let dt = get_frame_time().min(0.05);
        let t = get_time();
        // Letter keys type (instead of walking or pressing buttons) in either search box.
        let typing = matches!(&m.overlay, Overlay::Reader(v) if v.search.is_some()) || matches!(&m.overlay, Overlay::Find(_));
        let inp = if picture { Input::default() } else { pad.read(typing, t) };
        if is_key_pressed(KeyCode::F11) {
            fullscreen = !fullscreen;
            set_fullscreen(fullscreen);
        }
        m.update(&inp, dt, &worker);
        if m.quit {
            app::save_position(&m, &where_file);
            return;
        }
        let cam = layout::camera_x(m.x, m.world_w);
        m.request_covers(&loader, cam);
        m.receive_covers(&loader);

        set_camera(&cam_rect);
        clear_background(Color::from_rgba(14, 8, 16, 255));
        app::world::draw_world(&m, &mut a, &f, cam, t);
        app::world::draw_selection(&m, cam, t);
        app::world::draw_curator(&m, &a, cam, t);
        app::world::draw_greeting(&m, &f, cam, t);
        app::world::draw_petals(&mut m, dt, t);
        app::ui::draw_hud(&m, &f);
        app::ui::draw_overlay(&mut m, &mut a, &f, t);
        if m.fade > 0.0 {
            draw_rectangle(0.0, 0.0, SCREEN_W, SCREEN_H, Color::new(0.05, 0.02, 0.06, m.fade));
        }

        set_default_camera();
        clear_background(BLACK);
        let scale = (screen_width() / SCREEN_W).min(screen_height() / SCREEN_H);
        let scale = if scale >= 1.0 { scale.floor() } else { scale };
        let (w, h) = (SCREEN_W * scale, SCREEN_H * scale);
        // Render targets come back bottom-up in OpenGL, so the picture is flipped when it
        // is drawn to the window. Picture mode reads the real window, so it shows exactly
        // this (checked against a screen grab taken from outside the program).
        draw_texture_ex(&rt.texture, ((screen_width() - w) / 2.0).round(), ((screen_height() - h) / 2.0).round(), WHITE, DrawTextureParams { dest_size: Some(vec2(w, h)), flip_y: true, ..Default::default() });

        if !picture && t - last_save > 5.0 {
            app::save_position(&m, &where_file);
            last_save = t;
        }
        frames += 1;
        if let Some(path) = &shot {
            let settled = m.pending() == 0 && !m.reader_busy() && frames > 30;
            if (frames >= wait || settled) && t >= hold && frames > 20 {
                get_screen_data().export_png(&path.to_string_lossy());
                println!("Saved {}", path.display());
                return;
            }
        }
        next_frame().await;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn settings_name_folders_and_ignore_the_rest() {
        let s = super::parse_settings("\u{feff}Library = D:\\library\r\n# note\nhandheld=\"E:\\ES-DE\"\nshot = x.png\npc =\n");
        assert_eq!(s.len(), 2, "{s:?}");
        assert_eq!((s["library"].as_str(), s["handheld"].as_str()), ("D:\\library", "E:\\ES-DE"));
    }
}
