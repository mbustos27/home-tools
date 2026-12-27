//! Opens a tool from the Start menu: starts it without a console window, waits for its page and opens that.
use crate::catalog::{self, Launcher, exe};
use crate::win;
use std::net::{SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const NO_WINDOW: u32 = 0x0800_0000;

fn up(port: u16) -> bool {
    TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(150)).is_ok()
}

/// The tool's name and how it starts.
pub fn find(folder: &str) -> Result<(String, Launcher), String> {
    let t = catalog::load()
        .into_iter()
        .find(|t| t.folder == folder)
        .ok_or(format!("There is no tool named {folder}."))?;
    // Launch Deck has no launcher entry of its own.
    let own = Launcher {
        run: Some(vec![exe(&t.programs[0])]),
        words: None,
        port: None,
        opens_itself: None,
        keep_running: None,
        wait_seconds: None,
        today: None,
    };
    Ok((t.name, t.launcher.unwrap_or(own)))
}

pub fn open(name: &str, l: &Launcher, dir: &Path) -> Result<(), String> {
    let log = std::env::temp_dir().join(format!("home-tools-open-{}.txt", std::process::id()));
    let done = start(name, l, dir, &log);
    let _ = std::fs::remove_file(&log);
    done
}

fn start(name: &str, l: &Launcher, dir: &Path, log: &Path) -> Result<(), String> {
    let run = l.run.as_deref().unwrap_or_default();
    let (program, args) = run.split_first().ok_or(format!("{name} has nothing to open."))?;
    let port = l.port.unwrap_or(0);
    let page = format!("http://127.0.0.1:{port}/");
    if port != 0 && up(port) {
        return win::open(&page);
    }
    let out = std::fs::File::create(log).map_err(|e| format!("{}: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let mut child = Command::new(dir.join(program))
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .creation_flags(NO_WINDOW)
        .spawn()
        .map_err(|e| format!("{name} did not start: {e}"))?;
    let (began, wait) = (Instant::now(), u64::from(l.wait_seconds.unwrap_or(20)));
    loop {
        std::thread::sleep(Duration::from_millis(100));
        if port != 0 && up(port) {
            return if l.opens_itself == Some(true) { Ok(()) } else { win::open(&page) };
        }
        if let Ok(Some(code)) = child.try_wait() {
            if port == 0 && code.success() {
                return Ok(());
            }
            let text = std::fs::read_to_string(log).unwrap_or_default();
            let last = text
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("it wrote no message")
                .trim();
            return Err(format!("{name} stopped right away: {last}"));
        }
        if port == 0 && began.elapsed() > Duration::from_millis(1200) {
            return Ok(());
        }
        if began.elapsed() > Duration::from_secs(wait) {
            return Err(format!("{name} started, but its page did not answer after {wait} seconds."));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_can_be_opened() {
        for t in catalog::load() {
            let (_, l) = find(&t.folder).unwrap();
            assert!(!l.run.unwrap_or_default().is_empty(), "{}", t.name);
        }
        assert!(find("x").is_err());
    }

    #[test]
    fn a_tool_that_stops_says_why() {
        let mut l = find("budget-peek").unwrap().1;
        (l.run, l.port) = (Some(["cmd", "/c", "echo no budget& exit 3"].map(String::from).into()), Some(1));
        assert_eq!(
            open("Budget", &l, Path::new("C:/Windows/System32")).unwrap_err(),
            "Budget stopped right away: no budget"
        );
    }
}
