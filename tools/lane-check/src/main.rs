//! lane-check: a small local companion for two games, League of Legends
//! and Deadlock.

mod ask;
mod autostart;
mod deadlock;
mod games;
mod images;
mod lcu;
mod scout;
mod server;
mod state;
mod statics;
mod tray;

use serde::Deserialize;
use std::path::PathBuf;
use std::process::ExitCode;

pub const DEFAULT_PORT: u16 = 8790;

#[derive(Deserialize, Default, Debug, PartialEq)]
pub struct Config {
    /// Port of the local window. Default 8790.
    pub port: Option<u16>,
    /// The League of Legends install folder. Default: found from Riot's own record.
    pub league_dir: Option<String>,
    /// League: put the recommended rune page in the client by itself. Default true.
    pub auto_apply: Option<bool>,
    /// Open the window when a game starts: the League client or Deadlock.
    /// Default true.
    pub open_with_game: Option<bool>,
    /// The earlier name of `open_with_game`, still read. When both are
    /// set, `open_with_game` decides.
    pub open_with_client: Option<bool>,
    /// Show the page in a window of its own instead of a browser tab. Default true.
    pub own_window: Option<bool>,
    /// Show an icon in the notification area while lane-check runs. Default true.
    pub tray: Option<bool>,
}

impl Config {
    /// Whether the window opens by itself when a game starts, under either
    /// name of the setting. `None`: not set, which means yes.
    pub fn open_with_game(&self) -> Option<bool> {
        self.open_with_game.or(self.open_with_client)
    }
}

pub fn parse_config(text: &str) -> Result<Config, String> {
    toml::from_str(text).map_err(|e| format!("config.toml: {e}"))
}

/// Tool data lives in the user's home folder, in `.lane-check`.
fn data_dir() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("LANE_CHECK_HOME") {
        return Ok(PathBuf::from(dir));
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).ok_or("cannot find the home folder")?;
    let home = PathBuf::from(home);
    let dir = home.join(".lane-check");
    // Carry over the folder from the tool's earlier name, once.
    let old = home.join(".lol-check");
    if !dir.exists() && old.is_dir() {
        let _ = std::fs::rename(&old, &dir);
    }
    Ok(dir)
}

fn load_config(dir: &std::path::Path) -> Result<Config, String> {
    match std::fs::read_to_string(dir.join("config.toml")) {
        Ok(text) => parse_config(&text),
        Err(_) => Ok(Config::default()),
    }
}

const HELP: &str = "lane-check: a small local companion for League of Legends and Deadlock

  League of Legends   rune pages and summoner spells in champion select,
                      scouting of both teams in game, player lookup
  Deadlock            hero tier list, hero pages, your profile, player search

  lane-check                           same as ui, with no console window (double-click)
  lane-check ui [--no-open]            run the window at http://127.0.0.1:8790 and open it;
                                      it opens again when the League client or Deadlock starts.
                                      --no-open: do not open it at start.
                                      While it runs, an icon sits in the notification area:
                                      click it for the window, right-click it to quit
  lane-check status                   say whether the League client is running (and the game
                                      phase) and whether Deadlock is installed and running
  lane-check deadlock WHAT [NAME=VALUE]
                                      the Deadlock side as JSON: heroes, items, hero id=N, me,
                                      search q=NAME, player id=N, match id=N; rank=all|low|mid|high
                                      with heroes, items and hero
  lane-check league WHAT [NAME=VALUE]
                                      the League side as JSON, while the window's program runs:
                                      state, scout, lookup id=NAME#TAG, match id=N,
                                      runes/apply index=N champion=NAME
  lane-check autostart on|off|status   start lane-check when you sign in to this computer
  lane-check help                      this text

Settings (optional): config.toml in the .lane-check folder of your home folder
  port = 8790
  league_dir = \"<League of Legends install folder>\"
  auto_apply = true         League: put the recommended rune page in the client by itself
  open_with_game = true     open the window when the League client or Deadlock starts
                            (the earlier name, open_with_client, still works)
  own_window = true         a window of its own (false: a tab in your browser)
  tray = true               the icon in the notification area (false: no icon)";

static OWN_WINDOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Browsers already on the computer that can show a page in a window of
/// its own (no tabs, no address bar). Nothing is bundled with lane-check.
pub fn app_browsers(env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for tail in ["Microsoft/Edge/Application/msedge.exe", "Google/Chrome/Application/chrome.exe"] {
        for var in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
            if let Some(base) = env(var).filter(|b| !b.is_empty()) {
                found.push(PathBuf::from(base).join(tail));
            }
        }
    }
    found
}

/// `CREATE_NO_WINDOW`: a console program started with this flag gets no
/// console window. lane-check often runs without a console of its own
/// (double-click, sign-in start), and a console program it starts would
/// otherwise flash a black window of its own.
pub const NO_WINDOW: u32 = 0x0800_0000;

/// The program and arguments that open `url` in the default browser.
///
/// rundll32 with Windows' own address opener, taken from the Windows
/// system folder and not from the search path. It is a windowed program,
/// so there is no console to flash, and no shell is involved: the address
/// is one argument and nothing in it is read as a command. (`explorer
/// <address>` would also work, but starts a whole extra Explorer process
/// each time and always reports failure.)
pub fn default_browser_command(url: &str, system_root: Option<&std::ffi::OsStr>) -> (PathBuf, [String; 2]) {
    let program = match system_root {
        Some(root) => PathBuf::from(root).join("System32").join("rundll32.exe"),
        None => PathBuf::from("rundll32.exe"),
    };
    (program, ["url.dll,FileProtocolHandler".to_string(), url.to_string()])
}

/// An address that means the same to every program that might read it:
/// http or https, then letters, digits and `. : / - _` only. No spaces,
/// quotes or shell characters.
pub fn plain_address(url: &str) -> bool {
    let rest = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://"));
    rest.is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'/' | b'-' | b'_')))
}

/// Opens the page: in a window of its own when a suitable browser is
/// installed and the setting allows it, else as a tab in the default
/// browser. Nothing started here shows a console window.
pub fn open_in_browser(url: &str) {
    // Only ever this window's own address; anything else is not opened.
    if !plain_address(url) {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        if OWN_WINDOW.load(std::sync::atomic::Ordering::Relaxed) {
            // In Home Tools, the window every tool there has. It comes forward by itself when it is already there.
            let shared = std::env::current_exe().ok().map(|me| me.with_file_name("home-tools-app.exe")).filter(|p| p.is_file());
            if shared.is_some_and(|p| Command::new(p).args(["page", url, "Lane Check"]).spawn().is_ok()) {
                return;
            }
        }
        // One window, ever: when ours is already there it comes forward
        // and nothing new is opened.
        if show_own_window() {
            return;
        }
        if OWN_WINDOW.load(std::sync::atomic::Ordering::Relaxed) {
            for exe in app_browsers(&|key| std::env::var(key).ok()) {
                // A browser is a windowed program: no console comes with it.
                if exe.is_file() && Command::new(&exe).arg(format!("--app={url}")).arg("--window-size=1040,880").spawn().is_ok() {
                    return;
                }
            }
        }
        let (program, args) = default_browser_command(url, std::env::var_os("SystemRoot").as_deref());
        if Command::new(program).args(args).creation_flags(NO_WINDOW).spawn().is_ok() {
            return;
        }
        // Last resort, through the command interpreter, kept out of sight.
        let _ = Command::new("cmd").args(["/C", "start", "", url]).creation_flags(NO_WINDOW).spawn();
    }
}

/// The title the page gives its window, and the window class of the
/// browsers that can show it as a window of its own.
const WINDOW_TITLE: &str = "Lane Check";
const WINDOW_CLASS: &str = "Chrome_WidgetWin_1";

/// A text as Windows wants it: 16-bit units with a zero at the end.
fn wide_text(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Brings the window that already shows the page to the front. False when
/// there is none. Windows are found by class and title only; nothing of
/// another program is opened or read.
#[cfg(windows)]
fn show_own_window() -> bool {
    extern "system" {
        fn FindWindowW(class: *const u16, title: *const u16) -> isize;
        fn IsIconic(hwnd: isize) -> i32;
        fn ShowWindow(hwnd: isize, command: i32) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
    }
    const SW_RESTORE: i32 = 9;
    let (class, title) = (wide_text(WINDOW_CLASS), wide_text(WINDOW_TITLE));
    // SAFETY: both texts live through the call and end in a zero; the
    // other calls take only the window handle that came back.
    unsafe {
        let hwnd = FindWindowW(class.as_ptr(), title.as_ptr());
        if hwnd == 0 {
            return false;
        }
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        // May only flash the taskbar button when another program has the
        // keyboard: that is still the one window, not a second.
        SetForegroundWindow(hwnd);
        true
    }
}

/// Started by double-click: the console window is not wanted.
fn hide_console() {
    #[cfg(windows)]
    {
        extern "system" {
            fn FreeConsole() -> i32;
        }
        // SAFETY: FreeConsole takes no arguments and only detaches this
        // process from its console.
        unsafe {
            FreeConsole();
        }
    }
}

/// True when a copy of lane-check already answers on the port.
fn already_running(port: u16) -> bool {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_millis(500)).is_ok()
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = data_dir()?;
    let config = load_config(&dir)?;
    let port = config.port.unwrap_or(DEFAULT_PORT);
    match args.first().map(String::as_str) {
        None | Some("ui") => {
            OWN_WINDOW.store(config.own_window != Some(false), std::sync::atomic::Ordering::Relaxed);
            let url = format!("http://127.0.0.1:{port}/");
            let open = !args.iter().any(|a| a == "--no-open");
            if already_running(port) {
                // A second start just shows the window of the copy that runs.
                if open {
                    open_in_browser(&url);
                }
                return Ok(());
            }
            if args.is_empty() {
                hide_console();
            } else {
                println!("lane-check window: {url}  (Ctrl+C, the page's Quit button or the notification area icon to stop)");
            }
            if open {
                open_in_browser(&url);
            }
            server::serve(&config, port, dir.join("cache"), true)
        }
        Some(side @ ("deadlock" | "league")) => {
            let rest = &args[1..];
            let answer = if side == "league" { ask::league(rest, port)? } else { ask::deadlock(rest, &dir.join("cache"))? };
            println!("{}", serde_json::to_string_pretty(&answer).map_err(|e| e.to_string())?);
            Ok(())
        }
        Some("autostart") => {
            println!("{}", autostart::run(args.get(1).map(String::as_str))?);
            Ok(())
        }
        Some("status") => {
            // A lockfile left behind by a client that is gone is no client.
            let lock = lcu::find_lock(config.league_dir.as_deref()).filter(|_| !games::league_lock_left_behind(config.league_dir.as_deref()));
            let client = lock.as_ref().map(lcu::HttpLcu::new);
            let state = state::build_state(client.as_ref().map(|c| c as &dyn lcu::Lcu), &|| Err("not loaded for status".to_string()), &|_| None);
            let text = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();
            match text(&state["client"]).as_str() {
                "closed" => println!("League of Legends: client not running"),
                "starting" => println!("League of Legends: client starting"),
                _ => println!("League of Legends: client connected, phase {}, summoner {}#{}", text(&state["phase"]), text(&state["summoner"]["name"]), text(&state["summoner"]["tag"])),
            }
            println!("{}", games::deadlock().status_line());
            Ok(())
        }
        Some("help") | Some("--help") | Some("-h") => {
            println!("{HELP}");
            Ok(())
        }
        Some(other) => Err(format!("unknown command {other:?}. Try: lane-check help")),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("lane-check: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_browsers_come_from_the_environment_only() {
        let env = |key: &str| match key {
            "ProgramFiles" => Some("base".to_string()),
            "LOCALAPPDATA" => Some(String::new()),
            _ => None,
        };
        let found = app_browsers(&env);
        assert_eq!(found, vec![PathBuf::from("base").join("Microsoft/Edge/Application/msedge.exe"), PathBuf::from("base").join("Google/Chrome/Application/chrome.exe")]);
        assert!(app_browsers(&|_| None).is_empty());
    }

    #[test]
    fn the_default_browser_is_opened_without_a_shell_and_with_the_address_as_one_argument() {
        let url = "http://127.0.0.1:8790/";
        let (program, args) = default_browser_command(url, Some(std::ffi::OsStr::new("root")));
        assert_eq!(program, PathBuf::from("root").join("System32").join("rundll32.exe"));
        assert_eq!(args, ["url.dll,FileProtocolHandler".to_string(), url.to_string()]);
        // Never the command interpreter, and never a bare name when the system folder is known.
        assert!(!program.to_string_lossy().to_ascii_lowercase().contains("cmd"));
        assert_eq!(default_browser_command(url, None).0, PathBuf::from("rundll32.exe"));
        assert_eq!(NO_WINDOW, 0x0800_0000);
    }

    #[test]
    fn only_a_plain_address_is_ever_opened() {
        for good in ["http://127.0.0.1:8790/", "http://localhost:8791/", "https://example.com/a-b_c/d.html"] {
            assert!(plain_address(good), "{good}");
        }
        for bad in ["", "http://", "127.0.0.1:8790", "file:///c:/x", "http://a/ b", "http://a/&calc", "http://a/\"x", "http://a/?q=1", "http://a/%20", "http://a/|b", "http://a/^b", "javascript:1"] {
            assert!(!plain_address(bad), "{bad}");
        }
    }

    #[test]
    fn config_parses_and_defaults() {
        assert_eq!(parse_config("").unwrap(), Config::default());
        let c = parse_config("port = 9000\nleague_dir = 'some/dir'").unwrap();
        assert_eq!(c.port, Some(9000));
        assert_eq!(c.league_dir.as_deref(), Some("some/dir"));
        assert_eq!((c.auto_apply, c.open_with_client), (None, None));
        let c = parse_config("auto_apply = false\nopen_with_client = false").unwrap();
        assert_eq!((c.auto_apply, c.open_with_client), (Some(false), Some(false)));
        let c = parse_config("auto_apply = true\nopen_with_client = true").unwrap();
        assert_eq!((c.auto_apply, c.open_with_client), (Some(true), Some(true)));
        assert!(parse_config("port = \"x\"").is_err());
        assert!(parse_config("auto_apply = \"yes\"").is_err());
        // The notification area icon: on unless the file says no.
        assert_eq!(parse_config("").unwrap().tray, None);
        assert_eq!(parse_config("tray = false").unwrap().tray, Some(false));
        assert_eq!(parse_config("tray = true").unwrap().tray, Some(true));
        assert!(parse_config("tray = \"no\"").is_err());
    }

    #[test]
    fn the_window_setting_is_read_under_both_names() {
        // Not set: None, which means the window opens.
        assert_eq!(parse_config("").unwrap().open_with_game(), None);
        for value in [true, false] {
            assert_eq!(parse_config(&format!("open_with_game = {value}")).unwrap().open_with_game(), Some(value));
            assert_eq!(parse_config(&format!("open_with_client = {value}")).unwrap().open_with_game(), Some(value));
            // Both set: the newer name decides.
            let both = parse_config(&format!("open_with_game = {value}\nopen_with_client = {}", !value)).unwrap();
            assert_eq!(both.open_with_game(), Some(value));
        }
        assert!(parse_config("open_with_game = \"yes\"").is_err());
    }

    #[test]
    fn help_describes_both_games_and_the_documented_setting() {
        for needed in ["League of Legends and Deadlock", "rune pages", "summoner spells", "scouting", "player lookup", "tier list", "hero pages", "profile", "player search", "open_with_game = true", "League client or Deadlock starts", "tray = true", "notification area"] {
            assert!(HELP.contains(needed), "{needed}");
        }
    }

    #[test]
    fn missing_config_file_is_the_default() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_config(dir.path()).unwrap(), Config::default());
    }
}
