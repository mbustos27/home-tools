//! Running other programs without ever hanging (from the JBOD suite): stdin closed, stdout and stderr drained on their own threads, no console window, and a
//! child that outlives its timeout is killed. A process stuck inside a driver (smartctl on a failing disk) may not die when killed: the reader threads are then
//! abandoned after a short grace period and the result says the run timed out.
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub struct Captured {
    pub stdout: String,
    pub stderr: String,
    /// None when the process was killed on timeout.
    pub code: Option<i32>,
    pub timed_out: bool,
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn drain<R: Read + Send + 'static>(mut r: R) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = r.read_to_end(&mut buf);
        let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
    });
    rx
}

pub fn run_capture(mut cmd: Command, timeout: Duration) -> Result<Captured, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let program = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("could not start {program}: {e}"))?;
    let out = drain(child.stdout.take().expect("piped"));
    let err = drain(child.stderr.take().expect("piped"));
    let start = Instant::now();
    let (code, timed_out) = loop {
        match child.try_wait() {
            Ok(Some(status)) => break (status.code(), false),
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let until = Instant::now() + Duration::from_secs(2);
                while child.try_wait().ok().flatten().is_none() && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(20));
                }
                break (None, true);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => break (None, false),
        }
    };
    let grace = Duration::from_secs(if timed_out { 2 } else { 10 });
    Ok(Captured { stdout: out.recv_timeout(grace).unwrap_or_default(), stderr: err.recv_timeout(grace).unwrap_or_default(), code, timed_out })
}

/// Run a PowerShell script (no profile, non-interactive) and capture it.
pub fn powershell(script: &str, timeout: Duration) -> Result<Captured, String> {
    let mut c = Command::new("powershell");
    c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script]);
    run_capture(c, timeout)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn captures_output_and_the_exit_code() {
        let r = powershell("[Console]::Out.Write('hello'); [Console]::Error.Write('oops'); exit 3", Duration::from_secs(30)).unwrap();
        assert_eq!((r.stdout.as_str(), r.stderr.as_str(), r.code, r.timed_out), ("hello", "oops", Some(3), false));
    }

    #[test]
    fn a_child_that_runs_too_long_is_killed_and_reported() {
        let start = Instant::now();
        let r = powershell("Start-Sleep -Seconds 60", Duration::from_millis(500)).unwrap();
        assert!(r.timed_out && r.code.is_none());
        assert!(start.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn a_program_that_does_not_exist_is_an_error() {
        assert!(run_capture(Command::new("definitely-not-a-program-xyz"), Duration::from_secs(1)).is_err());
    }
}
