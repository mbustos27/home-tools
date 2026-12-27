//! The launcher's tool buttons as commands: what runs, start, open, close and restart. The window does not have to be open.

use crate::config::Tool;
use crate::{alert, close, config, start, win};
use serde_json::json;

const USAGE: &str = "launch-deck                        open the launcher (--hidden: start it in the tray)
launch-deck tools [--json]         your tools, and which of them run
launch-deck start NAME...          start a tool
launch-deck open NAME              start a tool if needed and open its page
launch-deck close NAME... | --all  close tools (--all leaves the ones with keep_running)
launch-deck restart NAME... | --updated
                                   restart tools (--updated: every one that was rebuilt while it ran)
launch-deck alerts [--test]        what the phone is told, and whether the last alert went out (--test sends one)

Settings: %USERPROFILE%\\.launch-deck\\config.toml (LAUNCH_DECK_HOME moves the folder).";

/// The tool by its name, or by the only name that starts with what was typed. Any case.
fn find<'a>(tools: &'a [Tool], name: &str) -> Result<&'a Tool, String> {
    let want = name.trim().to_lowercase();
    if let Some(t) = tools.iter().find(|t| t.name.to_lowercase() == want) {
        return Ok(t);
    }
    let mut near = tools
        .iter()
        .filter(|t| !want.is_empty() && t.name.to_lowercase().starts_with(&want));
    match (near.next(), near.next()) {
        (Some(t), None) => Ok(t),
        (Some(a), Some(b)) => Err(format!("\"{name}\" could be {} or {}.", a.name, b.name)),
        _ => Err(format!("There is no tool named \"{name}\". launch-deck tools lists them.")),
    }
}

/// None when the arguments are for the window. Otherwise the exit code.
pub fn run(args: &[String]) -> Option<i32> {
    let (cmd, rest) = args.split_first()?;
    if cmd == "--hidden" {
        return None;
    }
    win::use_callers_console();
    match command(cmd, rest) {
        Ok(said) => {
            println!("{said}");
            Some(0)
        }
        Err(e) => {
            eprintln!("{e}");
            Some(1)
        }
    }
}

fn command(cmd: &str, rest: &[String]) -> Result<String, String> {
    if !["tools", "start", "open", "close", "restart", "alerts"].contains(&cmd) {
        return if ["help", "--help", "-h"].contains(&cmd) {
            Ok(USAGE.into())
        } else {
            Err(format!("No command \"{cmd}\".\n{USAGE}"))
        };
    }
    let dir = config::data_dir();
    let (cfg, wrong) = config::load(&dir);
    if let Some(w) = wrong {
        return Err(w);
    }
    if cmd == "alerts" {
        return match rest {
            [] => Ok(alert::show(&dir, &cfg)),
            [a] if a == "--test" => alert::test(&cfg),
            _ => Err("Usage: launch-deck alerts [--test]".into()),
        };
    }
    let tools: Vec<Tool> = cfg.tool.into_iter().filter(|t| !t.run.is_empty()).collect();
    let up = || close::running(&tools);
    if cmd == "tools" {
        let up = up();
        let old = close::all_outdated(&tools, &up);
        let rows = tools.iter().enumerate().map(|(i, t)| (t, up.contains(&i), old.contains(&i)));
        if rest == ["--json"] {
            let v: Vec<_> = rows
                .map(|(t, up, old)| json!({ "name": t.name, "running": up, "update_ready": old, "port": t.port }))
                .collect();
            return Ok(json!(v).to_string());
        }
        if !rest.is_empty() {
            return Err("Usage: launch-deck tools [--json]".into());
        }
        let state = |up, old| match (up, old) {
            (true, true) => "running, update ready",
            (true, false) => "running",
            _ => "",
        };
        return Ok(rows
            .map(|(t, up, old)| format!("{:<20} {}", t.name, state(up, old)).trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n"));
    }
    let all = match (cmd, rest) {
        ("close", [a]) if a == "--all" => Some((up(), true)),
        ("restart", [a]) if a == "--updated" => Some((close::all_outdated(&tools, &up()), false)),
        _ => None,
    };
    let picked: Vec<&Tool> = match all {
        Some((which, skip_kept)) => tools
            .iter()
            .enumerate()
            .filter(|(i, t)| which.contains(i) && !(skip_kept && t.keep_running))
            .map(|(_, t)| t)
            .collect(),
        None if rest.is_empty() || (cmd == "open" && rest.len() > 1) => return Err(USAGE.into()),
        None => rest.iter().map(|n| find(&tools, n)).collect::<Result<_, _>>()?,
    };
    if picked.is_empty() {
        return Ok("No tool to do that to.".into());
    }
    let log = dir.join("log");
    let (mut said, mut wrong) = (vec![], vec![]);
    for t in picked {
        let was_up = close::running(std::slice::from_ref(t)).contains(&0);
        let done = match cmd {
            "close" if !was_up => Ok("was not running"),
            "close" => close::close(t).map(|()| "closed"),
            "restart" => crate::again(t, &log).map(|()| "restarted"),
            "start" if was_up => Ok("was running already"),
            "start" => start::start(t, &log).map(|()| "started"),
            _ => start::start(t, &log)
                .and_then(|()| {
                    if t.port != 0 && !t.opens_itself {
                        start::show(t, &t.url())
                    } else {
                        Ok(())
                    }
                })
                .map(|()| "opened"),
        };
        match done {
            Ok(what) => said.push(format!("{}: {what}.", t.name)),
            Err(e) => wrong.push(e),
        }
    }
    if wrong.is_empty() {
        return Ok(said.join("\n"));
    }
    said.append(&mut wrong);
    Err(said.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_is_found_by_name_or_a_start_only_it_has() {
        let tools: Vec<Tool> = ["Budget", "Buy Check", "Payback"]
            .map(|n| Tool {
                name: n.into(),
                ..Default::default()
            })
            .into();
        let name = |n| find(&tools, n).map(|t| t.name.as_str());
        assert_eq!(name("payback"), Ok("Payback"));
        assert_eq!(name("BUD"), Ok("Budget"));
        assert!(name("bu").unwrap_err().contains("Budget or Buy Check"));
        assert!(name("").is_err());
        assert!(name("x").unwrap_err().contains("no tool named"));
    }

    #[test]
    fn only_known_commands_run_and_the_window_keeps_its_own_option() {
        assert_eq!(run(&[]), None);
        assert_eq!(run(&["--hidden".into()]), None);
        assert!(command("clsoe", &[]).unwrap_err().contains("launch-deck close"));
        assert!(command("help", &[]).unwrap().contains("launch-deck tools"));
    }
}
