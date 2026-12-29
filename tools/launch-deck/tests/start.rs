//! `launch-deck start` read by another program, as Claude or a script does it.

use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn a_program_does_not_wait_for_the_started_tool() {
    let mut deck = Command::new(env!("CARGO_BIN_EXE_launch-deck"));
    deck.args(["start", "Slow"]);
    starts_and_returns("program", deck);
}

/// PowerShell hands its own pipes down besides the one it reads.
#[test]
fn powershell_does_not_wait_for_the_started_tool() {
    let mut shell = Command::new("powershell");
    shell.args(["-NoProfile", "-Command", "& $env:DECK start Slow | Out-String"]);
    shell.env("DECK", env!("CARGO_BIN_EXE_launch-deck"));
    starts_and_returns("powershell", shell);
}

fn starts_and_returns(name: &str, mut caller: Command) {
    let home = std::env::temp_dir().join(format!("launch-deck-start-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    // A tool that answers on its port and runs for 15 seconds.
    let script = home.join("tool.ps1");
    let line = format!("$l = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, {port}); $l.Start(); Start-Sleep 15");
    std::fs::write(&script, line).unwrap();
    let config = format!(
        "[[tool]]\nname = \"Slow\"\ndir = 'C:\\Windows'\nrun = [\"powershell\", \"-NoProfile\", \"-ExecutionPolicy\", \"Bypass\", \"-File\", '{}']\nport = {port}\n",
        script.display()
    );
    std::fs::write(home.join("config.toml"), config).unwrap();
    let began = Instant::now();
    let out = caller.env("LAUNCH_DECK_HOME", &home).stdin(Stdio::null()).output().unwrap();
    let took = began.elapsed();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "Slow: started.",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(took < Duration::from_secs(12), "it waited {took:?}");
    let _ = Command::new(env!("CARGO_BIN_EXE_launch-deck"))
        .args(["close", "Slow"])
        .env("LAUNCH_DECK_HOME", &home)
        .output();
    let _ = std::fs::remove_dir_all(&home);
}
