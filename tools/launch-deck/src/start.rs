//! Starts a tool and waits until its page answers.

use crate::config::Tool;
use std::collections::HashSet;
use std::net::{SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const NO_WINDOW: u32 = 0x0800_0000;

pub fn port_up(port: u16) -> bool {
    port != 0 && TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(150)).is_ok()
}

/// Positions of the ports something answers on.
pub fn ports_up(ports: &[u16]) -> HashSet<usize> {
    let checks: Vec<_> = ports.iter().map(|&p| std::thread::spawn(move || port_up(p))).collect();
    checks
        .into_iter()
        .enumerate()
        .filter_map(|(i, c)| c.join().unwrap_or(false).then_some(i))
        .collect()
}

/// Shows a tool's page: with the window program from the settings, else in the browser.
pub fn show(t: &Tool, url: &str) -> Result<(), String> {
    let window = t
        .show_with
        .split_first()
        .map(|(program, rest)| Command::new(crate::config::expand(program)).args(rest).args([url, &t.name]).spawn());
    if let Some(Ok(_)) = window {
        return Ok(());
    }
    crate::win::open(url)
}

/// Starts the tool unless its page already answers. An error says why, with the tool's own last line.
pub fn start(t: &Tool, logs: &Path) -> Result<(), String> {
    if port_up(t.port) {
        return if t.opens_itself { show(t, &t.url()) } else { Ok(()) };
    }
    let _ = std::fs::create_dir_all(logs);
    let safe: String = t.name.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    let log = logs.join(format!("{safe}.txt"));
    let out = std::fs::File::create(&log).map_err(|e| format!("{}: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let mut child = Command::new(t.program())
        .args(&t.run[1..])
        .current_dir(t.folder())
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .creation_flags(NO_WINDOW)
        .spawn()
        .map_err(|e| format!("{} did not start: {e}", t.name))?;
    let began = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(100));
        if port_up(t.port) {
            crate::close::remember(&t.name, child);
            return Ok(());
        }
        if let Ok(Some(code)) = child.try_wait() {
            if t.port == 0 && code.success() {
                return Ok(());
            }
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            let last = text
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("it wrote no message")
                .trim()
                .to_string();
            return Err(format!("{} stopped right away: {last}", t.name));
        }
        if t.port == 0 && began.elapsed() > Duration::from_millis(1200) {
            crate::close::remember(&t.name, child);
            return Ok(());
        }
        if began.elapsed() > Duration::from_secs(t.wait()) {
            return Err(format!(
                "{} started, but nothing answers on port {} after {} seconds.",
                t.name,
                t.port,
                t.wait()
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(run: &[&str], port: u16) -> Tool {
        Tool {
            name: "Test tool".into(),
            dir: "C:/Windows".into(),
            run: run.iter().map(|s| s.to_string()).collect(),
            port,
            ..Tool::default()
        }
    }

    #[test]
    fn a_tool_that_stops_reports_its_last_line() {
        let logs = std::env::temp_dir().join(format!("launch-deck-log-{}", std::process::id()));
        let e = start(&tool(&["cmd", "/c", "echo port in use& exit 3"], 1), &logs).unwrap_err();
        assert_eq!(e, "Test tool stopped right away: port in use");
        let e = start(&tool(&["no-such-program-here"], 1), &logs).unwrap_err();
        assert!(e.starts_with("Test tool did not start"), "{e}");
        std::fs::remove_dir_all(&logs).unwrap();
    }

    #[test]
    fn a_page_goes_to_the_window_program_with_its_address_and_name() {
        let out = std::env::temp_dir().join(format!("launch-deck-show-{}.txt", std::process::id()));
        let line = format!("(Set-Content -LiteralPath '{}' -Value ($args -join '|'))", out.display());
        let ps1 = out.with_extension("ps1");
        std::fs::write(&ps1, line).unwrap();
        let mut t = tool(&["x.exe"], 5);
        t.show_with = [
            "powershell.exe",
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            &ps1.to_string_lossy(),
            "page",
        ]
        .map(String::from)
        .to_vec();
        show(&t, &t.url()).unwrap();
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(20) && std::fs::read_to_string(&out).unwrap_or_default().trim().is_empty() {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(std::fs::read_to_string(&out).unwrap().trim(), "page|http://127.0.0.1:5/|Test tool");
        let _ = (std::fs::remove_file(&out), std::fs::remove_file(&ps1));
    }

    #[test]
    fn a_running_page_is_seen_and_not_started_twice() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert_eq!(ports_up(&[1, port, 0]), HashSet::from([1]));
        assert_eq!(start(&tool(&["no-such-program-here"], port), Path::new("Q:/never")), Ok(()));
    }
}
