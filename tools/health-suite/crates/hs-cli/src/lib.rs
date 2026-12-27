//! The `hs` command. Everything it prints is built here, so the tests read the same lines the person sees.
use clap::{Args, Parser, Subcommand};
use hs_appts::{ApptStore, Details, Sealer, fmt_when, parse};
use hs_coverage::CoverStore;
use jiff::civil::DateTime;
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
#[command(name = "hs", version, about = "Health suite: appointments and coverage search. Data stays on this PC.")]
pub struct Cli {
    /// Where the data files live (default %LOCALAPPDATA%\health-suite, shared with hs-meds).
    #[arg(long, global = true, value_name = "DIR")]
    pub data: Option<PathBuf>,
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Appointments: add, list, remove, export to a calendar file.
    #[command(subcommand)]
    Appt(ApptCmd),
    /// Coverage: load your plan's Evidence of Coverage PDF and search it.
    #[command(subcommand)]
    Cover(CoverCmd),
}

#[derive(Subcommand, Debug)]
pub enum ApptCmd {
    /// Add a visit. Example: hs appt add --date 12/20 --time 3:30pm --what "Dermatology" --where "Bldg B"
    Add(AddArgs),
    /// Upcoming visits, soonest first, with their numbers.
    List {
        /// Include past visits.
        #[arg(long)]
        all: bool,
    },
    /// Read a visit from a pasted confirmation email or text. Copy the email, then: hs appt paste --clipboard
    /// Shows what it found; add --save to keep it. Any field can be given or corrected with the same flags as `add`.
    Paste(PasteArgs),
    /// Change a visit. Only the flags given change. Example: hs appt edit 3 --time 4pm
    Edit(EditArgs),
    /// Remove a visit by its number from `hs appt list`.
    Rm { number: i64 },
    /// Write upcoming visits to an .ics file that Windows Calendar, Outlook or Google Calendar can open.
    Export {
        #[arg(long, value_name = "FILE", default_value = "appointments.ics")]
        out: PathBuf,
        /// Include past visits.
        #[arg(long)]
        all: bool,
    },
}

#[derive(Args, Debug)]
pub struct AddArgs {
    /// 12/20, 2026-12-20, today, tomorrow.
    #[arg(long)]
    pub date: String,
    /// 3:30 PM, 330p, 15:30.
    #[arg(long)]
    pub time: String,
    /// What the visit is.
    #[arg(long)]
    pub what: String,
    /// Where it is, or "Video".
    #[arg(long = "where", default_value = "")]
    pub place: String,
    /// Length in minutes.
    #[arg(long, default_value_t = 30)]
    pub minutes: u32,
    #[arg(long, default_value = "")]
    pub notes: String,
}

#[derive(Args, Debug)]
pub struct PasteArgs {
    /// Read the text you copied. Without --clipboard or --file, text piped in is read.
    #[arg(long, conflicts_with = "file")]
    pub clipboard: bool,
    /// Read this file (UTF-8, or UTF-16 as Notepad's "Unicode" saves it).
    #[arg(long, value_name = "FILE")]
    pub file: Option<PathBuf>,
    /// Add the visit instead of only showing what was found.
    #[arg(long)]
    pub save: bool,
    #[arg(long)]
    pub date: Option<String>,
    #[arg(long)]
    pub time: Option<String>,
    #[arg(long)]
    pub what: Option<String>,
    #[arg(long = "where")]
    pub place: Option<String>,
    #[arg(long)]
    pub minutes: Option<u32>,
}

#[derive(Args, Debug)]
pub struct EditArgs {
    pub number: i64,
    #[arg(long)]
    pub date: Option<String>,
    #[arg(long)]
    pub time: Option<String>,
    #[arg(long)]
    pub what: Option<String>,
    #[arg(long = "where")]
    pub place: Option<String>,
    #[arg(long)]
    pub minutes: Option<u32>,
    #[arg(long)]
    pub notes: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum CoverCmd {
    /// Load a plan PDF. Loading again under the same name replaces it.
    Add {
        pdf: PathBuf,
        /// Name to show in results (default: the file name).
        #[arg(long)]
        name: Option<String>,
    },
    /// Find the pages that mention every word. Example: hs cover search physical therapy
    Search {
        #[arg(required = true)]
        words: Vec<String>,
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// Show the whole text of one page. Example: hs cover page 2026-EOC 42
    Page { name: String, number: i64 },
    /// Loaded documents.
    List,
    /// Remove a loaded document by name.
    Rm { name: String },
}

/// What `run` needs from the outside world. The sealer is opened only for appointment commands.
pub struct Ctx<S, F: FnOnce() -> Result<S, String>> {
    /// Text for `appt paste` when neither --file nor --clipboard is given (the binary reads standard input).
    pub stdin: Option<String>,
    /// The copied text, for `appt paste --clipboard`; empty when what was copied is not text.
    pub clipboard: fn() -> Result<String, String>,
    pub data: PathBuf,
    pub now: DateTime,
    /// Export time for the calendar file, `YYYYMMDDTHHMMSSZ`.
    pub now_utc: String,
    pub sealer: F,
}

pub fn appts_path(data: &Path) -> PathBuf {
    data.join("appts.db")
}

pub fn cover_path(data: &Path) -> PathBuf {
    data.join("coverage.db")
}

pub fn run<S: Sealer, F: FnOnce() -> Result<S, String>>(cmd: Cmd, ctx: Ctx<S, F>) -> Result<String, String> {
    match cmd {
        Cmd::Appt(c) => {
            let sealer = (ctx.sealer)()?;
            let store = ApptStore::open(&appts_path(&ctx.data), sealer).map_err(|e| e.to_string())?;
            appt(c, &store, ctx.now, &ctx.now_utc, Input { stdin: ctx.stdin, clipboard: ctx.clipboard })
        }
        Cmd::Cover(c) => {
            let mut store = CoverStore::open(&cover_path(&ctx.data)).map_err(|e| e.to_string())?;
            cover(c, &mut store)
        }
    }
}

fn line(a: &hs_appts::Appt) -> String {
    let mut s = format!("{:>3}  {}  ({} min)  {}", a.id, fmt_when(a.start), a.minutes, a.details.what);
    if !a.details.place.is_empty() {
        s.push_str(&format!(" · {}", a.details.place));
    }
    s
}

fn opt_date(s: &Option<String>, today: jiff::civil::Date) -> Result<Option<jiff::civil::Date>, String> {
    s.as_deref().map(|s| parse::parse_date(s, today)).transpose().map_err(|e| e.to_string())
}

fn opt_time(s: &Option<String>) -> Result<Option<jiff::civil::Time>, String> {
    s.as_deref().map(parse::parse_time).transpose().map_err(|e| e.to_string())
}

fn check_minutes(m: u32) -> Result<u32, String> {
    if m == 0 { Err("--minutes must be at least 1.".into()) } else { Ok(m) }
}

/// Where `appt paste` gets its text without --file.
struct Input {
    stdin: Option<String>,
    clipboard: fn() -> Result<String, String>,
}

/// Text from a file or a pipe: UTF-8 with or without a byte order mark, or UTF-16LE with one. None when it is neither.
pub fn decode_text(bytes: &[u8]) -> Option<String> {
    if let Some(wide) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let (units, rest) = wide.as_chunks::<2>();
        return if rest.is_empty() { String::from_utf16(&units.iter().map(|u| u16::from_le_bytes(*u)).collect::<Vec<_>>()).ok() } else { None };
    }
    String::from_utf8(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes).to_vec()).ok()
}

fn paste<S: Sealer>(a: PasteArgs, store: &ApptStore<S>, now: DateTime, input: Input) -> Result<String, String> {
    let text = match &a.file {
        Some(f) => {
            let bytes = std::fs::read(f).map_err(|e| format!("{} could not be read: {e}", f.display()))?;
            decode_text(&bytes).ok_or_else(|| format!("{} could not be read: it is not UTF-8 or UTF-16 text.", f.display()))?
        }
        None if a.clipboard => (input.clipboard)()?,
        None => input.stdin.unwrap_or_default(),
    };
    if text.trim().is_empty() {
        return Err("No text to read. Copy the email, then run: hs appt paste --clipboard".into());
    }
    let f = hs_appts::paste::read(&text, now.date());
    let several = !f.candidates.is_empty();
    let (given_date, given_time) = (opt_date(&a.date, now.date())?, opt_time(&a.time)?);
    let date = given_date.or(f.date);
    // with several visits in the text, the time is the chosen date's own
    let left: Vec<_> = f.candidates.iter().filter(|c| date.is_none_or(|d| c.date == d)).collect();
    let one = if let [one] = left.as_slice() { Some(*one) } else { None };
    let time = given_time.or(if !several || date.is_none() { f.time } else { one.and_then(|c| c.time) });
    // one day with several times: the given time picks the visit, and with it the length of its range
    let picked = one.or_else(|| left.iter().copied().find(|c| date == Some(c.date) && c.time.is_some() && c.time == time));
    let length = f.minutes.or(picked.and_then(|c| c.minutes));
    let minutes = check_minutes(a.minutes.or(length).unwrap_or(30))?;
    let what = a.what.or(f.what).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let place = a.place.or(f.place).unwrap_or_default().trim().to_string();
    let unsure = several && (date.is_none() || time.is_none() && left.len() > 1);
    let mut missing = Vec::new();
    if date.is_none() {
        missing.push("date (--date 12/20)");
    }
    if time.is_none() {
        missing.push("time (--time 3:30pm)");
    }
    let mut out = vec!["Found:".to_string()];
    out.push(format!("  Date:   {}", date.map_or(if several { "(more than one)" } else { "(not found)" }.into(), |d| d.strftime("%a %b %-d, %Y").to_string())));
    out.push(format!("  Time:   {}", time.map_or(if unsure { "(more than one)" } else { "(not found)" }.into(), parse::fmt_time)));
    let len_note = if a.minutes.is_none() && length.is_none() { if several { " (not clear from the text)" } else { " (not in the text)" } } else { "" };
    out.push(format!("  Length: {minutes} min{len_note}"));
    out.push(format!("  What:   {}", what.as_deref().unwrap_or("Appointment (not found)")));
    out.push(format!("  Where:  {}", if place.is_empty() { "(not found)" } else { &place }));
    if unsure {
        out.push("Possible visits:".into());
        out.extend(left.iter().map(|c| format!("  {}  {}", c.date.strftime("%a %b %-d, %Y"), c.time.map_or("(no time found)".into(), parse::fmt_time))));
        out.push(match date {
            None => format!("Nothing saved. Pick one: add --date {} to the same command.", left[0].date),
            Some(_) => "Nothing saved. Pick one: add --time to the same command.".into(),
        });
        return Err(out.join("\n"));
    }
    if !missing.is_empty() {
        out.push(format!("Missing: {}. Add it to the same command.", missing.join(", ")));
        return Err(out.join("\n"));
    }
    if !a.save {
        out.push("Nothing saved yet. Run the same command with --save to add it.".into());
        return Ok(out.join("\n"));
    }
    let start = date.expect("checked").to_datetime(time.expect("checked"));
    let details = Details { what: what.unwrap_or_else(|| "Appointment".into()), place, notes: String::new() };
    let id = store.add(start, minutes, &details).map_err(|e| e.to_string())?;
    Ok(format!("Added:\n{}", line(&store.get(id).map_err(|e| e.to_string())?.expect("just added"))))
}

fn edit<S: Sealer>(a: EditArgs, store: &ApptStore<S>, now: DateTime) -> Result<String, String> {
    let old = store.get(a.number).map_err(|e| e.to_string())?.ok_or(format!("No appointment with number {}.", a.number))?;
    if a.date.is_none() && a.time.is_none() && a.what.is_none() && a.place.is_none() && a.minutes.is_none() && a.notes.is_none() {
        return Err("Nothing to change. Give one or more of --date --time --what --where --minutes --notes.".into());
    }
    let date = opt_date(&a.date, now.date())?.unwrap_or(old.start.date());
    let time = opt_time(&a.time)?.unwrap_or(old.start.time());
    let minutes = check_minutes(a.minutes.unwrap_or(old.minutes))?;
    let mut d = old.details.clone();
    if let Some(w) = a.what {
        if w.trim().is_empty() {
            return Err("--what is empty. Say what the visit is.".into());
        }
        d.what = w.trim().into();
    }
    if let Some(p) = a.place {
        d.place = p.trim().into();
    }
    if let Some(n) = a.notes {
        d.notes = n.trim().into();
    }
    store.update(a.number, date.to_datetime(time), minutes, &d).map_err(|e| e.to_string())?;
    let new = store.get(a.number).map_err(|e| e.to_string())?.expect("just updated");
    Ok(format!("Was: {}\nNow: {}", line(&old).trim_start(), line(&new).trim_start()))
}

fn appt<S: Sealer>(c: ApptCmd, store: &ApptStore<S>, now: DateTime, now_utc: &str, input: Input) -> Result<String, String> {
    let e = |e: hs_appts::ApptError| e.to_string();
    match c {
        ApptCmd::Add(a) => {
            let date = parse::parse_date(&a.date, now.date()).map_err(|e| e.to_string())?;
            let time = parse::parse_time(&a.time).map_err(|e| e.to_string())?;
            if a.what.trim().is_empty() {
                return Err("--what is empty. Say what the visit is.".into());
            }
            if a.minutes == 0 {
                return Err("--minutes must be at least 1.".into());
            }
            let start = date.to_datetime(time);
            let details = Details { what: a.what.trim().into(), place: a.place.trim().into(), notes: a.notes.trim().into() };
            let id = store.add(start, a.minutes, &details).map_err(e)?;
            let added = store.get(id).map_err(e)?.expect("just added");
            let mut out = format!("Added:\n{}", line(&added));
            if start < now {
                out.push_str("\nThis time has already passed; it shows in `hs appt list --all`.");
            }
            Ok(out)
        }
        ApptCmd::List { all } => {
            let v = if all { store.all() } else { store.upcoming(now) }.map_err(e)?;
            if v.is_empty() {
                return Ok(if all { "No appointments." } else { "No upcoming appointments." }.into());
            }
            Ok(v.iter().map(line).collect::<Vec<_>>().join("\n"))
        }
        ApptCmd::Paste(a) => paste(a, store, now, input),
        ApptCmd::Edit(a) => edit(a, store, now),
        ApptCmd::Rm { number } => Ok(format!("Removed:\n{}", line(&store.remove(number).map_err(e)?))),
        ApptCmd::Export { out, all } => {
            let v = if all { store.all() } else { store.upcoming(now) }.map_err(e)?;
            if v.is_empty() {
                return Err("No appointments to export.".into());
            }
            std::fs::write(&out, hs_appts::ics::export(&v, now_utc)).map_err(|err| format!("{} could not be written: {err}", out.display()))?;
            let shown = std::fs::canonicalize(&out).unwrap_or(out);
            Ok(format!("Wrote {} appointment(s) to {}\nOpen it to add them to your calendar.", v.len(), shown.display()))
        }
    }
}

fn cover(c: CoverCmd, store: &mut CoverStore) -> Result<String, String> {
    let e = |e: hs_coverage::CoverError| e.to_string();
    match c {
        CoverCmd::Add { pdf, name } => {
            let name = name.unwrap_or_else(|| pdf.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "plan".into()));
            let n = store.add_pdf(&pdf, &name).map_err(e)?;
            Ok(format!("Loaded \"{name}\": {n} page(s) with text."))
        }
        CoverCmd::Search { words, limit } => {
            let q = words.join(" ");
            let hits = store.search(&q, limit).map_err(e)?;
            if hits.is_empty() {
                let none = if store.docs().map_err(e)?.is_empty() {
                    "No documents loaded. Load one with `hs cover add <pdf>`."
                } else {
                    "No page mentions all of those words."
                };
                return Ok(none.into());
            }
            Ok(hits.iter().map(|h| format!("{}, page {}\n    {}", h.doc, h.page, h.snippet)).collect::<Vec<_>>().join("\n"))
        }
        CoverCmd::Page { name, number } => match store.page(&name, number).map_err(e)? {
            Some(t) => Ok(format!("{name}, page {number}\n\n{}", t.trim())),
            None => Ok(format!("{name}, page {number} has no text (it may be a picture or a blank page).")),
        },
        CoverCmd::List => {
            let docs = store.docs().map_err(e)?;
            if docs.is_empty() {
                return Ok("No documents loaded.".into());
            }
            Ok(docs.iter().map(|d| format!("{}  ({} pages)", d.name, d.pages)).collect::<Vec<_>>().join("\n"))
        }
        CoverCmd::Rm { name } => {
            store.remove(&name).map_err(e)?;
            Ok(format!("Removed \"{name}\"."))
        }
    }
}
