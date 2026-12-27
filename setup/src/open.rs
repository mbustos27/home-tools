//! Opens a tool from the Start menu: starts it without a console window, waits for its page and opens that.
use crate::catalog::{self, Launcher, exe};
use std::net::{SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const NO_WINDOW: u32 = 0x0800_0000;

pub fn up(port: u16) -> bool {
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

#[derive(Debug, PartialEq, Clone)]
pub enum Opened {
    /// The tool has its own window.
    Itself,
    /// The tool answers at this address, and someone has to show it.
    Page(String),
}

/// Where the tool's page is.
pub fn page(folder: &str) -> Result<String, String> {
    Ok(address(find(folder)?.1.port.unwrap_or(0)))
}

/// The start of a tool's address, `http://127.0.0.1:PORT/`, and its port. None: not a page of this computer.
pub fn local(url: &str) -> Option<(String, u16)> {
    let port: u16 = url.strip_prefix("http://127.0.0.1:")?.split(['/', '?', '#']).next()?.parse().ok()?;
    (port != 0).then(|| (address(port), port))
}

/// The tool whose page this address belongs to: its folder, its name, and whether it has a window of its own.
pub fn whose(url: &str) -> Option<(String, String, bool)> {
    let mut tools = catalog::load()
        .into_iter()
        .filter(|t| t.launcher.as_ref().is_some_and(|l| l.port.is_some()));
    tools
        .find(|t| page(&t.folder).is_ok_and(|p| url.starts_with(&p)))
        .map(|t| (t.folder, t.name, t.launcher.is_some_and(|l| l.opens_itself == Some(true))))
}

fn address(port: u16) -> String {
    format!("http://127.0.0.1:{port}/")
}

pub fn open(name: &str, l: &Launcher, dir: &Path) -> Result<Opened, String> {
    let log = std::env::temp_dir().join(format!("home-tools-open-{}.txt", std::process::id()));
    let done = start(name, l, dir, &log);
    let _ = std::fs::remove_file(&log);
    done
}

fn start(name: &str, l: &Launcher, dir: &Path, log: &Path) -> Result<Opened, String> {
    let run = l.run.as_deref().unwrap_or_default();
    let (program, args) = run.split_first().ok_or(format!("{name} has nothing to open."))?;
    let port = l.port.unwrap_or(0);
    if port != 0 && up(port) {
        return Ok(Opened::Page(address(port)));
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
            return Ok(if l.opens_itself == Some(true) {
                Opened::Itself
            } else {
                Opened::Page(address(port))
            });
        }
        if let Ok(Some(code)) = child.try_wait() {
            if port == 0 && code.success() {
                return Ok(Opened::Itself);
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
            return Ok(Opened::Itself);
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
