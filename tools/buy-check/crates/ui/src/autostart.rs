//! Start with Windows: a copy of the windowless background program in
//! `%LOCALAPPDATA%\buy-check\bin`, and a shortcut to it in your Startup folder
//! (Settings → Apps → Startup lists it, and can switch it off too).
//!
//! The copy means rebuilding buy-check never collides with the running program.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const BG_EXE: &str = "buy-check-bg.exe";
const LINK: &str = "buy-check.lnk";
const PORTS: [u16; 2] = [8772, 8773];

fn env_dir(name: &str) -> Result<PathBuf, String> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from).ok_or_else(|| format!("{name} isn't set"))
}

fn startup_link() -> Result<PathBuf, String> {
    Ok(env_dir("APPDATA")?.join(r"Microsoft\Windows\Start Menu\Programs\Startup").join(LINK))
}

fn install_dir() -> Result<PathBuf, String> {
    Ok(env_dir("LOCALAPPDATA")?.join("buy-check").join("bin"))
}

/// Whether the Startup shortcut exists.
pub fn is_on() -> bool {
    cfg!(windows) && startup_link().is_ok_and(|p| p.exists())
}

/// Whether this process is the background program itself.
fn running_as_background() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().eq_ignore_ascii_case("buy-check-bg")))
        .unwrap_or(false)
}

/// One request to a buy-check server on this PC, the way its own page makes it.
fn local_request(port: u16, method: &str, path: &str) -> std::io::Result<String> {
    let mut s = std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(300))?;
    s.set_read_timeout(Some(Duration::from_millis(1500)))?;
    let body = if method == "POST" { "{}" } else { "" };
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Buy-Check: 1\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    let mut reply = String::new();
    let _ = s.read_to_string(&mut reply);
    Ok(reply)
}

/// The version of the buy-check answering on a port, if one is.
pub fn running_version(port: u16) -> Option<String> {
    let reply = local_request(port, "GET", "/api/state").ok()?;
    let body = reply.split("\r\n\r\n").nth(1)?;
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    v.get("version").and_then(|x| x.as_str()).map(str::to_string).or_else(|| Some("older than 0.5".into()))
}

/// Asks the buy-check servers on these ports to stop, through the window's own Quit.
fn stop_running(ports: &[u16]) {
    for port in ports {
        let _ = local_request(*port, "POST", "/api/quit");
    }
}

/// Copies, retrying while the old program still has the file open.
fn copy_when_free(from: &Path, to: &Path) -> Result<(), String> {
    let mut last = String::new();
    for _ in 0..30 {
        match std::fs::copy(from, to) {
            Ok(_) => return Ok(()),
            Err(e) => last = e.to_string(),
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err(format!("can't copy to {} (the old copy may still be running): {last}", to.display()))
}

/// Copies the background program into place, adds the Startup shortcut and starts it.
/// `own_port` is the window making the request, which must not be asked to quit
/// mid-request; the background program takes that port over once you close it.
pub fn turn_on_from(own_port: Option<u16>) -> Result<String, String> {
    if !cfg!(windows) {
        return Err("Start with Windows is only set up for Windows so far".into());
    }
    let dir = install_dir()?;
    let target = dir.join(BG_EXE);
    let link = startup_link()?;

    // Already the background program: just make sure the shortcut exists.
    if running_as_background() {
        let here = std::env::current_exe().map_err(|e| e.to_string())?;
        make_shortcut(&link, &here)?;
        return Ok("buy-check starts with Windows.".into());
    }

    let here = std::env::current_exe().map_err(|e| e.to_string())?;
    let source = here.parent().ok_or("can't find buy-check's folder")?.join(BG_EXE);
    if !source.exists() {
        return Err(format!("{BG_EXE} isn't next to this program; build it with `cargo build --release`"));
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let others: Vec<u16> = PORTS.iter().copied().filter(|p| Some(*p) != own_port).collect();
    stop_running(&others);
    copy_when_free(&source, &target)?;
    make_shortcut(&link, &target)?;
    std::process::Command::new(&target)
        .current_dir(&dir)
        .spawn()
        .map_err(|e| format!("can't start {}: {e}", target.display()))?;
    Ok(match own_port {
        Some(_) => "buy-check now starts with Windows. The background copy takes over when you close this window.".into(),
        None => "buy-check now starts with Windows, and it's running now.".into(),
    })
}

pub fn turn_on() -> Result<String, String> {
    turn_on_from(None)
}

/// Removes the Startup shortcut. With `stop`, also stops the running background program.
pub fn turn_off(stop: bool) -> Result<String, String> {
    let link = startup_link()?;
    if link.exists() {
        std::fs::remove_file(&link).map_err(|e| format!("can't remove {}: {e}", link.display()))?;
    }
    if stop {
        stop_running(&PORTS);
    }
    Ok("buy-check no longer starts with Windows.".into())
}

/// A .lnk through Windows' own shortcut object. Paths go in as environment
/// variables, never pasted into the script.
fn make_shortcut(link: &Path, target: &Path) -> Result<(), String> {
    let script = "$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:BC_LINK); \
                  $s.TargetPath = $env:BC_TARGET; $s.WorkingDirectory = $env:BC_DIR; \
                  $s.Description = 'buy-check (checks products against your gear)'; $s.Save()";
    let status = std::process::Command::new(buy_check_detect::powershell())
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("BC_LINK", link)
        .env("BC_TARGET", target)
        .env("BC_DIR", target.parent().unwrap_or(target))
        .status()
        .map_err(|e| format!("couldn't run PowerShell to make the shortcut: {e}"))?;
    if status.success() && link.exists() {
        Ok(())
    } else {
        Err("Windows didn't create the Startup shortcut".into())
    }
}

/// `buy-personal autostart on|off|status`.
pub fn cli(args: &[String]) -> Result<String, String> {
    match args.first().map(String::as_str) {
        Some("on") => turn_on(),
        Some("off") => turn_off(true),
        Some("status") | None => {
            let mut s = if is_on() {
                "buy-check starts with Windows.\n".to_string()
            } else {
                "buy-check doesn't start with Windows. Turn it on with `autostart on`.\n".to_string()
            };
            for port in PORTS {
                if let Some(v) = running_version(port) {
                    s.push_str(&format!("Running on port {port} (version {v}).\n"));
                }
            }
            Ok(s)
        }
        Some(other) => Err(format!("usage: autostart on|off|status (got {other:?})")),
    }
}
