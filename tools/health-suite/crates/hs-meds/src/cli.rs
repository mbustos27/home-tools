//! Command line, the `meds` program: everything the window does, by typing. Works while the app runs: the tray reads the change at once.
//! Checks and wording come from the window's own code (the form, the settings ranges, the history lines), so both say the same.
use crate::domain::{Event, Kind, Limit, MedInfo, Status, drugs, fmt, limit_amount, local, local_date, timeparse};
use crate::engine::{Core, FakeNotifier};
use crate::store::{Settings, StoreError, copies};
use jiff::Timestamp;
use std::path::{Path, PathBuf};

pub const USAGE: &str = "\
Doses
  meds list                                medications, next due, last dose, ingredient totals
  meds today [--json]                      doses due now or within 12 hours, at most three
  meds log NAME [--at \"8:00 AM\"] [--date 12/14] [--skip]
                                           a dose taken (or skipped) now, at a time, or on an earlier day
  meds snooze NAME                         quiet the reminder of a dose that is due
  meds undo [NAME | --id N]                take back the last entry made, NAME's last, or one from the history
  meds history [NAME] [--days N]           logged and not logged doses (14 days unless --days)

Medications
  meds search TEXT                         find a medication in the bundled list
  meds add [NAME] [--rx CODE] [--dose TEXT] [--per-dose N] [--on-hand N] [--note TEXT]
           (--times \"8:00 AM, 8:00 PM\" | --every HOURS | --as-needed [--gap HOURS] [--max N])
  meds edit NAME [--name NEW] [any option of add except --rx] [--unlink]
                                           changes only what you give; \"\" empties a field
  meds edit NAME --on-hand N                count what you have now; taken doses come off it
  meds link NAME --rx CODE [--per-dose N]  use a list entry for ingredient totals (edit --unlink undoes it)
  meds remove NAME [--yes]                 stop tracking; the history stays

Settings and data
  meds settings [--repeat-minutes N] [--repeat-times N] [--snooze-minutes N] [--start-with-windows on|off]
                                           show the settings, or change the ones given
  meds limit INGREDIENT AMOUNT|none [--unit UNIT]
                                           your own limit for 24 hours
  meds backup [--to FOLDER]                save a copy (Documents unless --to); it opens with your recovery code
  meds restore [WEEKDAY | FILE] [--yes]    the app keeps a copy for each weekday; this lists them, or puts one in place
  meds notifications                       open the Windows notification settings
  meds quit                                stop the app and its reminders

Dates: 12/14 (the last one), 2026-12-14, yesterday. The recovery code is shown only in the app, under Settings.
Each also takes --data DIR.";

/// What a command needs from Windows, so tests can stand in for it.
pub trait Os {
    fn autostart(&self) -> bool;
    fn set_autostart(&self, on: bool) -> Result<(), String>;
    fn backup_dir(&self) -> PathBuf;
    fn open_notification_settings(&self);
    /// Tells the running app to quit. False when it is not running.
    fn quit(&self) -> bool;
}

struct Windows {
    /// `--data` was given: "Start with Windows" always uses the default folder, so it is refused.
    other_data: bool,
}

impl Windows {
    /// The app this program belongs to: hs-meds.exe in the same folder.
    fn app() -> Option<PathBuf> {
        Some(std::env::current_exe().ok()?.with_file_name("hs-meds.exe"))
    }
}

impl Os for Windows {
    fn autostart(&self) -> bool {
        Self::app().is_some_and(|a| crate::shell::autostart_on_for(&a))
    }
    fn set_autostart(&self, on: bool) -> Result<(), String> {
        if self.other_data {
            return Err("Start with Windows uses the default data folder. Leave out --data.".into());
        }
        let app = Self::app().filter(|a| !on || a.exists()).ok_or("hs-meds.exe is not in the same folder as meds.exe.")?;
        crate::shell::set_autostart_for(&app, on)
    }
    fn backup_dir(&self) -> PathBuf {
        crate::shell::backup_dir()
    }
    fn open_notification_settings(&self) {
        crate::shell::open_notification_settings();
    }
    fn quit(&self) -> bool {
        crate::shell::tray::signal_quit()
    }
}

/// The whole program: reads `--data DIR` (default `%LOCALAPPDATA%\\health-suite`), opens the data, runs one command. Returns the exit code.
pub fn main(raw: Vec<String>) -> i32 {
    use crate::store::crypto::Dpapi;
    use crate::store::{Opened, Store};
    let (args, data) = match split_data(raw) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    if args.is_empty() || args[0] == "help" || args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return if args.is_empty() { 2 } else { 0 };
    }
    if args[0] == "search" {
        println!("{}", search(&args[1..].join(" ")));
        return 0;
    }
    let os = Windows { other_data: data.is_some() };
    let dir = data.unwrap_or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default().join("health-suite"));
    let path = dir.join("meds.db");
    if args[0] == "restore" {
        return match restore(&args[1..], &path, Timestamp::now()) {
            Ok((out, wrote)) => {
                println!("{out}");
                if wrote {
                    crate::shell::tray::signal_sync();
                }
                0
            }
            Err(e) => {
                eprintln!("{e}");
                2
            }
        };
    }
    if !path.exists() && copies::list(&path).is_empty() {
        eprintln!("No data at {}. Open the Medications app once first.", path.display());
        return 1;
    }
    let mut core = match Store::open(&path, &Dpapi) {
        Ok(Opened::Ready { store, .. }) => match Core::new(store, crate::shell::tz::local()) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("The data could not be read: {e}{}", way_back(&e, &path));
                return 1;
            }
        },
        Ok(Opened::Locked(_)) => {
            eprintln!("The data is locked to another Windows account. Open the Medications app and enter the recovery code first.");
            return 1;
        }
        Err(e) => {
            eprintln!("The data file could not be opened: {e}{}", way_back(&e, &path));
            return 1;
        }
    };
    if let Err(e) = core.store().keep_day_copy(&path, &core.tz, Timestamp::now()) {
        eprintln!("Today's copy was not made: {e}");
    }
    match run(&args, &mut core, Timestamp::now(), &os) {
        Ok((out, wrote)) => {
            println!("{out}");
            if wrote {
                crate::shell::tray::signal_sync();
            }
            0
        }
        Err(e) => {
            eprintln!("{e}");
            2
        }
    }
}

/// Takes `--data DIR` out of the arguments. A `--data` with no folder is an error, never the default data.
fn split_data(raw: Vec<String>) -> Result<(Vec<String>, Option<PathBuf>), String> {
    let mut args = Vec::new();
    let mut data = None;
    let mut it = raw.into_iter();
    while let Some(a) = it.next() {
        if a == "--data" {
            data = Some(it.next().filter(|d| !d.trim().is_empty()).map(PathBuf::from).ok_or("--data needs a folder")?);
        } else {
            args.push(a);
        }
    }
    Ok((args, data))
}

/// Runs one command. Returns what to print, or the problem. `wrote` is true when the data changed.
pub fn run(args: &[String], core: &mut Core, now: Timestamp, os: &dyn Os) -> Result<(String, bool), String> {
    let (cmd, rest) = args.split_first().ok_or(USAGE)?;
    match cmd.as_str() {
        "search" => Ok((search(&rest.join(" ")), false)),
        "list" => options(rest, &[]).map(|_| (list(core, now), false)),
        "today" => today(rest, core, now).map(|s| (s, false)),
        "add" => add(rest, core, now).map(|s| (s, true)),
        "edit" => edit(rest, core, now).map(|s| (s, true)),
        "log" => log(rest, core, now).map(|s| (s, true)),
        "link" => link(rest, core, now).map(|s| (s, true)),
        "snooze" => snooze(rest, core, now).map(|s| (s, true)),
        "undo" => undo(rest, core, now).map(|s| (s, true)),
        "remove" => remove(rest, core, now).map(|s| (s, true)),
        "history" => history(rest, core, now).map(|s| (s, false)),
        "settings" => settings(rest, core, os),
        "limit" => limit(rest, core).map(|s| (s, true)),
        "backup" => backup(rest, core, now, os).map(|s| (s, false)),
        "notifications" => options(rest, &[]).map(|_| {
            os.open_notification_settings();
            ("Opened the Windows notification settings.".to_string(), false)
        }),
        "quit" => {
            options(rest, &[]).map(|_| (if os.quit() { "The app was told to quit. Reminders stop." } else { "The app is not running." }.to_string(), false))
        }
        other => Err(format!("No command \"{other}\". See them with: meds --help")),
    }
}

/// Splits `--flag value` pairs from loose words. Flags without a value: --as-needed, --skip, --yes, --unlink. A flag the command
/// does not take is refused, so a typing mistake never logs or changes something else.
type Options = (Vec<String>, Vec<(String, String)>);

fn options(rest: &[String], takes: &[&str]) -> Result<Options, String> {
    let mut words = Vec::new();
    let mut opts = Vec::new();
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        if let Some(name) = a.strip_prefix("--") {
            if !takes.contains(&name) {
                return Err(format!("--{name} does not go with this command. See: meds --help"));
            }
            if opts.iter().any(|(n, _)| n == name) {
                return Err(format!("--{name} is given twice"));
            }
            if matches!(name, "as-needed" | "skip" | "yes" | "unlink") {
                opts.push((name.to_string(), String::new()));
            } else {
                let v = it.next().ok_or_else(|| format!("--{name} needs a value"))?;
                opts.push((name.to_string(), v.clone()));
            }
        } else {
            words.push(a.clone());
        }
    }
    Ok((words, opts))
}

fn opt<'a>(opts: &'a [(String, String)], name: &str) -> Option<&'a str> {
    opts.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
}

fn search(text: &str) -> String {
    let hits = drugs::search(text, 15);
    if hits.is_empty() {
        return format!("Nothing in the medication list matches \"{}\".", text.trim());
    }
    hits.iter().map(|d| format!("{:>8}  {}", d.rxcui, d.label())).collect::<Vec<_>>().join("\n")
}

/// The next three doses that are due or come due within 12 hours, soonest first. `--json` is for a launcher to show.
fn today(rest: &[String], core: &Core, now: Timestamp) -> Result<String, String> {
    let json = match rest {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => return Err("Use: meds today [--json]".into()),
    };
    let mut doses: Vec<(Timestamp, String)> = core
        .rows(now)
        .into_iter()
        .filter_map(|r| match r.status {
            Status::Due { due } | Status::Upcoming { due } if due.as_second() - now.as_second() <= 12 * 3600 => {
                let i = &r.med.info;
                Some((due, if i.dose.is_empty() { i.name.clone() } else { format!("{}, {}", i.name, i.dose) }))
            }
            _ => None,
        })
        .collect();
    doses.sort();
    doses.truncate(3);
    if json {
        let row =
            |(due, text): &(Timestamp, String)| serde_json::json!({ "text": text, "due": core.tz.to_datetime(*due).strftime("%Y-%m-%dT%H:%M").to_string() });
        return Ok(serde_json::Value::from(doses.iter().map(row).collect::<Vec<_>>()).to_string());
    }
    if doses.is_empty() {
        return Ok("No dose is due in the next 12 hours.".into());
    }
    Ok(doses.iter().map(|(due, text)| format!("{} · {text}", fmt::when(*due, now, &core.tz))).collect::<Vec<_>>().join("\n"))
}

fn list(core: &Core, now: Timestamp) -> String {
    let rows = core.rows(now);
    if rows.is_empty() {
        return "No medications yet.".into();
    }
    let tz = &core.tz;
    let mut out = Vec::new();
    for r in rows {
        let status = match r.status {
            Status::Due { due } => {
                let snoozed = core.snoozed_until(r.med.id, now).map(|u| format!(", snoozed until {}", fmt::when(u, now, tz))).unwrap_or_default();
                format!("due {} ({}){snoozed}", fmt::when(due, now, tz), fmt::relative(due, now))
            }
            Status::Upcoming { due } => format!("next {} ({})", fmt::when(due, now, tz), fmt::relative(due, now)),
            Status::NotStarted => "starts when the first dose is logged".into(),
            Status::Paused { .. } => "paused, no dose logged for over a day; starts again at the next one".into(),
            Status::AsNeeded { from: None, used, .. } => format!("within your limits now, {used} in 24 h"),
            Status::AsNeeded { from: Some(f), used, .. } => format!("your limits allow {}, {used} in 24 h", fmt::when(f, now, tz)),
        };
        let mut line = format!(
            "{}{} · {} · {status}",
            r.med.info.name,
            if r.med.info.dose.is_empty() { String::new() } else { format!(", {}", r.med.info.dose) },
            fmt::schedule(&r.med.info.schedule)
        );
        if let Some(l) = core.supply_left(r.med.id, now) {
            line.push_str(&format!(" · {}", fmt::supply(&l, now, tz).0));
        }
        if let Some(e) = &r.last {
            line.push_str(&format!(" · last {} {}", if e.kind == Kind::Taken { "taken" } else { "skipped" }, fmt::when(e.at, now, tz)));
        }
        out.push(line);
    }
    for (name, unit, total, limit) in core.ingredient_totals(now) {
        let u = drugs::unit_text(&unit);
        let mut line = format!("{name}: {} {u} in the last 24 h", drugs::amount_text(total));
        if let Some(l) = limit {
            line.push_str(&if total > l {
                format!(", over your limit of {} {u}", drugs::amount_text(l))
            } else {
                format!(" · your limit {} {u}", drugs::amount_text(l))
            });
        }
        out.push(line);
    }
    out.join("\n")
}

fn add(rest: &[String], core: &mut Core, now: Timestamp) -> Result<String, String> {
    let (words, opts) = options(rest, &["rx", "dose", "per-dose", "on-hand", "note", "times", "every", "as-needed", "gap", "max"])?;
    let mut form = crate::ui::form::Form::new();
    if let Some(code) = opt(&opts, "rx") {
        let d = code.parse().ok().and_then(drugs::by_rxcui).ok_or_else(|| format!("No medication with code {code}. Find codes with: meds search NAME"))?;
        form.pick(d);
    }
    if !words.is_empty() {
        form.name = words.join(" ");
    }
    if let Some(v) = opt(&opts, "dose") {
        form.dose = v.to_string();
    }
    if let Some(v) = opt(&opts, "per-dose") {
        form.per_dose = v.to_string();
    }
    if let Some(v) = opt(&opts, "on-hand") {
        form.on_hand = v.to_string();
    }
    if let Some(v) = opt(&opts, "note") {
        form.note = v.to_string();
    }
    use crate::ui::form::Kind as F;
    match (opt(&opts, "times"), opt(&opts, "every"), opt(&opts, "as-needed")) {
        (Some(t), None, None) => {
            form.kind = F::Times;
            form.times = t.split(',').map(|s| s.trim().to_string()).collect();
        }
        (None, Some(h), None) => {
            form.kind = F::Every;
            form.every_hours = h.to_string();
        }
        (None, None, Some(_)) => {
            form.kind = F::AsNeeded;
            form.gap_hours = opt(&opts, "gap").unwrap_or("").to_string();
            form.max_24 = opt(&opts, "max").unwrap_or("").to_string();
        }
        _ => return Err("Give one of --times, --every or --as-needed.".into()),
    }
    let info: MedInfo = form.check()?;
    let what = format!("Added {} · {}.", info.name, fmt::schedule(&info.schedule));
    core.add_med(&info, now).map_err(|e| e.to_string())?;
    Ok(what)
}

/// Changes only what is given; the rest stays. The window's own form checks the result.
fn edit(rest: &[String], core: &mut Core, now: Timestamp) -> Result<String, String> {
    use crate::ui::form::{Form, Kind as F};
    let (words, opts) = options(rest, &["name", "dose", "per-dose", "on-hand", "note", "times", "every", "as-needed", "gap", "max", "unlink"])?;
    let id = find(core, &words.join(" "))?;
    if opts.is_empty() {
        return Err("Say what to change, like: meds edit NAME --dose \"2 tablets\". See: meds --help".into());
    }
    let med = core.meds().iter().find(|m| m.id == id).expect("found above").clone();
    let mut form = Form::from_med(&med).with_left(core.supply_left(id, now).map(|l| l.left));
    if opt(&opts, "unlink").is_some() {
        form.picked = None;
        if form.on_hand.is_empty() {
            form.per_dose.clear();
        }
    }
    if let Some(v) = opt(&opts, "on-hand") {
        // a count given again, even the same number, is a new count from now
        form.on_hand = v.to_string();
        form.supply_was = None;
    }
    if opt(&opts, "per-dose").is_some() && form.picked.is_none() && form.on_hand.trim().is_empty() {
        return Err("--per-dose is used for ingredient totals and the supply count. Link a list entry (meds link NAME --rx CODE) or give --on-hand.".into());
    }
    for (name, field) in [("name", &mut form.name), ("dose", &mut form.dose), ("per-dose", &mut form.per_dose), ("note", &mut form.note)] {
        if let Some(v) = opt(&opts, name) {
            *field = v.to_string();
        }
    }
    match (opt(&opts, "times"), opt(&opts, "every"), opt(&opts, "as-needed")) {
        (None, None, None) => {}
        (Some(t), None, None) => {
            form.kind = F::Times;
            form.times = t.split(',').map(|s| s.trim().to_string()).collect();
        }
        (None, Some(h), None) => {
            form.kind = F::Every;
            form.every_hours = h.to_string();
        }
        (None, None, Some(_)) => form.kind = F::AsNeeded,
        _ => return Err("Give only one of --times, --every or --as-needed.".into()),
    }
    for (name, field) in [("gap", &mut form.gap_hours), ("max", &mut form.max_24)] {
        if let Some(v) = opt(&opts, name) {
            if form.kind != F::AsNeeded {
                return Err(format!("--{name} goes with --as-needed."));
            }
            *field = v.to_string();
        }
    }
    let info = form.check()?;
    if info == med.info {
        return Err(format!("{} already reads that way. Nothing changed.", med.info.name));
    }
    core.update_med(id, &info, now).map_err(|e| e.to_string())?;
    Ok(format!("Saved {}{} · {}.", info.name, if info.dose.is_empty() { String::new() } else { format!(", {}", info.dose) }, fmt::schedule(&info.schedule)))
}

/// Stops tracking, as the window does, after the same question: --yes is the answer.
fn remove(rest: &[String], core: &mut Core, now: Timestamp) -> Result<String, String> {
    let (words, opts) = options(rest, &["yes"])?;
    let id = find(core, &words.join(" "))?;
    let name = core.med(id).map(|m| m.info.name.clone()).unwrap_or_default();
    if opt(&opts, "yes").is_none() {
        return Err(format!(
            "Stop tracking {name}? It leaves the list and its reminders stop. Its history stays.\nNothing changed yet. To do it: meds remove \"{name}\" --yes"
        ));
    }
    core.archive_med(id, now, &mut FakeNotifier::default()).map_err(|e| e.to_string())?;
    Ok(format!("Stopped tracking {name}. Its history stays."))
}

/// What to do about a data file that does not open.
fn way_back(e: &StoreError, data: &Path) -> &'static str {
    if e.damaged() && !copies::list(data).is_empty() { "\nThe app has earlier copies. See them with: meds restore" } else { "" }
}

/// Lists the weekday copies, or puts one (or any backup file) in place of the data. Runs without opening the data, which may be damaged.
fn restore(rest: &[String], data: &Path, now: Timestamp) -> Result<(String, bool), String> {
    let (words, opts) = options(rest, &["yes"])?;
    let all = copies::list(data);
    let name = |c: &copies::DayCopy| c.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let when = |t| fmt::when(t, now, &crate::shell::tz::local());
    let Some(want) = words.first() else {
        if all.is_empty() {
            return Err("There are no copies yet. The app makes one each day it runs.".into());
        }
        let rows: Vec<String> = all.iter().map(|c| format!("  {:<10} {}", name(c), when(c.made))).collect();
        return Ok((format!("Copies, newest first:\n{}\nTo use one: meds restore {} --yes", rows.join("\n"), name(&all[0])), false));
    };
    let from = match all.iter().find(|c| name(c).eq_ignore_ascii_case(want)) {
        Some(c) => c.path.clone(),
        None if Path::new(want).is_file() => PathBuf::from(want),
        None => return Err(format!("There is no copy or file named \"{want}\". See the copies with: meds restore")),
    };
    if opt(&opts, "yes").is_none() {
        return Err(format!(
            "Use {} instead of the data now? Doses logged after it was made are not in it. The file it replaces is kept.\nNothing changed yet. To do it: meds restore \"{want}\" --yes",
            from.display()
        ));
    }
    let old =
        copies::restore(data, &from, now).map_err(|e| format!("Nothing was put in place: {e}\nIf Medications is open, close it first with: meds quit"))?;
    Ok((format!("The copy is in place. The file it replaced is kept: {}", old.display()), true))
}

fn snooze(rest: &[String], core: &mut Core, now: Timestamp) -> Result<String, String> {
    let (words, _) = options(rest, &[])?;
    let id = find(core, &words.join(" "))?;
    let name = core.med(id).map(|m| m.info.name.clone()).unwrap_or_default();
    if !matches!(core.status_of(id, now), Some(Status::Due { .. })) {
        return Err(format!("{name} is not due, so there is no reminder to snooze."));
    }
    core.snooze(id, now, &mut FakeNotifier::default());
    // the app learns of a snooze only through the file
    let until = core.snoozed_until(id, now).filter(|u| core.store().snoozes().iter().any(|(m, _, s)| *m == id && *s == u.as_second()));
    match until {
        Some(u) => Ok(format!("Snoozed {name} until {}.", fmt::when(u, now, &core.tz))),
        None => Err("The snooze was not saved.".into()),
    }
}

/// Takes one entry back. Without a name or a number: the entry made last, whatever time it was for.
fn undo(rest: &[String], core: &mut Core, now: Timestamp) -> Result<String, String> {
    let (words, opts) = options(rest, &["id"])?;
    let name = words.join(" ");
    let event: Event = match (opt(&opts, "id"), name.trim()) {
        (Some(_), n) if !n.is_empty() => return Err("Give a name or --id, not both.".into()),
        (Some(n), _) => {
            let seq = n.trim().parse::<i64>().map_err(|_| "--id is a number from: meds history".to_string())?;
            core.event(seq).cloned().ok_or_else(|| format!("No entry {seq}, or it was already undone. See them with: meds history"))?
        }
        (None, "") => core.last_entry(None).cloned().ok_or("Nothing is logged.")?,
        (None, n) => {
            let id = find(core, n)?;
            core.last_entry(Some(id)).cloned().ok_or_else(|| format!("Nothing is logged for {}.", n))?
        }
    };
    if !core.undo(event.seq, now).map_err(|e| e.to_string())? {
        return Err("That entry was already undone.".into());
    }
    let name = core.med(event.med_id).map(|m| m.info.name.clone()).unwrap_or_default();
    Ok(format!("Undone: {name}, {} {}.", if event.kind == Kind::Taken { "taken" } else { "skipped" }, fmt::when(event.at, now, &core.tz)))
}

fn history(rest: &[String], core: &Core, now: Timestamp) -> Result<String, String> {
    let (words, opts) = options(rest, &["days"])?;
    let days = match opt(&opts, "days") {
        None => 14,
        Some(d) => d.trim().parse::<i64>().ok().filter(|d| (1..=3650).contains(d)).ok_or("--days is a number from 1 to 3650")?,
    };
    let name = words.join(" ").trim().to_lowercase();
    // a medication no longer tracked still has its history
    let named = |exact: bool| -> Vec<i64> {
        let fits = |n: String| if exact { n == name } else { n.starts_with(&name) };
        core.all_meds().iter().filter(|m| fits(m.info.name.to_lowercase())).map(|m| m.id).collect()
    };
    let ids = Some(named(true)).filter(|v| !v.is_empty()).unwrap_or_else(|| named(false));
    if !name.is_empty() && ids.is_empty() {
        return Err(format!("No medication named \"{}\".", words.join(" ").trim()));
    }
    let items: Vec<_> = core.history(crate::domain::add_secs(now, -days * crate::domain::DAY), now).into_iter().filter(|i| ids.contains(&i.med)).collect();
    if items.is_empty() {
        return Ok(format!("Nothing logged in the last {}.", if days == 1 { "day".to_string() } else { format!("{days} days") }));
    }
    let today = local_date(&core.tz, now);
    let mut day = None;
    let mut out = Vec::new();
    for i in &items {
        let d = local_date(&core.tz, i.at);
        if day != Some(d) {
            day = Some(d);
            let year = if d.year() == today.year() { String::new() } else { format!(", {}", d.year()) };
            out.push(format!("{}{year}", fmt::day(d, today)));
        }
        let id = i.seq.map(|s| format!("  (id {s})")).unwrap_or_default();
        out.push(format!("  {:>8}  {} · {}{id}", timeparse::fmt_time(core.tz.to_datetime(i.at).time()), i.name, i.what));
    }
    Ok(out.join("\n"))
}

fn settings(rest: &[String], core: &mut Core, os: &dyn Os) -> Result<(String, bool), String> {
    let (words, opts) = options(rest, &["repeat-minutes", "repeat-times", "snooze-minutes", "start-with-windows"])?;
    if let Some(w) = words.first() {
        return Err(format!("\"{w}\" is not a setting. See: meds --help"));
    }
    let number = |name: &str, range: std::ops::RangeInclusive<u32>, now: u32| match opt(&opts, name) {
        None => Ok(now),
        Some(v) => {
            v.trim().parse::<u32>().ok().filter(|n| range.contains(n)).ok_or_else(|| format!("--{name} is a number from {} to {}", range.start(), range.end()))
        }
    };
    let old = core.settings.clone();
    let new = Settings {
        repeat_minutes: number("repeat-minutes", Settings::REPEAT_MINUTES, old.repeat_minutes)?,
        max_repeats: number("repeat-times", Settings::MAX_REPEATS, old.max_repeats)?,
        snooze_minutes: number("snooze-minutes", Settings::SNOOZE_MINUTES, old.snooze_minutes)?,
        recovery_saved: old.recovery_saved,
    };
    let start = match opt(&opts, "start-with-windows").map(|v| v.trim().to_lowercase()).as_deref() {
        None => None,
        Some("on") => Some(true),
        Some("off") => Some(false),
        Some(_) => return Err("--start-with-windows is on or off".into()),
    };
    // everything is checked before anything is written
    if let Some(on) = start {
        os.set_autostart(on)?;
    }
    let wrote = new != old;
    if wrote {
        core.save_settings(new).map_err(|e| e.to_string())?;
    }
    let s = &core.settings;
    let mut out = vec![
        format!("Repeat an unanswered reminder every {} min, up to {} times", s.repeat_minutes, s.max_repeats),
        format!("Snooze for {} min", s.snooze_minutes),
        format!("Start with Windows: {}", if os.autostart() { "on" } else { "off" }),
    ];
    for (name, unit) in core.limit_ingredients() {
        let limit = core.limits.iter().find(|l| l.ingredient == name && l.unit == unit);
        out.push(match limit {
            Some(l) => format!("Your limit for {name}: {} {} in 24 h", drugs::amount_text(l.amount), drugs::unit_text(&unit)),
            None => format!("Your limit for {name}: none"),
        });
    }
    Ok((out.join("\n"), wrote))
}

/// Your own limit for one ingredient of a tracked medication. Every other limit stays.
fn limit(rest: &[String], core: &mut Core) -> Result<String, String> {
    let (words, opts) = options(rest, &["unit"])?;
    let Some((amount, name)) = words.split_last().filter(|(_, n)| !n.is_empty()) else {
        return Err("Give an ingredient and an amount, or none: meds limit INGREDIENT AMOUNT".into());
    };
    let name = name.join(" ").trim().to_lowercase();
    let amount = if amount.eq_ignore_ascii_case("none") {
        None
    } else {
        Some(limit_amount(amount).ok().flatten().ok_or_else(|| format!("\"{amount}\" is not an amount. Enter a number, or none.")))
    }
    .transpose()?;
    let all = core.limit_ingredients();
    if all.is_empty() {
        return Err("No medication here has ingredients from the list. Link one with: meds link NAME --rx CODE".into());
    }
    let unit = opt(&opts, "unit").map(|u| u.trim().to_lowercase());
    let of_unit: Vec<_> = all.iter().filter(|(_, u)| unit.as_ref().is_none_or(|w| drugs::unit_text(u).to_lowercase() == *w)).collect();
    let exact: Vec<_> = of_unit.iter().copied().filter(|(n, _)| *n == name).collect();
    let found: Vec<_> = if exact.is_empty() { of_unit.iter().copied().filter(|(n, _)| !name.is_empty() && n.starts_with(&name)).collect() } else { exact };
    let text = |v: &[&(String, String)]| v.iter().map(|(n, u)| format!("{n} ({})", drugs::unit_text(u))).collect::<Vec<_>>().join(", ");
    let (ingredient, unit) = match found.as_slice() {
        [one] => (*one).clone(),
        [] => return Err(format!("No ingredient \"{name}\" in your medications. They have: {}", text(&all.iter().collect::<Vec<_>>()))),
        many => return Err(format!("\"{name}\" matches {}. Use the full name, and --unit if needed.", text(many))),
    };
    let mut limits: Vec<Limit> = core.limits.iter().filter(|l| !(l.ingredient == ingredient && l.unit == unit)).cloned().collect();
    limits.extend(amount.map(|amount| Limit { ingredient: ingredient.clone(), unit: unit.clone(), amount }));
    core.save_limits(limits).map_err(|e| e.to_string())?;
    Ok(match amount {
        Some(a) => format!("Your limit for {ingredient}: {} {} in 24 h.", drugs::amount_text(a), drugs::unit_text(&unit)),
        None => format!("Your limit for {ingredient}: none."),
    })
}

fn backup(rest: &[String], core: &Core, now: Timestamp, os: &dyn Os) -> Result<String, String> {
    let (words, opts) = options(rest, &["to"])?;
    if !words.is_empty() {
        return Err("Name the folder with --to: meds backup --to FOLDER".into());
    }
    let dir = opt(&opts, "to").map(PathBuf::from).unwrap_or_else(|| os.backup_dir());
    core.store().backup_into(&dir, local_date(&core.tz, now))
}

/// A medication by its name: exact (any case), else the one name that starts with it.
fn find(core: &Core, name: &str) -> Result<i64, String> {
    let lower = name.trim().to_lowercase();
    if lower.is_empty() {
        return Err("Name the medication. See them with: meds list".into());
    }
    let exact: Vec<_> = core.meds().iter().filter(|m| m.info.name.to_lowercase() == lower).collect();
    let found: Vec<_> = if exact.is_empty() { core.meds().iter().filter(|m| m.info.name.to_lowercase().starts_with(&lower)).collect() } else { exact };
    match found.as_slice() {
        [m] => Ok(m.id),
        [] => Err(format!("No medication named \"{}\". See them with: meds list", name.trim())),
        many => Err(format!("\"{}\" matches {}. Use the full name.", name.trim(), many.iter().map(|m| m.info.name.as_str()).collect::<Vec<_>>().join(", "))),
    }
}

/// Links a medication to an entry in the medication list (for ingredient totals). Name, dose, schedule and history stay.
fn link(rest: &[String], core: &mut Core, now: Timestamp) -> Result<String, String> {
    let (words, opts) = options(rest, &["rx", "per-dose"])?;
    let name = words.join(" ");
    let code = opt(&opts, "rx").ok_or("Give the code: meds link NAME --rx CODE (codes come from meds search)")?;
    let d = code.parse().ok().and_then(drugs::by_rxcui).ok_or_else(|| format!("No medication with code {code}. Find codes with: meds search NAME"))?;
    let id = find(core, &name)?;
    let mut info = core.meds().iter().find(|m| m.id == id).expect("found above").info.clone();
    info.ingredients = d.ingredients.clone();
    info.rxcui = Some(d.rxcui);
    if let Some(n) = opt(&opts, "per-dose") {
        info.per_dose = Some(n.parse().ok().filter(|n: &f64| *n > 0.0).ok_or("--per-dose is a number like 1 or 2")?).filter(|n| *n != 1.0);
    }
    core.update_med(id, &info, now).map_err(|e| e.to_string())?;
    Ok(format!("Linked {} to {}.", info.name, d.label()))
}

fn log(rest: &[String], core: &mut Core, now: Timestamp) -> Result<String, String> {
    let (words, opts) = options(rest, &["at", "date", "skip"])?;
    let name = words.join(" ");
    if name.trim().is_empty() {
        return Err("Name the medication: meds log NAME".into());
    }
    let id = find(core, &name)?;
    let at = match (opt(&opts, "at"), opt(&opts, "date")) {
        (None, None) => None,
        (None, Some(_)) => return Err("--date needs a time too: --at \"8:00 AM\"".into()),
        (Some(t), Some(d)) => {
            let day = timeparse::parse_past_date(d, local_date(&core.tz, now)).map_err(|e| e.to_string())?;
            let at = local(&core.tz, day, timeparse::parse_exact(t).map_err(|e| e.to_string())?);
            if at > now {
                return Err("That time has not happened yet.".into());
            }
            Some(at)
        }
        (Some(t), None) => {
            let t = timeparse::parse_exact(t).map_err(|e| e.to_string())?;
            let mut at = local(&core.tz, local_date(&core.tz, now), t);
            // a time later than now means yesterday ("11:30 PM" typed after midnight)
            if at > now {
                at = crate::domain::add_secs(at, -crate::domain::DAY);
            }
            Some(at)
        }
    };
    let kind = if opt(&opts, "skip").is_some() { Kind::Skipped } else { Kind::Taken };
    let seen = core.status_of(id, now);
    let seen = if matches!(seen, Some(Status::Due { .. })) && at.is_none() { seen } else { None };
    core.log(id, kind, at, seen, now, &mut FakeNotifier::default()).map(|l| l.text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::{at, core};
    use std::cell::Cell;

    #[derive(Default)]
    struct FakeOs {
        autostart: Cell<bool>,
        refuses: bool,
        running: bool,
        opened: Cell<bool>,
        dir: PathBuf,
    }

    impl Os for FakeOs {
        fn autostart(&self) -> bool {
            self.autostart.get()
        }
        fn set_autostart(&self, on: bool) -> Result<(), String> {
            if self.refuses {
                return Err("refused".into());
            }
            self.autostart.set(on);
            Ok(())
        }
        fn backup_dir(&self) -> PathBuf {
            self.dir.clone()
        }
        fn open_notification_settings(&self) {
            self.opened.set(true);
        }
        fn quit(&self) -> bool {
            self.running
        }
    }

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|a| a.to_string()).collect()
    }

    fn run(args: &[String], core: &mut Core, now: Timestamp) -> Result<(String, bool), String> {
        super::run(args, core, now, &FakeOs::default())
    }

    /// What a command prints.
    fn says(core: &mut Core, now: Timestamp, line: &[&str]) -> String {
        run(&args(line), core, now).map(|r| r.0).unwrap_or_else(|e| format!("ERR {e}"))
    }

    fn day(d: i8, h: i8, m: i8) -> Timestamp {
        local(&crate::engine::tests::pacific(), jiff::civil::date(2026, 12, d), jiff::civil::time(h, m, 0, 0))
    }

    #[test]
    fn add_from_the_list_then_log_then_list_shows_the_ingredient_total() {
        let mut c = core();
        let (out, wrote) = run(&args(&["add", "--rx", "209459", "--every", "6", "--per-dose", "2"]), &mut c, at(7, 0)).unwrap();
        assert_eq!(out, "Added Tylenol · Every 6 h from the last dose.");
        assert!(wrote);
        // options in either order give the same medication
        let mut c2 = core();
        run(&args(&["add", "--per-dose", "2", "--every", "6", "--rx", "209459"]), &mut c2, at(7, 0)).unwrap();
        assert_eq!(c.meds()[0].info, c2.meds()[0].info);
        assert_eq!(run(&args(&["log", "tylenol", "--at", "8:00 AM"]), &mut c, at(9, 0)).unwrap().0, "Logged Tylenol, 8:00 AM. Next: 2:00 PM.");
        let (list, wrote) = run(&args(&["list"]), &mut c, at(9, 0)).unwrap();
        assert!(!wrote);
        assert!(list.contains("acetaminophen: 1,000 mg in the last 24 h"), "{list}");
    }

    #[test]
    fn problems_name_what_to_do() {
        let mut c = core();
        assert_eq!(run(&args(&["add", "Med A"]), &mut c, at(7, 0)).unwrap_err(), "Give one of --times, --every or --as-needed.");
        assert_eq!(run(&args(&["log", "Med A"]), &mut c, at(7, 0)).unwrap_err(), "No medication named \"Med A\". See them with: meds list");
        assert!(run(&args(&["add", "--rx", "1", "--every", "6"]), &mut c, at(7, 0)).unwrap_err().starts_with("No medication with code 1."));
        assert_eq!(run(&args(&["add", "--every"]), &mut c, at(7, 0)).unwrap_err(), "--every needs a value");
        assert_eq!(search("zzzzqq"), "Nothing in the medication list matches \"zzzzqq\".");
    }

    #[test]
    fn link_adds_ingredients_and_keeps_name_dose_and_history() {
        let mut c = core();
        run(&args(&["add", "Med A", "--dose", "600 mg", "--every", "7"]), &mut c, at(7, 0)).unwrap();
        run(&args(&["log", "Med A", "--at", "8:00 AM"]), &mut c, at(9, 0)).unwrap();
        assert_eq!(run(&args(&["link", "med a", "--rx", "197806"]), &mut c, at(9, 0)).unwrap().0, "Linked Med A to Ibuprofen 600 mg oral tablet.");
        let info = &c.meds()[0].info;
        assert_eq!((info.name.as_str(), info.dose.as_str()), ("Med A", "600 mg"));
        assert!(run(&args(&["list"]), &mut c, at(9, 0)).unwrap().0.contains("ibuprofen: 600 mg in the last 24 h"), "a dose logged before linking counts");
        assert_eq!(run(&args(&["link", "Med A"]), &mut c, at(9, 0)).unwrap_err(), "Give the code: meds link NAME --rx CODE (codes come from meds search)");
    }

    /// --on-hand in either place on the line, taken doses come off it, and giving a count again starts over.
    #[test]
    fn on_hand_counts_down_and_a_new_count_starts_over() {
        let mut c = core();
        run(&args(&["add", "--on-hand", "10", "Med A", "--times", "8:00 AM"]), &mut c, at(7, 0)).unwrap();
        let mut c2 = core();
        run(&args(&["add", "Med A", "--times", "8:00 AM", "--on-hand", "10"]), &mut c2, at(7, 0)).unwrap();
        assert_eq!(c.meds()[0].info, c2.meds()[0].info);
        run(&args(&["log", "Med A"]), &mut c, at(8, 5)).unwrap();
        assert!(says(&mut c, at(9, 0), &["list"]).contains(" · 9 on hand · about 9 days at this schedule, to Fri Dec 25"));
        assert!(says(&mut c, at(9, 0), &["edit", "Med A", "--on-hand", "30"]).starts_with("Saved Med A"));
        assert!(says(&mut c, at(9, 0), &["list"]).contains(" · 30 on hand · about 30 days"));
        assert_eq!(says(&mut c, at(9, 0), &["edit", "Med A", "--on-hand", "x"]), "ERR On hand: enter a count like 30, or leave it empty.");
    }

    #[test]
    fn a_time_later_than_now_is_yesterday() {
        let mut c = core();
        run(&args(&["add", "Med A", "--every", "6"]), &mut c, at(0, 0)).unwrap();
        let out = run(&args(&["log", "Med A", "--at", "11:30 PM"]), &mut c, at(0, 30)).unwrap().0;
        assert_eq!(out, "Logged Med A, Yesterday 11:30 PM. Next: 5:30 AM.");
    }

    #[test]
    fn an_older_dose_is_logged_by_date_and_time_in_either_order_and_never_in_the_future() {
        for line in [["log", "med a", "--date", "12/14", "--at", "8:10 AM"], ["log", "med a", "--at", "8:10 AM", "--date", "2026-12-14"]] {
            let mut c = core();
            says(&mut c, day(10, 0, 0), &["add", "Med A", "--times", "8:00 AM"]);
            assert_eq!(says(&mut c, at(9, 0), &line), "Logged Med A, Mon Dec 14, 8:10 AM. Still open: 8:00 AM.");
            let h = says(&mut c, at(9, 0), &["history"]);
            assert!(h.contains("Mon Dec 14\n   8:10 AM  Med A · Taken · for Mon Dec 14, 8:00 AM  (id 1)"), "{h}");
        }
        let mut c = core();
        says(&mut c, at(7, 0), &["add", "Med A", "--every", "6"]);
        for (line, want) in [
            (&["log", "Med A", "--date", "today", "--at", "9:30 AM"][..], "ERR That time has not happened yet."),
            (&["log", "Med A", "--date", "2026-12-17", "--at", "8:00 AM"], "ERR 2026-12-17 has not happened yet."),
            (&["log", "Med A", "--date", "12/14"], "ERR --date needs a time too: --at \"8:00 AM\""),
            (&["log", "Med A", "--date", "12/14", "--at", "8:00"], "ERR \"8:00\" has no AM or PM. Add AM or PM."),
            (&["log", "Med A", "--dat", "12/14"], "ERR --dat does not go with this command. See: meds --help"),
        ] {
            assert_eq!(says(&mut c, at(9, 0), line), want);
        }
        assert_eq!(says(&mut c, at(9, 0), &["history"]), "Nothing logged in the last 14 days.", "nothing was logged by the refused ones");
    }

    #[test]
    fn undo_takes_the_last_entry_made_or_the_one_named() {
        let mut c = core();
        says(&mut c, at(0, 0), &["add", "Med A", "--every", "6"]);
        says(&mut c, at(0, 0), &["add", "Med B", "--every", "6"]);
        assert_eq!(says(&mut c, at(1, 0), &["undo"]), "ERR Nothing is logged.");
        says(&mut c, at(9, 0), &["log", "Med B", "--at", "8:00 AM"]);
        says(&mut c, at(9, 0), &["log", "Med A", "--at", "8:30 AM"]);
        says(&mut c, at(9, 0), &["log", "Med A", "--at", "2:00 AM", "--skip"]);
        // the last one made, though its time is the earliest
        assert_eq!(says(&mut c, at(9, 0), &["undo"]), "Undone: Med A, skipped 2:00 AM.");
        assert_eq!(says(&mut c, at(9, 0), &["undo", "med b"]), "Undone: Med B, taken 8:00 AM.");
        assert_eq!(says(&mut c, at(9, 0), &["undo", "med b"]), "ERR Nothing is logged for med b.");
        assert_eq!(says(&mut c, at(9, 0), &["undo", "--id", "1"]), "ERR No entry 1, or it was already undone. See them with: meds history");
        assert_eq!(says(&mut c, at(9, 0), &["undo", "--id", "2"]), "Undone: Med A, taken 8:30 AM.");
        assert_eq!(says(&mut c, at(9, 0), &["undo", "Med A", "--id", "2"]), "ERR Give a name or --id, not both.");
    }

    #[test]
    fn today_has_what_is_due_and_what_comes_within_twelve_hours() {
        let mut c = core();
        assert_eq!(says(&mut c, at(8, 5), &["today"]), "No dose is due in the next 12 hours.");
        assert_eq!(says(&mut c, at(8, 5), &["today", "--json"]), "[]");
        says(&mut c, at(0, 0), &["add", "Med B", "--times", "7:00 PM"]);
        says(&mut c, at(0, 0), &["add", "Med A", "--dose", "1 tablet", "--times", "8:00 AM"]);
        says(&mut c, at(0, 0), &["add", "Med C", "--times", "9:00 PM"]);
        says(&mut c, at(0, 0), &["add", "Med D", "--as-needed"]);
        assert_eq!(says(&mut c, at(8, 5), &["today"]), "8:00 AM · Med A, 1 tablet\n7:00 PM · Med B");
        let v: serde_json::Value = serde_json::from_str(&says(&mut c, at(8, 5), &["today", "--json"])).unwrap();
        assert_eq!(v[0]["text"], "Med A, 1 tablet");
        assert!(v[0]["due"].as_str().unwrap().ends_with("T08:00") && v.as_array().unwrap().len() == 2, "{v}");
        says(&mut c, at(8, 6), &["log", "med a"]);
        assert_eq!(says(&mut c, at(8, 7), &["today"]), "7:00 PM · Med B");
        assert_eq!(says(&mut c, at(8, 7), &["today", "json"]), "ERR Use: meds today [--json]");
    }

    #[test]
    fn snooze_needs_a_due_dose_and_shows_in_the_list() {
        let mut c = core();
        says(&mut c, at(0, 0), &["add", "Med A", "--times", "8:00 AM"]);
        assert_eq!(says(&mut c, at(7, 0), &["snooze", "Med A"]), "ERR Med A is not due, so there is no reminder to snooze.");
        assert_eq!(says(&mut c, at(8, 5), &["snooze", "med a"]), "Snoozed Med A until 8:15 AM.");
        assert!(says(&mut c, at(8, 6), &["list"]).contains("due 8:00 AM (6 min ago), snoozed until 8:15 AM"));
        assert!(!says(&mut c, at(8, 16), &["list"]).contains("snoozed"));
        assert_eq!(says(&mut c, at(8, 5), &["snooze"]), "ERR Name the medication. See them with: meds list", "never the only one there is");
    }

    #[test]
    fn edit_changes_only_what_is_given_in_either_order() {
        let mut seen = Vec::new();
        for line in [["edit", "med a", "--dose", "2 tablets", "--times", "9 AM, 9 PM"], ["edit", "med a", "--times", "9 AM, 9 PM", "--dose", "2 tablets"]] {
            let mut c = core();
            says(&mut c, at(7, 0), &["add", "Med A", "--dose", "1 tablet", "--note", "With food", "--every", "6"]);
            says(&mut c, at(8, 0), &["log", "Med A"]);
            assert_eq!(says(&mut c, at(9, 0), &line), "Saved Med A, 2 tablets · 9:00 AM, 9:00 PM.");
            assert_eq!(c.meds()[0].info.note, "With food");
            assert!(says(&mut c, at(9, 0), &["history"]).contains("8:00 AM  Med A · Taken"));
            seen.push(c.meds()[0].info.clone());
        }
        assert_eq!(seen[0], seen[1]);
        let mut c = core();
        says(&mut c, at(7, 0), &["add", "Med A", "--as-needed", "--gap", "4", "--max", "4"]);
        assert_eq!(says(&mut c, at(7, 0), &["edit", "Med A", "--max", "3"]), "Saved Med A · As needed, 4 h apart, up to 3 in 24 h.");
        assert_eq!(says(&mut c, at(7, 0), &["edit", "Med A", "--gap", ""]), "Saved Med A · As needed, up to 3 in 24 h.");
        assert_eq!(says(&mut c, at(7, 0), &["edit", "Med A", "--every", "8", "--gap", "4"]), "ERR --gap goes with --as-needed.");
        assert_eq!(says(&mut c, at(7, 0), &["edit", "Med A", "--name", ""]), "ERR Enter a name.");
        assert_eq!(says(&mut c, at(7, 0), &["edit", "Med A", "--times", "8"]), "ERR Time 1: \"8\" has no AM or PM. Add AM or PM.");
        assert!(says(&mut c, at(7, 0), &["edit", "Med A"]).starts_with("ERR Say what to change"));
        assert!(says(&mut c, at(7, 0), &["edit", "Med A", "--per-dose", "2"]).starts_with("ERR --per-dose is used for ingredient totals and the supply count"));
        assert_eq!(says(&mut c, at(7, 0), &["edit", "Med A", "--name", "Med Z"]), "Saved Med Z · As needed, up to 3 in 24 h.");
        says(&mut c, at(7, 0), &["link", "Med Z", "--rx", "197806"]);
        assert_eq!(c.limit_ingredients().len(), 1);
        says(&mut c, at(7, 0), &["edit", "Med Z", "--unlink"]);
        assert!(c.limit_ingredients().is_empty());
    }

    #[test]
    fn remove_asks_first_and_the_history_stays() {
        let mut c = core();
        says(&mut c, at(7, 0), &["add", "Med A", "--every", "6"]);
        says(&mut c, at(8, 0), &["log", "Med A"]);
        assert!(says(&mut c, at(9, 0), &["remove", "Med A"]).starts_with("ERR Stop tracking Med A? It leaves the list and its reminders stop."));
        assert_eq!(c.meds().len(), 1);
        assert_eq!(says(&mut c, at(9, 0), &["remove", "--yes", "med a"]), "Stopped tracking Med A. Its history stays.");
        assert_eq!(says(&mut c, at(9, 0), &["list"]), "No medications yet.");
        assert!(says(&mut c, at(9, 0), &["history", "med a"]).contains("8:00 AM  Med A · Taken"));
    }

    #[test]
    fn history_is_the_windows_list_with_numbers_for_undo() {
        let mut c = core();
        says(&mut c, day(1, 0, 0), &["add", "Med A", "--times", "8:00 AM"]);
        says(&mut c, day(1, 0, 0), &["add", "Med B", "--every", "6"]);
        says(&mut c, at(9, 0), &["log", "Med A", "--at", "8:05 AM"]);
        says(&mut c, at(9, 0), &["log", "Med B", "--at", "8:30 AM"]);
        assert_eq!(
            says(&mut c, at(9, 0), &["history", "--days", "2"]),
            "Today\n   8:30 AM  Med B · Taken  (id 2)\n   8:05 AM  Med A · Taken · for 8:00 AM  (id 1)\nYesterday\n   8:00 AM  Med A · Not logged"
        );
        assert!(!says(&mut c, at(9, 0), &["history", "med b"]).contains("Med A"));
        assert_eq!(says(&mut c, at(9, 0), &["history", "zzz"]), "ERR No medication named \"zzz\".");
        assert_eq!(says(&mut c, at(9, 0), &["history", "--days", "0"]), "ERR --days is a number from 1 to 3650");
    }

    #[test]
    fn settings_show_change_and_check_everything_before_writing() {
        let mut c = core();
        let os = FakeOs::default();
        let (out, wrote) = super::run(&args(&["settings"]), &mut c, at(9, 0), &os).unwrap();
        assert_eq!((out.as_str(), wrote), ("Repeat an unanswered reminder every 10 min, up to 6 times\nSnooze for 10 min\nStart with Windows: off", false));
        for line in [["--snooze-minutes", "15", "--start-with-windows", "on"], ["--start-with-windows", "on", "--snooze-minutes", "15"]] {
            let (mut c, os) = (core(), FakeOs::default());
            let (out, wrote) = super::run(&[args(&["settings"]), args(&line)].concat(), &mut c, at(9, 0), &os).unwrap();
            assert!(wrote && out.contains("Snooze for 15 min\nStart with Windows: on"), "{out}");
        }
        let bad = |c: &mut Core, os: &FakeOs, line: &[&str]| super::run(&args(line), c, at(9, 0), os).unwrap_err();
        assert_eq!(bad(&mut c, &os, &["settings", "--start-with-windows", "on", "--snooze-minutes", "0"]), "--snooze-minutes is a number from 1 to 240");
        assert!(!os.autostart.get(), "a wrong number stops the whole command");
        let refuses = FakeOs { refuses: true, ..FakeOs::default() };
        assert_eq!(bad(&mut c, &refuses, &["settings", "--start-with-windows", "on", "--repeat-minutes", "5"]), "refused");
        assert_eq!(c.settings.repeat_minutes, 10);
        assert_eq!(bad(&mut c, &os, &["settings", "snooze", "5"]), "\"snooze\" is not a setting. See: meds --help");
    }

    #[test]
    fn a_limit_is_set_and_taken_off_and_the_others_stay() {
        let mut c = core();
        assert!(says(&mut c, at(7, 0), &["limit", "ibuprofen", "1200"]).starts_with("ERR No medication here has ingredients"));
        says(&mut c, at(7, 0), &["add", "--rx", "209459", "--every", "6"]);
        says(&mut c, at(7, 0), &["add", "--rx", "197806", "--every", "6"]);
        assert_eq!(says(&mut c, at(7, 0), &["limit", "ibuprofen", "1200"]), "Your limit for ibuprofen: 1,200 mg in 24 h.");
        assert_eq!(says(&mut c, at(7, 0), &["limit", "Acetamin", "3,000", "--unit", "mg"]), "Your limit for acetaminophen: 3,000 mg in 24 h.");
        assert_eq!(says(&mut c, at(7, 0), &["limit", "ibuprofen", "none"]), "Your limit for ibuprofen: none.");
        let s = says(&mut c, at(7, 0), &["settings"]);
        assert!(s.ends_with("Your limit for acetaminophen: 3,000 mg in 24 h\nYour limit for ibuprofen: none"), "{s}");
        for bad in ["-5", "0", "abc", ""] {
            assert!(says(&mut c, at(7, 0), &["limit", "ibuprofen", bad]).contains("is not an amount"), "{bad}");
        }
        assert_eq!(c.limits.len(), 1);
        assert!(says(&mut c, at(7, 0), &["limit", "aspirin", "5"]).ends_with("They have: acetaminophen (mg), ibuprofen (mg)"));
        assert!(says(&mut c, at(7, 0), &["limit", "5"]).starts_with("ERR Give an ingredient and an amount"));
    }

    #[test]
    fn backup_quit_and_notifications() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core();
        let os = FakeOs { dir: dir.path().join("Docs"), running: true, ..FakeOs::default() };
        for name in ["Medications backup 2026-12-16.db", "Medications backup 2026-12-16 (2).db"] {
            let (out, wrote) = super::run(&args(&["backup"]), &mut c, at(9, 0), &os).unwrap();
            assert_eq!((out, wrote), (format!("Saved {}. It opens with your recovery code.", os.dir.join(name).display()), false));
            assert!(os.dir.join(name).exists());
        }
        let to = dir.path().join("Other");
        super::run(&args(&["backup", "--to", to.to_str().unwrap()]), &mut c, at(9, 0), &os).unwrap();
        assert!(to.join("Medications backup 2026-12-16.db").exists());
        assert!(super::run(&args(&["backup", "Other"]), &mut c, at(9, 0), &os).is_err());
        assert!(super::run(&args(&["quit"]), &mut c, at(9, 0), &os).unwrap().0.starts_with("The app was told to quit."));
        assert_eq!(says(&mut c, at(9, 0), &["quit"]), "The app is not running.");
        super::run(&args(&["notifications"]), &mut c, at(9, 0), &os).unwrap();
        assert!(os.opened.get());
    }

    #[test]
    fn data_without_a_folder_is_refused_and_help_names_every_command() {
        assert_eq!(split_data(args(&["log", "Med A", "--data"])).unwrap_err(), "--data needs a folder");
        assert_eq!(split_data(args(&["--data", "X", "list"])).unwrap(), (args(&["list"]), Some(PathBuf::from("X"))));
        assert_eq!(split_data(args(&["list", "--data", "X"])).unwrap(), (args(&["list"]), Some(PathBuf::from("X"))));
        for cmd in "list log snooze undo history search add edit link remove settings limit backup restore notifications quit".split(' ') {
            assert!(USAGE.contains(&format!("\n  meds {cmd}")), "{cmd}");
        }
        assert_eq!(run(&args(&["lst"]), &mut core(), at(7, 0)).unwrap_err(), "No command \"lst\". See them with: meds --help");
    }
}
