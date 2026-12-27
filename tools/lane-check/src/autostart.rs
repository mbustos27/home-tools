//! Start lane-check at Windows sign-in, through the per-user Run key.
//!
//! The pure pieces (the Run-key command, the reg.exe argument lists, reading
//! `reg query` output) are separate from the part that runs reg.exe, so the
//! tests never touch the registry.

#![cfg_attr(not(windows), allow(dead_code))]

use std::path::Path;

/// The per-user key Windows reads at sign-in.
pub const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
/// The name of our value under the Run key.
pub const VALUE_NAME: &str = "lane-check";

const USAGE: &str = "Use: lane-check autostart on|off|status";

/// What the Run key says about lane-check.
#[derive(Debug, PartialEq)]
pub enum Autostart {
    Off,
    On {
        /// The command stored in the Run key.
        command: String,
        /// Whether that command starts the program that is running now.
        points_here: bool,
    },
}

/// A path as text, without the `\\?\` prefix Windows sometimes adds.
fn plain_path(exe: &Path) -> Result<String, String> {
    let text = exe.to_str().ok_or("the program path is not valid text, so it cannot be stored in the registry")?;
    let text = match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => rest,
        _ => text,
    };
    Ok(text.to_string())
}

/// The command stored in the Run key: the console program, started with no visible window.
pub fn run_command(exe: &Path) -> Result<String, String> {
    let path = plain_path(exe)?;
    if path.is_empty() {
        return Err("the program path is empty".to_string());
    }
    if path.contains('"') {
        return Err("the program path contains a double quote, so it cannot be stored safely".to_string());
    }
    if path.chars().any(char::is_control) {
        return Err("the program path contains a control character, so it cannot be stored safely".to_string());
    }
    Ok(format!("conhost.exe --headless \"{path}\" ui --no-open"))
}

/// Arguments for `reg.exe` that store the command.
pub fn add_args(command: &str) -> Vec<String> {
    ["add", RUN_KEY, "/v", VALUE_NAME, "/t", "REG_SZ", "/d", command, "/f"].iter().map(|s| s.to_string()).collect()
}

/// Arguments for `reg.exe` that remove the value.
pub fn delete_args() -> Vec<String> {
    ["delete", RUN_KEY, "/v", VALUE_NAME, "/f"].iter().map(|s| s.to_string()).collect()
}

/// Arguments for `reg.exe` that read the value.
pub fn query_args() -> Vec<String> {
    ["query", RUN_KEY, "/v", VALUE_NAME].iter().map(|s| s.to_string()).collect()
}

/// The first quoted part of a Run-key command: the program it starts.
fn quoted_program(command: &str) -> Option<&str> {
    let start = command.find('"')? + 1;
    let len = command[start..].find('"')?;
    Some(&command[start..start + len])
}

/// Compare two Windows paths: letter case and slash direction do not matter.
/// reg.exe prints in the console code page, so a character outside ASCII can
/// come back damaged; such a character matches any other one outside ASCII.
pub fn same_path(a: &str, b: &str) -> bool {
    let norm = |c: char| if c == '/' { '\\' } else { c.to_ascii_lowercase() };
    let mut left = a.chars().map(norm);
    let mut right = b.chars().map(norm);
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if x == y || (!x.is_ascii() && !y.is_ascii()) => {}
            _ => return false,
        }
    }
}

/// The data of our value in `reg query` output, when the value is there.
fn value_data(output: &str) -> Option<&str> {
    for line in output.lines() {
        let line = line.trim();
        let Some(name) = line.get(..VALUE_NAME.len()) else { continue };
        if !name.eq_ignore_ascii_case(VALUE_NAME) {
            continue;
        }
        let rest = &line[VALUE_NAME.len()..];
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let rest = rest.trim_start();
        let (kind, data) = match rest.find(char::is_whitespace) {
            Some(end) => (&rest[..end], rest[end..].trim()),
            None => (rest, ""),
        };
        if kind.starts_with("REG_") {
            return Some(data);
        }
    }
    None
}

/// Read `reg query` output and decide: off, or on and whether it starts `exe`.
pub fn read_query(output: &str, exe: &Path) -> Autostart {
    let Some(command) = value_data(output) else { return Autostart::Off };
    let here = plain_path(exe).ok();
    let points_here = match (quoted_program(command), here) {
        (Some(program), Some(here)) => same_path(program, &here),
        _ => false,
    };
    Autostart::On { command: command.to_string(), points_here }
}

/// The sentence for `autostart status`.
pub fn status_text(state: &Autostart) -> String {
    match state {
        Autostart::Off => "Autostart is off. Turn it on with: lane-check autostart on".to_string(),
        Autostart::On { points_here: true, .. } => "Autostart is on: this lane-check starts in the background when you sign in to Windows. Turn it off with: lane-check autostart off".to_string(),
        Autostart::On { command, .. } => format!("Autostart is on, but it starts a different copy of lane-check:\n  {command}\nPoint it at this copy with: lane-check autostart on"),
    }
}

#[cfg(windows)]
mod registry {
    use super::*;
    use std::path::PathBuf;
    use std::process::{Command, Output, Stdio};

    /// reg.exe from the Windows system folder, not from wherever the search path leads.
    fn reg_exe() -> PathBuf {
        match std::env::var_os("SystemRoot") {
            Some(root) => PathBuf::from(root).join("System32").join("reg.exe"),
            None => PathBuf::from("reg.exe"),
        }
    }

    /// reg.exe is a console program: started without a console of our own
    /// it would flash one, so it gets none. Its output still comes back.
    fn reg(args: &[String]) -> Result<Output, String> {
        use std::os::windows::process::CommandExt;
        Command::new(reg_exe()).args(args).stdin(Stdio::null()).creation_flags(crate::NO_WINDOW).output().map_err(|e| format!("cannot run reg.exe: {e}"))
    }

    fn failure(what: &str, out: &Output) -> String {
        let detail = String::from_utf8_lossy(&out.stderr);
        let detail = detail.trim();
        if detail.is_empty() {
            format!("{what} failed")
        } else {
            format!("{what} failed: {detail}")
        }
    }

    /// reg.exe exits with an error when the value is not there; that reads as off.
    fn current(exe: &Path) -> Result<Autostart, String> {
        let out = reg(&query_args())?;
        if !out.status.success() {
            return Ok(Autostart::Off);
        }
        Ok(read_query(&String::from_utf8_lossy(&out.stdout), exe))
    }

    pub fn run(action: Option<&str>) -> Result<String, String> {
        if !matches!(action, None | Some("on" | "off" | "status")) {
            return Err(USAGE.to_string());
        }
        let exe = std::env::current_exe().map_err(|e| format!("cannot find this program's path: {e}"))?;
        match action {
            Some("on") => {
                let command = run_command(&exe)?;
                let out = reg(&add_args(&command))?;
                if !out.status.success() {
                    return Err(failure("turning autostart on", &out));
                }
                Ok("Autostart is on: lane-check starts in the background when you sign in to Windows. Turn it off with: lane-check autostart off".to_string())
            }
            Some("off") => {
                if current(&exe)? == Autostart::Off {
                    return Ok("Autostart is already off.".to_string());
                }
                let out = reg(&delete_args())?;
                if !out.status.success() {
                    return Err(failure("turning autostart off", &out));
                }
                Ok("Autostart is off: lane-check no longer starts when you sign in to Windows. A copy that is running now keeps running until it is closed.".to_string())
            }
            _ => Ok(status_text(&current(&exe)?)),
        }
    }
}

/// `lane-check autostart on|off|status`: returns the text to print.
#[cfg(windows)]
pub fn run(action: Option<&str>) -> Result<String, String> {
    registry::run(action)
}

/// `lane-check autostart on|off|status`: returns the text to print.
#[cfg(not(windows))]
pub fn run(action: Option<&str>) -> Result<String, String> {
    match action {
        None | Some("on" | "off" | "status") => Err("autostart is Windows only".to_string()),
        Some(_) => Err(USAGE.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Tools\lane-check\lane-check.exe";

    fn query_output(data: &str) -> String {
        format!("\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\r\n    lane-check    REG_SZ    {data}\r\n\r\n")
    }

    #[test]
    fn run_command_quotes_the_path() {
        assert_eq!(run_command(Path::new(EXE)).unwrap(), r#"conhost.exe --headless "C:\Tools\lane-check\lane-check.exe" ui --no-open"#);
    }

    #[test]
    fn run_command_keeps_spaces_and_special_characters_inside_the_quotes() {
        let exe = r"C:\Program Files\My Tools & More (x64)\lane-check.exe";
        assert_eq!(run_command(Path::new(exe)).unwrap(), format!("conhost.exe --headless \"{exe}\" ui --no-open"));
    }

    #[test]
    fn run_command_drops_the_long_path_prefix() {
        assert_eq!(run_command(Path::new(r"\\?\C:\Tools\lane-check\lane-check.exe")).unwrap(), run_command(Path::new(EXE)).unwrap());
        let unc = r"\\?\UNC\server\share\lane-check.exe";
        assert!(run_command(Path::new(unc)).unwrap().contains(unc));
    }

    #[test]
    fn run_command_refuses_unsafe_paths() {
        assert!(run_command(Path::new("C:\\Tools\\a\" --evil \"\\lane-check.exe")).unwrap_err().contains("double quote"));
        assert!(run_command(Path::new("\"")).is_err());
        assert!(run_command(Path::new("")).is_err());
        assert!(run_command(Path::new("C:\\Tools\\a\nb\\lane-check.exe")).unwrap_err().contains("control character"));
    }

    #[test]
    fn add_args_pass_the_command_as_one_argument() {
        let command = run_command(Path::new(r"C:\Program Files\lane-check.exe")).unwrap();
        let args = add_args(&command);
        assert_eq!(args, ["add", RUN_KEY, "/v", "lane-check", "/t", "REG_SZ", "/d", command.as_str(), "/f"]);
        assert_eq!(args.len(), 9);
    }

    #[test]
    fn delete_and_query_args() {
        assert_eq!(delete_args(), ["delete", RUN_KEY, "/v", "lane-check", "/f"]);
        assert_eq!(query_args(), ["query", RUN_KEY, "/v", "lane-check"]);
        assert_eq!(RUN_KEY, r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run");
    }

    #[test]
    fn query_with_our_value_is_on_and_points_here() {
        let command = run_command(Path::new(EXE)).unwrap();
        let state = read_query(&query_output(&command), Path::new(EXE));
        assert_eq!(state, Autostart::On { command, points_here: true });
    }

    #[test]
    fn query_with_spaces_in_the_path_points_here() {
        let exe = r"C:\Program Files\lane check\lane-check.exe";
        let command = run_command(Path::new(exe)).unwrap();
        assert_eq!(read_query(&query_output(&command), Path::new(exe)), Autostart::On { command, points_here: true });
    }

    #[test]
    fn query_path_compare_ignores_case_and_slash_direction() {
        let out = query_output(r#"conhost.exe --headless "c:\TOOLS\Lane-Check\LANE-CHECK.EXE" ui --no-open"#);
        assert!(matches!(read_query(&out, Path::new(EXE)), Autostart::On { points_here: true, .. }));
        let out = query_output(r#"conhost.exe --headless "C:/Tools/lane-check/lane-check.exe" ui --no-open"#);
        assert!(matches!(read_query(&out, Path::new(EXE)), Autostart::On { points_here: true, .. }));
    }

    #[test]
    fn query_with_another_copy_is_on_but_not_here() {
        let out = query_output(r#"conhost.exe --headless "D:\Other\lane-check.exe" ui --no-open"#);
        assert!(matches!(read_query(&out, Path::new(EXE)), Autostart::On { points_here: false, .. }));
        // A longer or shorter path is a different path.
        let out = query_output(r#"conhost.exe --headless "C:\Tools\lane-check\lane-check.exe.bak" ui --no-open"#);
        assert!(matches!(read_query(&out, Path::new(EXE)), Autostart::On { points_here: false, .. }));
    }

    #[test]
    fn query_with_an_unquoted_or_empty_command_is_on_but_not_here() {
        let out = query_output(r"C:\Tools\lane-check\lane-check.exe ui");
        assert_eq!(read_query(&out, Path::new(EXE)), Autostart::On { command: r"C:\Tools\lane-check\lane-check.exe ui".to_string(), points_here: false });
        let out = "HKEY_CURRENT_USER\\...\\Run\r\n    lane-check    REG_SZ\r\n";
        assert_eq!(read_query(out, Path::new(EXE)), Autostart::On { command: String::new(), points_here: false });
        let out = query_output("conhost.exe --headless \"C:\\Tools\\unclosed");
        assert!(matches!(read_query(&out, Path::new(EXE)), Autostart::On { points_here: false, .. }));
    }

    #[test]
    fn query_without_the_value_is_off() {
        assert_eq!(read_query("", Path::new(EXE)), Autostart::Off);
        assert_eq!(read_query("ERROR: The system was unable to find the specified registry key or value.\r\n", Path::new(EXE)), Autostart::Off);
        // Only the key line, and other programs' values.
        let out = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\r\n    lane-check-helper    REG_SZ    \"C:\\x.exe\"\r\n    other    REG_SZ    lane-check    REG_SZ    x\r\n";
        assert_eq!(read_query(out, Path::new(EXE)), Autostart::Off);
        // The name alone, with no value type after it, is not our value.
        assert_eq!(read_query("    lane-check    something else\r\n", Path::new(EXE)), Autostart::Off);
    }

    #[test]
    fn query_value_name_and_layout_are_read_loosely() {
        let out = "HKEY_CURRENT_USER\\...\\Run\n\tLANE-Check\tREG_EXPAND_SZ\tconhost.exe --headless \"C:\\Tools\\lane-check\\lane-check.exe\" ui --no-open\n";
        assert!(matches!(read_query(out, Path::new(EXE)), Autostart::On { points_here: true, .. }));
    }

    #[test]
    fn damaged_characters_outside_ascii_still_match() {
        let exe = "C:\\Users\\Jos\u{e9}\\lane-check.exe";
        let out = query_output("conhost.exe --headless \"C:\\Users\\Jos\u{fffd}\\lane-check.exe\" ui --no-open");
        assert!(matches!(read_query(&out, Path::new(exe)), Autostart::On { points_here: true, .. }));
        assert!(!same_path("C:\\Users\\Jose\\x.exe", exe));
        assert!(!same_path("C:\\a", "C:\\ab"));
        assert!(same_path("", ""));
    }

    #[test]
    fn status_text_says_on_off_and_how_to_change_it() {
        let off = status_text(&Autostart::Off);
        assert!(off.contains("off") && off.contains("lane-check autostart on"));
        let here = status_text(&Autostart::On { command: "x".to_string(), points_here: true });
        assert!(here.contains("is on") && here.contains("lane-check autostart off"));
        let other = status_text(&Autostart::On { command: "the stored command".to_string(), points_here: false });
        assert!(other.contains("different copy") && other.contains("the stored command"));
    }

    #[test]
    fn unknown_action_is_refused_before_anything_runs() {
        assert_eq!(run(Some("maybe")).unwrap_err(), USAGE);
        assert_eq!(run(Some("")).unwrap_err(), USAGE);
        assert_eq!(run(Some("ON")).unwrap_err(), USAGE);
    }
}
