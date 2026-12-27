//! Running other programs without ever hanging: stdin is closed, stdout and stderr are drained on their own threads (a full pipe must not stall the child), no console window
//! flashes, and a child that outlives its timeout is killed. A process stuck inside a driver (smartctl on a failing disk) may not die when killed: the reader threads are
//! then abandoned after a short grace period and the result says the run timed out.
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

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("could not start {program}: {source}")]
    Spawn { program: String, source: std::io::Error },
}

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

pub fn run_capture(mut cmd: Command, timeout: Duration) -> Result<Captured, RunError> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let program = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|source| RunError::Spawn { program, source })?;
    let out = drain(child.stdout.take().expect("piped"));
    let err = drain(child.stderr.take().expect("piped"));
    let start = Instant::now();
    let (code, timed_out) = loop {
        match child.try_wait() {
            Ok(Some(status)) => break (status.code(), false),
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                // a process stuck inside a driver may not die when killed: give it a moment, then let go of it (never wait without a limit)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str) -> Command {
        let mut c = Command::new("powershell");
        c.args(["-NoProfile", "-NonInteractive", "-Command", script]);
        c
    }

    #[test]
    fn captures_output_and_the_exit_code() {
        let r = run_capture(shell("[Console]::Out.Write('hello'); [Console]::Error.Write('oops'); exit 3"), Duration::from_secs(30)).unwrap();
        assert_eq!((r.stdout.as_str(), r.stderr.as_str(), r.code, r.timed_out), ("hello", "oops", Some(3), false));
    }

    #[test]
    fn a_child_that_runs_too_long_is_killed_and_reported() {
        let start = Instant::now();
        let r = run_capture(shell("Start-Sleep -Seconds 60"), Duration::from_millis(500)).unwrap();
        assert!(r.timed_out && r.code.is_none());
        assert!(start.elapsed() < Duration::from_secs(20), "the call must return soon after the timeout, not wait for the child");
    }

    #[test]
    fn a_program_that_does_not_exist_is_a_typed_error() {
        assert!(matches!(run_capture(Command::new("definitely-not-a-program-xyz"), Duration::from_secs(1)), Err(RunError::Spawn { .. })));
    }

    #[test]
    fn a_large_output_does_not_stall_the_child() {
        let r = run_capture(shell("1..20000 | ForEach-Object { 'line number ' + $_ }"), Duration::from_secs(60)).unwrap();
        assert_eq!(r.code, Some(0));
        assert!(r.stdout.lines().count() >= 20_000, "{} lines", r.stdout.lines().count());
    }
}
