//! The command line shared by `buy-personal` and `buy-business`.

use crate::edition::Edition;
use crate::ledger::{Entry, Event, Ledger};
use crate::links;
use crate::model::Setup;
use crate::report;
use crate::rules;
use crate::source::{self, Source, Status};
use std::path::{Path, PathBuf};

const PERSONAL_SETUP: &str = include_str!("../../../examples/personal-setup.toml");
const BUSINESS_SETUP: &str = include_str!("../../../examples/business-setup.toml");

fn usage(e: Edition) -> String {
    let p = e.program();
    format!(
        "{p} {ver}: what does this purchase need before it works with what I own?\n\
         Works offline. Never signs in, never adds to cart, never buys.\n\n\
         Usage:\n  \
           {p} init                      create setup.toml in the data folder (never overwrites)\n  \
           {p} where                     print the data folder\n  \
           {p} check <item.json> [--json] [--no-save]\n                              \
                                         check an item against your setup and ledger\n  \
           {p} paste [file.txt] [--url U] [--out item.json]\n                              \
                                         check a listing from its copied text (no file: read from a pipe)\n  \
           {p} bought <title> [--kind K] [--qty N] [--price P] [--asin A] [--model M] [--note T]\n  \
           {p} returned <title> [same options]\n  \
           {p} used <title> [same options]   fitted somewhere else, so no longer spare\n  \
           {p} owned                     gear from setup.toml plus accessories from the ledger\n  \
           {p} history                   the ledger, oldest first\n  \
           {p} link <url>                clean a product link (drops tracking and affiliate tags)\n  \
           {p} sources                   where item facts can come from\n  \
           {p} ui                        open the buy-check window in your browser\n  \
           {p} autostart on|off|status   run buy-check in the background whenever Windows starts\n  \
           {p} detect [--apply]          read this PC's motherboard and fill in its ports\n  \
           {p} ebay help                 search eBay and turn a listing into an item file (needs your eBay developer keys)\n",
        ver = env!("CARGO_PKG_VERSION")
    )
}

pub fn main(edition: Edition) -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(edition, &args) {
        Ok(text) => {
            print!("{text}");
            0
        }
        Err(e) => {
            eprintln!("{}: {e}", edition.program());
            2
        }
    }
}

/// Runs one command and returns what to print. Kept separate from `main` for tests.
pub fn run(edition: Edition, args: &[String]) -> Result<String, String> {
    let Some(cmd) = args.first() else {
        return Ok(usage(edition));
    };
    let rest = &args[1..];
    let dir = edition.data_dir()?;
    match cmd.as_str() {
        "help" | "-h" | "--help" => Ok(usage(edition)),
        "where" => Ok(format!("{}\n", dir.display())),
        "init" => init(edition, &dir),
        "check" => check(edition, &dir, rest),
        "paste" => paste(edition, &dir, rest),
        "bought" => record(&dir, Event::Bought, rest),
        "returned" => record(&dir, Event::Returned, rest),
        "used" => record(&dir, Event::Used, rest),
        "owned" => owned(&dir),
        "history" => history(&dir),
        "link" => {
            let url = rest.first().ok_or("link needs a URL")?;
            let c = links::clean(url)?;
            Ok(match c.note {
                Some(n) => format!("{}\n({n})\n", c.url),
                None => format!("{}\n", c.url),
            })
        }
        "sources" => Ok(sources()),
        other => Err(format!("unknown command {other:?}; run `{} help`", edition.program())),
    }
}

pub fn setup_path(dir: &Path) -> PathBuf {
    dir.join("setup.toml")
}

pub fn ledger_path(dir: &Path) -> PathBuf {
    dir.join("ledger.jsonl")
}

fn init(edition: Edition, dir: &Path) -> Result<String, String> {
    let path = setup_path(dir);
    if path.exists() {
        return Ok(format!("{} already exists; left it alone.\n", path.display()));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let text = match edition {
        Edition::Personal => PERSONAL_SETUP,
        Edition::Business => BUSINESS_SETUP,
    };
    // create_new: never overwrite, even if something appeared since the check above.
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("can't create {}: {e}", path.display()))?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    Ok(format!("Created {}. Edit it to list your gear.\n", path.display()))
}

pub fn load_setup(dir: &Path) -> Result<Setup, String> {
    let path = setup_path(dir);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("no setup at {}; run `init` first", path.display())
        } else {
            format!("can't read {}: {e}", path.display())
        }
    })?;
    let mut setup = Setup::from_toml(text.trim_start_matches('\u{feff}'))?;
    // What `detect` read from this PC lives in its own file, written by the program.
    let hw = dir.join("hardware.toml");
    match std::fs::read_to_string(&hw) {
        // A broken hardware.toml mustn't stop every check: note it and go on without it.
        Ok(t) => match crate::model::Hardware::from_toml(t.trim_start_matches('\u{feff}')) {
            Ok(h) => setup.hardware = Some(h),
            Err(e) => setup.hardware_error = Some(format!("{e}; use Detect again to rewrite it")),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("can't read {}: {e}", hw.display())),
    }
    Ok(setup)
}

fn check(edition: Edition, dir: &Path, rest: &[String]) -> Result<String, String> {
    let mut file = None;
    let mut json = false;
    let mut save = true;
    for a in rest {
        match a.as_str() {
            "--json" => json = true,
            "--no-save" => save = false,
            f if !f.starts_with("--") && file.is_none() => file = Some(f.to_string()),
            other => return Err(format!("check: unexpected {other:?}")),
        }
    }
    let file = file.ok_or("check needs an item file")?;
    let item = source::ItemFile.load(&file)?;
    let setup = load_setup(dir)?;
    let ledger = Ledger::load(&ledger_path(dir))?;
    let out = rules::check(edition, &item, &setup, &ledger);
    let today = crate::date::today();
    let md = report::markdown(edition, &item, &out, &today);

    let mut saved = String::new();
    if save {
        let path = save_check(dir, &item, &out, &md)?;
        saved = format!("\n(Saved {})\n", path.display());
    }

    if json {
        let value = serde_json::json!({
            "edition": edition.slug(),
            "date": today,
            "item": item,
            "needs": out.needs,
            "findings": out.findings,
            "blocked": out.has_blocker(),
            "landed": out.landed(&item),
            "landed_is_partial": out.landed_is_partial(&item),
        });
        Ok(format!("{}\n", serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?))
    } else {
        Ok(format!("{md}{saved}"))
    }
}

/// Checks a listing from its pasted text. Saves nothing unless `--out` names a new item file.
fn paste(edition: Edition, dir: &Path, rest: &[String]) -> Result<String, String> {
    let (mut file, mut url, mut out_file) = (None, String::new(), None);
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        let mut value = |name: &str| it.next().cloned().ok_or(format!("{name} needs a value"));
        match a.as_str() {
            "--url" => url = value("--url")?,
            "--out" => out_file = Some(value("--out")?),
            f if !f.starts_with("--") && file.is_none() => file = Some(f.to_string()),
            other => return Err(format!("paste: unexpected {other:?}")),
        }
    }
    let bytes = match &file {
        Some(f) => std::fs::read(f).map_err(|e| format!("can't read {f}: {e}"))?,
        None => {
            use std::io::{IsTerminal, Read};
            if std::io::stdin().is_terminal() {
                return Err("paste needs a text file, or the listing's text from a pipe, e.g. Get-Clipboard | buy-personal paste".into());
            }
            let mut b = Vec::new();
            std::io::stdin().take(1_000_000).read_to_end(&mut b).map_err(|e| e.to_string())?;
            b
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let today = crate::date::today();
    let read = crate::paste::to_item(text.trim_start_matches('\u{feff}'), &url, &today)?;
    let setup = load_setup(dir)?;
    let ledger = Ledger::load(&ledger_path(dir))?;
    let out = rules::check(edition, &read.item, &setup, &ledger);
    let mut s = report::markdown(edition, &read.item, &out, &today);
    s.push_str("\n## Read from the text\n\n");
    for n in &read.notes {
        s.push_str(&format!("- {n}\n"));
    }
    if let Some(path) = out_file {
        use std::io::Write;
        let json = serde_json::to_string_pretty(&read.item).map_err(|e| e.to_string())?;
        // create_new: never replace an item file someone finished by hand.
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| format!("can't create {path}: {e}"))?;
        f.write_all(json.as_bytes()).map_err(|e| e.to_string())?;
        s.push_str(&format!("\n(Item file: {path})\n"));
    }
    Ok(s)
}

/// Saves a report (never replacing an earlier one) and records the recommended
/// accessories in the ledger. Returns the report's path.
pub fn save_check(dir: &Path, item: &crate::model::Item, out: &rules::Outcome, md: &str) -> Result<PathBuf, String> {
    let today = crate::date::today();
    let reports = dir.join("reports");
    std::fs::create_dir_all(&reports).map_err(|e| format!("can't create {}: {e}", reports.display()))?;
    let path = write_new(&reports, &format!("{today}-{}", report::slug(&item.title)), md)?;
    for n in &out.needs {
        Ledger::append(
            &ledger_path(dir),
            &Entry {
                date: today.clone(),
                event: Event::Recommended,
                title: n.label.clone(),
                kind: Some(n.kind.clone()),
                qty: n.qty,
                price: n.approx_each,
                asin: None,
                model: None,
                note: Some(format!("for {}", item.title)),
            },
        )?;
    }
    Ok(path)
}

fn record(dir: &Path, event: Event, rest: &[String]) -> Result<String, String> {
    let mut title = None;
    let mut entry = Entry {
        date: crate::date::today(),
        event,
        title: String::new(),
        kind: None,
        qty: 1,
        price: None,
        asin: None,
        model: None,
        note: None,
    };
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        let mut value = |name: &str| it.next().cloned().ok_or(format!("{name} needs a value"));
        match a.as_str() {
            "--kind" => entry.kind = Some(value("--kind")?),
            "--qty" => {
                let v = value("--qty")?;
                entry.qty = v.parse().ok().filter(|n| *n > 0).ok_or(format!("--qty must be a whole number above 0, got {v:?}"))?;
            }
            "--price" => {
                let v = value("--price")?;
                entry.price = Some(v.parse().ok().filter(|p: &f64| p.is_finite() && *p >= 0.0).ok_or(format!("--price must be a number, got {v:?}"))?);
            }
            "--asin" => entry.asin = Some(value("--asin")?),
            "--model" => entry.model = Some(value("--model")?),
            "--note" => entry.note = Some(value("--note")?),
            t if !t.starts_with("--") && title.is_none() => title = Some(t.to_string()),
            other => return Err(format!("unexpected {other:?}")),
        }
    }
    entry.title = title.filter(|t| !t.trim().is_empty()).ok_or("give the item's name, e.g. bought \"drive brackets\" --kind bracket-2.5-to-3.5 --qty 4")?;
    Ledger::append(&ledger_path(dir), &entry)?;
    let mut msg = format!("Recorded: {} {} × {}.\n", event_name(event), entry.qty, entry.title);
    match entry.kind.as_deref() {
        Some(k) if !rules::known_kind(k) => msg.push_str(&format!(
            "Note: {k:?} isn't an accessory kind the checks count, so it won't reduce what they recommend.\n"
        )),
        None => msg.push_str("Note: no --kind given, so the checks won't count it as an accessory.\n"),
        _ => {}
    }
    Ok(msg)
}

pub fn event_name(event: Event) -> &'static str {
    match event {
        Event::Recommended => "recommended",
        Event::Bought => "bought",
        Event::Returned => "returned",
        Event::Used => "used",
    }
}

/// Writes `<stem>.md`, or `<stem>-2.md`, `-3`… so an earlier report is never replaced.
pub fn write_new(dir: &Path, stem: &str, text: &str) -> Result<PathBuf, String> {
    use std::io::Write;
    for n in 1..1000 {
        let path = if n == 1 { dir.join(format!("{stem}.md")) } else { dir.join(format!("{stem}-{n}.md")) };
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(text.as_bytes()).map_err(|e| format!("can't write {}: {e}", path.display()))?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("can't write {}: {e}", path.display())),
        }
    }
    Err(format!("too many reports named {stem} in {}", dir.display()))
}

fn owned(dir: &Path) -> Result<String, String> {
    let setup = load_setup(dir)?;
    let ledger = Ledger::load(&ledger_path(dir))?;
    let mut s = String::from("From setup.toml:\n");
    for g in &setup.gear {
        s.push_str(&format!("  {} × {} ({})\n", g.qty, g.name, g.kind));
    }
    let mut kinds: Vec<&str> = ledger.entries.iter().filter_map(|e| e.kind.as_deref()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    let counted: Vec<_> = kinds.into_iter().map(|k| (k, ledger.owned_qty(k))).filter(|(_, n)| *n > 0).collect();
    if !counted.is_empty() {
        s.push_str("From the ledger (bought minus returned):\n");
        for (k, n) in counted {
            s.push_str(&format!("  {n} × {k}\n"));
        }
    }
    Ok(s)
}

fn history(dir: &Path) -> Result<String, String> {
    let ledger = Ledger::load(&ledger_path(dir))?;
    if ledger.entries.is_empty() {
        return Ok("The ledger is empty.\n".into());
    }
    let mut s = String::new();
    for e in &ledger.entries {
        let ev = event_name(e.event);
        let price = e.price.map(|p| format!(" ${p:.2}")).unwrap_or_default();
        let note = e.note.as_deref().map(|n| format!(" ({n})")).unwrap_or_default();
        s.push_str(&format!("{} {ev:<11} {} × {}{price}{note}\n", e.date, e.qty, e.title));
    }
    Ok(s)
}

fn sources() -> String {
    let mut s = String::new();
    for src in source::all() {
        let st = match src.status() {
            Status::Ready => "ready",
            Status::ViaCommand => "ready",
            Status::Planned => "planned",
            Status::ManualOnly => "manual only",
        };
        s.push_str(&format!("{:<28} {st:<12} {}\n", src.name(), src.note()));
    }
    s
}
