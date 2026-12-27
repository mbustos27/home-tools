use std::io::Read;
use std::process::ExitCode;

use inbox_ledger::ingest::{self, Incoming};
use inbox_ledger::model::{Status, money};
use inbox_ledger::report::{self, Urgency};
use inbox_ledger::toast::{self, Delivery};
use inbox_ledger::{holidays, policy, store, today};

const HELP: &str = "deadlines — return windows, trials, renewals, bills and failed payments from your inbox

  deadlines ingest <file.json | ->   add rows from the Gmail scan (same email twice changes nothing)
  deadlines due [--days N]           what is due in the next N days (default 7), plus anything flagged
  deadlines today [--json]           at most three rows due within 7 days, without amounts; --json for a launcher
  deadlines digest                   the full list as Markdown; also saved as digest.md
  deadlines list [--all]             every open row (--all: done and dismissed too)
  deadlines show <id>
  deadlines done <id>...             handled
  deadlines dismiss <id>...          not a real deadline
  deadlines reopen <id>
  deadlines snooze <id> <YYYY-MM-DD> hide until that day (not past the row's deadline without --past-deadline)
  deadlines undo                     put the version before the last change back; also when ledger.json is damaged
  deadlines notify                   one toast for anything due today or tomorrow, or flagged
  deadlines notify --register | --unregister | --status | --test
  deadlines policies                 the return windows used when an email states none
  deadlines where                    the data folder

Data: %LOCALAPPDATA%\\inbox-ledger (INBOX_LEDGER_HOME overrides).";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("deadlines: {e}");
            ExitCode::from(1)
        }
    }
}

fn ids(args: &[String]) -> Result<Vec<u32>, String> {
    if args.is_empty() {
        return Err("give the row number, as shown in brackets".into());
    }
    args.iter().map(|a| a.trim_start_matches('[').trim_end_matches(']').parse::<u32>().map_err(|_| format!("\"{a}\" is not a row number"))).collect()
}

fn set_status(args: &[String], status: Status) -> Result<u8, String> {
    let home = store::home()?;
    let _held = store::lock(&home)?;
    let mut ledger = store::load(&home)?;
    let wanted = ids(args)?;
    for id in &wanted {
        if !ledger.items.iter().any(|i| i.id == *id) {
            return Err(format!("there is no row {id}; nothing was changed"));
        }
    }
    for it in ledger.items.iter_mut().filter(|i| wanted.contains(&i.id)) {
        it.status = status;
        if status == Status::Open {
            it.snoozed_until = None;
        }
        println!(
            "[{}] {} — {}",
            it.id,
            it.merchant,
            match status {
                Status::Done => "done",
                Status::Dismissed => "dismissed",
                Status::Open => "open again",
            }
        );
    }
    store::save(&home, &ledger)?;
    Ok(0)
}

fn run(args: &[String]) -> Result<u8, String> {
    let Some(cmd) = args.first() else {
        println!("{HELP}");
        return Ok(0);
    };
    let rest = &args[1..];
    match cmd.as_str() {
        "help" | "--help" | "-h" => {
            println!("{HELP}");
            Ok(0)
        }
        "where" => {
            println!("{}", store::home()?.display());
            Ok(0)
        }
        "ingest" => {
            let src = rest.first().ok_or("give a JSON file, or - for standard input")?;
            let mut text = String::new();
            if src == "-" {
                std::io::stdin().read_to_string(&mut text).map_err(|e| e.to_string())?;
            } else {
                text = std::fs::read_to_string(src).map_err(|e| format!("{src} could not be read: {e}"))?;
            }
            let values: Vec<serde_json::Value> = serde_json::from_str(&text).map_err(|e| format!("the input is not a JSON list of rows: {e}"))?;
            // Rows are read one at a time so one malformed row does not stop the others.
            let mut rows = Vec::new();
            let mut malformed = Vec::new();
            for (i, v) in values.into_iter().enumerate() {
                match serde_json::from_value::<Incoming>(v) {
                    Ok(r) => rows.push((i + 1, r)),
                    Err(e) => malformed.push((i + 1, e.to_string())),
                }
            }
            let home = store::home()?;
            let _held = store::lock(&home)?;
            let mut ledger = store::load(&home)?;
            let user = store::user_policies(&home)?;
            let now = today()?;
            let rep = ingest::ingest(&mut ledger, &rows, &user, now);
            store::save(&home, &ledger)?;
            let bad = rep.refused.len() + malformed.len();
            println!("added {}, updated {}, unchanged {}, refused {bad}", rep.added.len(), rep.updated.len(), rep.unchanged);
            for (n, why) in malformed {
                println!("  row {n} refused: {why}");
            }
            for (n, why) in &rep.refused {
                println!("  row {n} refused: {why}");
            }
            for w in &rep.warnings {
                println!("  {w}");
            }
            for id in rep.added.iter().chain(rep.updated.iter()) {
                if let Some(it) = ledger.items.iter().find(|i| i.id == *id) {
                    println!("  [{}] {}", it.id, report::line(it, now));
                }
            }
            // 3 tells the scan that some rows did not go in.
            Ok(if bad == 0 { 0 } else { 3 })
        }
        "due" => {
            let days: i64 = match rest {
                [] => 7,
                [flag, n] if flag == "--days" => n.parse().map_err(|_| format!("\"{n}\" is not a number of days"))?,
                _ => return Err("usage: deadlines due [--days N]".into()),
            };
            let home = store::home()?;
            let ledger = store::load(&home)?;
            let now = today()?;
            let rows: Vec<_> = report::visible(&ledger, now)
                .into_iter()
                .filter(|it| match report::urgency(it, now) {
                    Urgency::Now | Urgency::Unknown => true,
                    Urgency::Passed | Urgency::Record => false,
                    _ => it.deadline.as_deref().and_then(|d| ingest::parse_date(d).ok()).is_some_and(|d| (d - now).num_days() <= days),
                })
                .collect();
            if rows.is_empty() {
                println!("Nothing due in the next {days} days.");
            }
            for it in rows {
                println!("[{}] {}", it.id, report::line(it, now));
            }
            Ok(0)
        }
        "today" => {
            let json = match rest {
                [] => false,
                [flag] if flag == "--json" => true,
                _ => return Err("usage: deadlines today [--json]".into()),
            };
            let ledger = store::load(&store::home()?)?;
            let now = today()?;
            let rows: Vec<_> = report::visible(&ledger, now).into_iter().filter(|it| report::this_week(it, now)).take(if json { 20 } else { 3 }).collect();
            if json {
                let rows: Vec<_> = rows
                    .iter()
                    .map(|it| serde_json::json!({ "text": report::short(it), "due": it.deadline.as_ref().unwrap_or(&it.event_date), "open": it.link }))
                    .collect();
                println!("{}", serde_json::Value::from(rows));
            } else if rows.is_empty() {
                println!("Nothing due in the next 7 days.");
            } else {
                rows.iter().for_each(|it| println!("[{}] {}, {}", it.id, report::short(it), report::when(it, now)));
            }
            Ok(0)
        }
        "digest" => {
            let home = store::home()?;
            let ledger = store::load(&home)?;
            let text = report::digest(&ledger, today()?);
            std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
            std::fs::write(home.join("digest.md"), &text).map_err(|e| format!("digest.md could not be written: {e}"))?;
            print!("{text}");
            Ok(0)
        }
        "list" => {
            let all = rest.iter().any(|a| a == "--all");
            let home = store::home()?;
            let ledger = store::load(&home)?;
            let now = today()?;
            for it in ledger.items.iter().filter(|i| all || i.status == Status::Open) {
                let st = match it.status {
                    Status::Open if report::hidden(it, now) => format!(" (snoozed until {})", it.snoozed_until.as_deref().unwrap_or("")),
                    Status::Open => String::new(),
                    Status::Done => " (done)".into(),
                    Status::Dismissed => " (dismissed)".into(),
                };
                println!("[{}] {}{st}", it.id, report::line(it, now));
            }
            Ok(0)
        }
        "show" => {
            let id = *ids(rest)?.first().unwrap();
            let ledger = store::load(&store::home()?)?;
            let it = ledger.items.iter().find(|i| i.id == id).ok_or(format!("there is no row {id}"))?;
            println!("{}", serde_json::to_string_pretty(it).map_err(|e| e.to_string())?);
            if let Some(c) = it.amount_cents {
                println!("amount: {}", money(c));
            }
            Ok(0)
        }
        "done" => set_status(rest, Status::Done),
        "dismiss" => set_status(rest, Status::Dismissed),
        "reopen" => set_status(rest, Status::Open),
        "snooze" => {
            let (id, date, past_ok) = match rest {
                [id, date] => (id, date, false),
                [id, date, flag] if flag == "--past-deadline" => (id, date, true),
                _ => return Err("usage: deadlines snooze <id> <YYYY-MM-DD> [--past-deadline]".into()),
            };
            let id = ids(std::slice::from_ref(id))?[0];
            let until = ingest::parse_date(date)?;
            let home = store::home()?;
            let _held = store::lock(&home)?;
            let mut ledger = store::load(&home)?;
            let it = ledger.items.iter_mut().find(|i| i.id == id).ok_or(format!("there is no row {id}"))?;
            // Hiding a row until after its own deadline would hide it until it no longer matters.
            if let Some(d) = it.deadline.as_deref().and_then(|d| ingest::parse_date(d).ok())
                && until > d
                && !past_ok
            {
                return Err(format!("row {id}'s deadline is {d}, before {until}; add --past-deadline if that is what you want"));
            }
            it.snoozed_until = Some(until.to_string());
            println!("[{id}] {} hidden until {until}", it.merchant);
            store::save(&home, &ledger)?;
            Ok(0)
        }
        "undo" => {
            println!("{}", store::undo(&store::home()?)?);
            Ok(0)
        }
        "policies" => {
            let user = store::user_policies(&store::home()?)?;
            for p in &user {
                println!("{:<14} {:>3} days  {} (yours)", p.merchant, p.days, p.note);
            }
            for p in policy::defaults() {
                println!("{:<14} {:>3} days  {}", p.merchant, p.days, p.note);
            }
            println!("\nHoliday returns (the later of the two dates is used):");
            for h in holidays::HOLIDAYS {
                println!("{:<14} {} {} to {}: return by {}", h.merchant, if h.by_receipt { "received" } else { "bought" }, h.from, h.to, h.until);
                for e in h.exceptions {
                    let instead = match e.instead {
                        holidays::Instead::Until(d) => format!("return by {d}"),
                        holidays::Instead::Days(n) => format!("{n} days"),
                        holidays::Instead::Usual => "the usual window".to_string(),
                    };
                    println!("{:<14}   {}: {instead}", "", e.what);
                }
                println!("{:<14}   {}", "", h.source);
            }
            println!("\nThe shorter window is used when a store has two, so a guess is never later than the real deadline.");
            Ok(0)
        }
        "notify" => notify(rest),
        other => Err(format!("\"{other}\" is not a command; deadlines help lists them")),
    }
}

fn notify(rest: &[String]) -> Result<u8, String> {
    match rest.first().map(String::as_str) {
        Some("--register") => {
            println!("{}", toast::register()?);
            return Ok(0);
        }
        Some("--unregister") => {
            println!("{}", toast::unregister()?);
            return Ok(0);
        }
        Some("--status") => {
            println!("{}", if toast::registered()? { "registered: toasts can be shown" } else { "not registered: deadlines notify --register sets it up" });
            return Ok(0);
        }
        Some("--test") => {
            let t = report::Toast {
                title: toast::DISPLAY_NAME.into(),
                lines: vec!["Test: toasts work.".into(), "Nothing is due.".into()],
                reminder: false,
                ids: vec![],
            };
            return report_delivery(toast::deliver(&t));
        }
        Some(other) => return Err(format!("\"{other}\" is not a notify option")),
        None => {}
    }
    let home = store::home()?;
    let _held = store::lock(&home)?;
    let mut ledger = store::load(&home)?;
    let now = today()?;
    let rows = report::to_tell(&ledger, now);
    let Some(t) = report::compose(&rows, now) else {
        println!("Nothing to tell today.");
        return Ok(0);
    };
    for it in &rows {
        println!("[{}] {}", it.id, report::line(it, now));
    }
    let delivery = toast::deliver(&t);
    if let Delivery::Sent(_) = delivery {
        let stamp = now.to_string();
        for it in ledger.items.iter_mut().filter(|i| t.ids.contains(&i.id)) {
            it.told_on = Some(stamp.clone());
        }
        store::save(&home, &ledger)?;
    }
    report_delivery(delivery)
}

fn report_delivery(d: Delivery) -> Result<u8, String> {
    match d {
        Delivery::Sent(how) => {
            println!("toast: {how}");
            Ok(0)
        }
        Delivery::NotSetUp => {
            println!("toast: not sent, toasts are not set up (deadlines notify --register)");
            Ok(4)
        }
        Delivery::Failed(e) => Err(format!("toast failed: {e}")),
    }
}
