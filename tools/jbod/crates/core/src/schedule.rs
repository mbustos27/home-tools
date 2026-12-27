//! The commands and the task file that put `jbod watch --scheduled` on a schedule. They are only TEXT: the suite prints them and the person runs them, in a normal (not elevated) window.
//! Nothing here asks for SYSTEM or for the highest run level: the task runs as the person, only while they are logged on, at the lowest privilege.

pub const TASK_EVERY_4_HOURS: &str = "JBOD Watch (every 4 hours)";
pub const TASK_AT_LOGON: &str = "JBOD Watch (at logon)";
/// The one task the task file (`jbod schedule --xml`) creates, with both triggers.
pub const TASK_SINGLE: &str = "JBOD Watch";
pub const WATCH_ARGS: &str = "watch --scheduled";

/// The value of `/tr`: the program in quotes (a path may have spaces) and its arguments. Inside a `schtasks` command line the quotes are escaped as `\"`.
pub fn tr_value(exe: &str) -> String {
    format!("\"{exe}\" {WATCH_ARGS}")
}

fn tr_argument(exe: &str) -> String {
    format!("\"{}\"", tr_value(exe).replace('"', "\\\""))
}

/// The two `schtasks` commands: every 4 hours, and at logon after a minute. Both `/rl LIMITED /it` (lowest privilege, only when logged on), `/f` to replace an earlier version of the same task.
pub fn schtasks_lines(exe: &str) -> [String; 2] {
    let tr = tr_argument(exe);
    [
        format!("schtasks /create /tn \"{TASK_EVERY_4_HOURS}\" /sc HOURLY /mo 4 /tr {tr} /rl LIMITED /it /f"),
        format!("schtasks /create /tn \"{TASK_AT_LOGON}\" /sc ONLOGON /delay 0001:00 /tr {tr} /rl LIMITED /it /f"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tr_argument_parses_back_to_the_program_and_its_arguments() {
        let exe = r"C:\Program Files\jbod suite\jbod.exe";
        let [every, logon] = schtasks_lines(exe);
        for line in [&every, &logon] {
            let start = line.find("/tr ").unwrap() + 4;
            let end = line.find(" /rl").unwrap();
            let arg = &line[start..end];
            assert!(arg.starts_with('"') && arg.ends_with('"'), "{arg}");
            let unescaped = arg[1..arg.len() - 1].replace("\\\"", "\"");
            assert_eq!(unescaped, tr_value(exe));
            assert_eq!(unescaped, r#""C:\Program Files\jbod suite\jbod.exe" watch --scheduled"#);
        }
    }

    #[test]
    fn the_commands_ask_for_no_more_than_the_person_has() {
        for line in schtasks_lines(r"C:\x\jbod.exe") {
            assert!(line.contains("/rl LIMITED") && line.contains("/it"), "{line}");
            let low = line.to_lowercase();
            for banned in ["/ru", "system", "highest", "/rp", "/rl highest"] {
                assert!(!low.contains(banned), "{line} contains {banned}");
            }
        }
        let [every, logon] = schtasks_lines("x");
        assert!(every.contains("/sc HOURLY /mo 4") && logon.contains("/sc ONLOGON /delay 0001:00"));
    }
}
