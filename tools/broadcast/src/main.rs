use broadcast::hub::{Folder, Hub, Project, default_hub_path};
use broadcast::{Doc, Error, Note, Scope, check_until, clean_text, diff, fmt_date, parse_user_date};
use chrono::NaiveDate;
use clap::{Parser, Subcommand};
mod ui;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "broadcast",
    version,
    about = "Dated notes for every Claude Code project, kept in one marked block of the shared CLAUDE.md",
    after_help = "With no command, lists the notes.\n\nFile: --file, else BROADCAST_FILE, else %USERPROFILE%\\.claude\\CLAUDE.md.\nWith --to <project>, the notes go into <folder>\\CLAUDE.md of every folder that project lists in the hub registry:\n--hub, else BROADCAST_HUB, else %USERPROFILE%\\.broadcast\\hub.toml.\nExit codes: 0 ok, 2 bad usage, 3 no such note, 6 file unreadable, unwritable or damaged (with --to: in any folder)."
)]
struct Cli {
    /// The user-level CLAUDE.md to manage
    #[arg(long, global = true, value_name = "PATH")]
    file: Option<PathBuf>,
    /// A registry project (key or claude.ai name): work on the CLAUDE.md of each of its folders instead
    #[arg(long, global = true, value_name = "PROJECT")]
    to: Option<String>,
    /// The hub registry (hub.toml)
    #[arg(long, global = true, value_name = "PATH")]
    hub: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show the notes (expired ones are marked)
    List,
    /// Add a note
    Add {
        /// The note, one line
        #[arg(required = true, num_args = 1..)]
        text: Vec<String>,
        /// Last day the note applies: 2026-12-31, 12/31/2026 or "Dec 31, 2026"
        #[arg(long, value_name = "DATE", value_parser = date_arg)]
        until: Option<NaiveDate>,
        /// Show the change without writing it
        #[arg(long)]
        dry_run: bool,
    },
    /// Change a note's text or until date
    Edit {
        /// The note's id, such as n3
        #[arg(value_parser = id_arg)]
        id: u32,
        /// New text (leave out to keep the text)
        #[arg(num_args = 0..)]
        text: Vec<String>,
        /// New last day the note applies
        #[arg(long, value_name = "DATE", value_parser = date_arg, conflicts_with = "no_until")]
        until: Option<NaiveDate>,
        /// Make the note apply with no end date
        #[arg(long)]
        no_until: bool,
        /// Show the change without writing it
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove notes by id, or every expired note
    #[command(alias = "rm")]
    Remove {
        /// Ids, such as n3 n4
        #[arg(value_parser = id_arg, required_unless_present = "expired")]
        ids: Vec<u32>,
        /// Remove every note past its until date
        #[arg(long, conflicts_with = "ids")]
        expired: bool,
        /// Show the change without writing it
        #[arg(long)]
        dry_run: bool,
    },
    /// Print the live notes as plain text for pasting into project instructions elsewhere
    Paste {
        /// Put the text on the clipboard instead of printing it
        #[arg(long)]
        copy: bool,
    },
    /// Show which file is managed and its state
    Where,
    /// One row per repo in the registry: project, folder, branch, uncommitted, last commit, handoff, notes. Read-only.
    Status,
    /// Look for secrets and personal data before a release: `broadcast scrub scan <folder>` (release-scrub's own commands)
    #[command(disable_help_flag = true)]
    Scrub {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<std::ffi::OsString>,
    },
    /// What the usage-limit watchdog recorded for each session, newest first. Read-only.
    Watchdog,
    /// A read-only window on the same rows, served on this machine only (default http://127.0.0.1:8784/)
    Ui {
        /// Port to listen on (127.0.0.1 only)
        #[arg(long, default_value_t = ui::DEFAULT_PORT)]
        port: u16,
        /// Do not open the page in the default browser
        #[arg(long)]
        no_open: bool,
    },
}

fn date_arg(s: &str) -> Result<NaiveDate, String> {
    parse_user_date(s).ok_or_else(|| format!("\"{s}\" is not a date. Use 2026-12-31, 12/31/2026 or \"Dec 31, 2026\"."))
}

fn id_arg(s: &str) -> Result<u32, String> {
    s.trim().trim_start_matches(['n', 'N']).parse().map_err(|_| format!("\"{s}\" is not a note id. Ids look like n3."))
}

enum Fail {
    Note(Error),
    File(String),
    /// Bad usage found after parsing, such as an unknown project: exit 2.
    Usage(String),
    /// Some folders of a project were changed and some were not: the reasons were already printed.
    Partial,
}

impl From<Error> for Fail {
    fn from(e: Error) -> Self {
        Fail::Note(e)
    }
}

fn default_file() -> PathBuf {
    if let Some(p) = std::env::var_os("BROADCAST_FILE").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).unwrap_or_default();
    PathBuf::from(home).join(".claude").join("CLAUDE.md")
}

fn today() -> NaiveDate {
    // BROADCAST_TODAY pins the date for tests.
    std::env::var("BROADCAST_TODAY").ok().and_then(|s| parse_user_date(&s)).unwrap_or_else(|| chrono::Local::now().date_naive())
}

fn read(path: &Path) -> Result<String, Fail> {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| Fail::File(format!("{} is not UTF-8 text; nothing was changed.", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(Fail::File(format!("cannot read {}: {e}", path.display()))),
    }
}

fn backup_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".broadcast-backup");
    PathBuf::from(s)
}

/// Backs up the current file (if any), then replaces it in one rename.
fn write(path: &Path, old: &str, new: &str) -> Result<(), Fail> {
    let err = |what: &str, e: std::io::Error| Fail::File(format!("cannot {what} {}: {e}. The file was not changed.", path.display()));
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| err("create the folder for", e))?;
    }
    if path.exists() {
        std::fs::write(backup_path(path), old).map_err(|e| err("back up", e))?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".broadcast-tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, new).map_err(|e| err("write", e))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        err("replace", e)
    })
}

fn show_note(n: &Note, today: NaiveDate) -> String {
    let mut s = format!("  n{:<3} {}  {}", n.id, fmt_date(n.added), n.text);
    if let Some(u) = n.until {
        let word = if n.expired(today) { "expired" } else { "until" };
        s.push_str(&format!("  ({word} {})", fmt_date(u)));
    }
    s
}

fn list(doc: &Doc, path: &Path, today: NaiveDate) {
    let live = doc.notes.iter().filter(|n| !n.expired(today)).count();
    let expired = doc.notes.len() - live;
    let mut head = format!("{live} {} live in {}", if live == 1 { "note" } else { "notes" }, path.display());
    if expired > 0 {
        head.push_str(&format!(", {expired} expired (`broadcast remove --expired` clears them)"));
    }
    println!("{head}");
    for n in &doc.notes {
        println!("{}", show_note(n, today));
    }
    if doc.notes.is_empty() {
        println!("  No notes. Add one: broadcast add \"text\"");
    }
}

/// Writes the changed document, or with dry_run only shows the change. Returns whether it wrote.
fn commit(path: &Path, old: &str, doc: &Doc, dry_run: bool) -> Result<bool, Fail> {
    let new = doc.render();
    if dry_run {
        println!("Would change {} (dry run, nothing written):", path.display());
        print!("{}", diff(old, &new));
        return Ok(false);
    }
    write(path, old, &new)?;
    Ok(true)
}

const AFTER_WRITE: &str = "Claude Code sessions started from now on read it; open sessions see it after a restart.";

fn run(cli: Cli) -> Result<(), Fail> {
    let path = cli.file.unwrap_or_else(default_file);
    let today = today();
    let cmd = cli.cmd.unwrap_or(Cmd::List);
    if matches!(cmd, Cmd::Watchdog) {
        let all = ui::ledgers();
        for (path, l) in &all {
            match l {
                Ok(l) => println!("{}", lw::engine::summary(l, &path.display().to_string())),
                Err(e) => println!("{e}\n"),
            }
        }
        if all.is_empty() {
            println!("The watchdog has no records.");
        }
        return Ok(());
    }
    if let Cmd::Ui { port, no_open } = cmd {
        // The window also has pages that need no registry, so a missing one is an empty list there.
        let hub = match cli.hub {
            None if !default_hub_path().exists() => Hub::none(default_hub_path()),
            flag => load_hub(flag)?,
        };
        return ui::serve(hub, path, port, !no_open).map_err(Fail::File);
    }
    if matches!(cmd, Cmd::Status) {
        let hub = load_hub(cli.hub)?;
        let only = cli.to.as_deref().map(|k| hub.project(k).cloned()).transpose().map_err(Fail::Usage)?;
        return status(&hub, only.as_ref(), &path, today);
    }
    if let Some(key) = cli.to {
        let hub = load_hub(cli.hub)?;
        let project = hub.project(&key).map_err(Fail::Usage)?.clone();
        return run_project(&hub, &project, cmd, &path, today);
    }
    let old = read(&path)?;
    let mut doc = Doc::parse(&old)?;
    match cmd {
        Cmd::List => list(&doc, &path, today),
        Cmd::Add { text, until, dry_run } => {
            let id = doc.add(&text.join(" "), today, until)?;
            if commit(&path, &old, &doc, dry_run)? {
                println!("Added n{id} to {}.", path.display());
                println!("{AFTER_WRITE}");
            }
        }
        Cmd::Edit { id, text, until, no_until, dry_run } => {
            let new_until = if no_until { Some(None) } else { until.map(Some) };
            let text = (!text.is_empty()).then(|| text.join(" "));
            if text.is_none() && new_until.is_none() {
                return Err(Error::BadText("nothing to change: give new text, --until or --no-until.".into()).into());
            }
            doc.edit(id, text.as_deref(), new_until, today)?;
            if commit(&path, &old, &doc, dry_run)? {
                println!("Changed n{id} in {}.", path.display());
                println!("{AFTER_WRITE}");
            }
        }
        Cmd::Remove { ids, expired, dry_run } => {
            let gone: Vec<Note> = if expired { doc.remove_expired(today) } else { ids.iter().map(|&id| doc.remove(id)).collect::<Result<_, _>>()? };
            if gone.is_empty() {
                println!("No expired notes; nothing changed.");
                return Ok(());
            }
            if commit(&path, &old, &doc, dry_run)? {
                let names: Vec<String> = gone.iter().map(|n| format!("n{}", n.id)).collect();
                println!("Removed {} from {}.", names.join(", "), path.display());
                println!("{AFTER_WRITE}");
            }
        }
        Cmd::Paste { copy } => {
            let text = doc.paste_text(today);
            if copy {
                to_clipboard(&text)?;
                println!("Copied {} lines to the clipboard.", text.lines().count());
            } else {
                print!("{text}");
            }
        }
        Cmd::Where => {
            println!("File:   {}", path.display());
            println!(
                "State:  {}",
                if !path.exists() {
                    "does not exist yet (the first add creates it)"
                } else if doc.has_block() {
                    "has the notes block"
                } else {
                    "exists, no notes block yet (the first add appends one at the end)"
                }
            );
            let b = backup_path(&path);
            println!("Backup: {}{}", b.display(), if b.exists() { "" } else { " (none yet)" });
        }
        Cmd::Status | Cmd::Ui { .. } | Cmd::Scrub { .. } | Cmd::Watchdog => unreachable!("handled above"),
    }
    Ok(())
}

fn load_hub(flag: Option<PathBuf>) -> Result<Hub, Fail> {
    Hub::load(&flag.unwrap_or_else(default_hub_path)).map_err(Fail::File)
}

/// One folder's CLAUDE.md, read and parsed, or the reason it cannot be changed.
struct Target {
    folder: Folder,
    path: PathBuf,
    old: String,
    doc: Result<Doc, String>,
}

fn load_target(folder: &Folder, scope: &Scope) -> Target {
    let path = notes_path(&folder.path);
    if !folder.path.is_dir() {
        return Target { folder: folder.clone(), path, old: String::new(), doc: Err("the folder does not exist".into()) };
    }
    let old = match read(&path) {
        Ok(s) => s,
        Err(f) => return Target { folder: folder.clone(), path, old: String::new(), doc: Err(fail_text(f)) },
    };
    let doc = Doc::parse(&old).map(|mut d| {
        d.scope = scope.clone();
        d
    });
    Target { folder: folder.clone(), path, old, doc: doc.map_err(|e| e.to_string()) }
}

fn fail_text(f: Fail) -> String {
    match f {
        Fail::Note(e) => e.to_string(),
        Fail::File(s) | Fail::Usage(s) => s,
        Fail::Partial => "failed".into(),
    }
}

/// The project's notes: every note found in a readable folder, by id, first copy wins.
fn project_notes(targets: &[Target]) -> Vec<Note> {
    let mut notes: Vec<Note> = Vec::new();
    for t in targets {
        for n in t.doc.iter().flat_map(|d| &d.notes) {
            if !notes.iter().any(|m| m.id == n.id) {
                notes.push(n.clone());
            }
        }
    }
    notes.sort_by_key(|n| n.id);
    notes
}

fn project_label(p: &Project) -> String {
    format!("{} ({})", p.key, p.claude_ai)
}

fn run_project(hub: &Hub, project: &Project, cmd: Cmd, user_file: &Path, today: NaiveDate) -> Result<(), Fail> {
    let scope = Scope::Project(project.claude_ai.clone());
    let mut targets: Vec<Target> = hub.write_folders(project).iter().map(|f| load_target(f, &scope)).collect();
    let label = project_label(project);
    match cmd {
        Cmd::List => {
            let notes = project_notes(&targets);
            let live = notes.iter().filter(|n| !n.expired(today)).count();
            println!("{live} {} live for {label}, in {} folders", if live == 1 { "note" } else { "notes" }, targets.len());
            for n in &notes {
                println!("{}", show_note(n, today));
            }
            if notes.is_empty() {
                println!("  No notes. Add one: broadcast add \"text\" --to {}", project.key);
            }
            println!("Folders:");
            for t in &targets {
                let state = match &t.doc {
                    Err(why) => format!("cannot change: {why}"),
                    Ok(d) => {
                        let missing: Vec<String> = notes.iter().filter(|n| !d.notes.iter().any(|m| m.id == n.id)).map(|n| format!("n{}", n.id)).collect();
                        if missing.is_empty() { "in step".into() } else { format!("out of step, missing {}", missing.join(", ")) }
                    }
                };
                println!("  {:<28} {state}", t.folder.name);
            }
            Ok(())
        }
        Cmd::Add { text, until, dry_run } => {
            let text = clean_text(&text.join(" "))?;
            check_until(until, today)?;
            let id = targets.iter().filter_map(|t| t.doc.as_ref().ok()).map(Doc::next_id).max().unwrap_or(1);
            apply_each(&mut targets, dry_run, |d| d.add_with_id(id, &text, today, until).map(|_| true))?.report(&format!("Added n{id} to {label}"))
        }
        Cmd::Edit { id, text, until, no_until, dry_run } => {
            let new_until = if no_until { Some(None) } else { until.map(Some) };
            let text = (!text.is_empty()).then(|| text.join(" "));
            if text.is_none() && new_until.is_none() {
                return Err(Error::BadText("nothing to change: give new text, --until or --no-until.".into()).into());
            }
            let text = text.as_deref().map(clean_text).transpose()?;
            if let Some(u) = new_until {
                check_until(u, today)?;
            }
            apply_each(&mut targets, dry_run, |d| d.edit(id, text.as_deref(), new_until, today).map(|_| true))?
                .report_or_missing(&format!("Changed n{id} in {label}"), id)
        }
        Cmd::Remove { ids, expired, dry_run } => {
            let done = apply_each(&mut targets, dry_run, |d| {
                if expired {
                    return Ok(!d.remove_expired(today).is_empty());
                }
                for &id in &ids {
                    d.remove(id)?;
                }
                Ok(true)
            })?;
            if expired && done.written.is_empty() && done.skipped.is_empty() {
                println!("No expired notes in {label}; nothing changed.");
                return Ok(());
            }
            let names: Vec<String> = ids.iter().map(|i| format!("n{i}")).collect();
            let what = if expired { "the expired notes".to_string() } else { names.join(", ") };
            match ids.as_slice() {
                [one] if !expired => done.report_or_missing(&format!("Removed {what} from {label}"), *one),
                _ => done.report(&format!("Removed {what} from {label}")),
            }
        }
        Cmd::Paste { copy } => {
            let user = Doc::parse(&read(user_file)?)?;
            if targets.iter().all(|t| t.doc.is_err()) {
                for t in &targets {
                    eprintln!("  {}: {}", t.folder.name, t.doc.as_ref().err().map_or("", |e| e.as_str()));
                }
                return Err(Fail::File(format!("no folder of {label} could be read, so its notes are unknown.")));
            }
            for t in &targets {
                if let Err(why) = &t.doc {
                    eprintln!("broadcast: note: {} was left out: {why}", t.folder.name);
                }
            }
            let mut proj = Doc::parse("")?;
            proj.scope = scope;
            proj.notes = project_notes(&targets);
            let text = format!("{}\n{}", user.paste_text(today), proj.paste_text(today));
            if copy {
                to_clipboard(&text)?;
                println!("Copied {} lines to the clipboard (every-project notes and {label}).", text.lines().count());
            } else {
                print!("{text}");
            }
            Ok(())
        }
        Cmd::Where => {
            println!("Registry: {}", hub.path.display());
            println!("Project:  {label}");
            for t in &targets {
                let state = match &t.doc {
                    Err(why) => format!("cannot change: {why}"),
                    Ok(_) if !t.path.exists() => {
                        format!("no {} yet (the first add creates it)", t.path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()))
                    }
                    Ok(d) if d.has_block() => "has the notes block".into(),
                    Ok(_) => "no notes block yet (the first add appends one at the end)".into(),
                };
                println!("  {}  {state}", t.path.display());
            }
            Ok(())
        }
        Cmd::Status | Cmd::Ui { .. } | Cmd::Scrub { .. } | Cmd::Watchdog => unreachable!("handled before"),
    }
}

/// What a change across a project's folders did.
struct Outcome {
    written: Vec<String>,
    skipped: Vec<(String, String)>,
    /// Folders that lacked the note the change named.
    missing: Vec<String>,
    dry_run: bool,
}

impl Outcome {
    fn report(self, head: &str) -> Result<(), Fail> {
        self.report_inner(head, None)
    }
    fn report_or_missing(self, head: &str, id: u32) -> Result<(), Fail> {
        self.report_inner(head, Some(id))
    }
    fn report_inner(self, head: &str, id: Option<u32>) -> Result<(), Fail> {
        if self.dry_run {
            return if self.skipped.is_empty() && self.missing.is_empty() { Ok(()) } else { self.print_problems() };
        }
        if self.written.is_empty() && !self.missing.is_empty() && self.skipped.is_empty() {
            return Err(Error::NoSuchNote(id.unwrap_or(0)).into());
        }
        if !self.written.is_empty() {
            let total = self.written.len() + self.skipped.len() + self.missing.len();
            println!("{head}: {} of {total} folders.", self.written.len());
            for w in &self.written {
                println!("  wrote {w}");
            }
            println!("{AFTER_WRITE}");
        }
        if self.skipped.is_empty() && self.missing.is_empty() { Ok(()) } else { self.print_problems() }
    }
    fn print_problems(&self) -> Result<(), Fail> {
        for (name, why) in &self.skipped {
            eprintln!("broadcast: skipped {name}: {why}");
        }
        for name in &self.missing {
            eprintln!("broadcast: skipped {name}: it does not have that note");
        }
        Err(Fail::Partial)
    }
}

/// Applies one change to each readable folder and writes it there. A folder that cannot be read, is damaged,
/// or fails to write is skipped and named; the other folders are still written. `change` returns whether it changed anything.
fn apply_each(targets: &mut [Target], dry_run: bool, change: impl Fn(&mut Doc) -> Result<bool, Error>) -> Result<Outcome, Fail> {
    let mut out = Outcome { written: vec![], skipped: vec![], missing: vec![], dry_run };
    // Phase 1: change every readable document in memory. A hard error here stops before anything is written,
    // so the folders never end up half changed.
    let mut changed = vec![false; targets.len()];
    for (i, t) in targets.iter_mut().enumerate() {
        let doc = match &mut t.doc {
            Ok(d) => d,
            Err(why) => {
                out.skipped.push((t.folder.name.clone(), why.clone()));
                continue;
            }
        };
        match change(doc) {
            Ok(did) => changed[i] = did,
            Err(Error::NoSuchNote(_)) => out.missing.push(t.folder.name.clone()),
            Err(e) => return Err(e.into()),
        }
    }
    // Phase 2: write. A folder that fails to write is skipped and named; the others are still written.
    for (t, _) in targets.iter().zip(&changed).filter(|(_, c)| **c) {
        let Ok(doc) = &t.doc else { continue };
        match commit(&t.path, &t.old, doc, dry_run) {
            Ok(true) => {
                if let Err(why) = keep_local_file_out_of_git(&t.folder.path, &t.path) {
                    eprintln!("broadcast: note: {}: {why}", t.folder.name);
                }
                out.written.push(t.path.display().to_string());
            }
            Ok(false) => {}
            Err(f) => out.skipped.push((t.folder.name.clone(), fail_text(f))),
        }
    }
    Ok(out)
}

/// The file a project note goes in: the folder's CLAUDE.md, or CLAUDE.local.md when git tracks CLAUDE.md
/// (a note written there would show up as an edit to a committed file and could be pushed).
fn notes_path(dir: &Path) -> PathBuf {
    let tracked = dir.join(".git").exists() && git(dir, &["ls-files", "--error-unmatch", "CLAUDE.md"]).is_some();
    dir.join(if tracked { "CLAUDE.local.md" } else { "CLAUDE.md" })
}

/// Makes git ignore CLAUDE.local.md (and its backup) through the repo's own info/exclude, never a tracked file.
fn keep_local_file_out_of_git(dir: &Path, written: &Path) -> Result<(), String> {
    if written.file_name().is_none_or(|n| n != "CLAUDE.local.md") || !dir.join(".git").exists() {
        return Ok(());
    }
    if git(dir, &["check-ignore", "-q", "CLAUDE.local.md"]).is_some() && git(dir, &["check-ignore", "-q", "CLAUDE.local.md.broadcast-backup"]).is_some() {
        return Ok(());
    }
    let exclude = git(dir, &["rev-parse", "--path-format=absolute", "--git-path", "info/exclude"])
        .ok_or("cannot find the repo's info/exclude, so CLAUDE.local.md may show in git status")?;
    let exclude = PathBuf::from(exclude);
    let mut text = std::fs::read_to_string(&exclude).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("CLAUDE.local.md*\n");
    if let Some(parent) = exclude.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    std::fs::write(&exclude, text).map_err(|e| format!("cannot update {}: {e}", exclude.display()))
}

/// One row of `status`.
struct Row {
    project: String,
    folder: String,
    branch: String,
    dirty: String,
    last: String,
    /// Date of the newest uncommitted edit: a dirty repo with an old date is stalled work.
    edited: String,
    /// Subject of the last commit, cut to fit.
    work: String,
    handoff: String,
    notes: String,
    // Beyond the table: what the window shows.
    worktree: bool,
    subject: String,
    edited_days: Option<i64>,
    handoffs: Vec<String>,
    /// Live notes in the folder's file; None when it has no notes block.
    notes_live: Option<usize>,
    damaged: bool,
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    // --no-optional-locks: status never refreshes the index, so this stays read-only.
    let o = std::process::Command::new("git").arg("-C").arg(dir).arg("--no-optional-locks").args(args).stdin(std::process::Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim_end().to_string())
}

const WORK_WIDTH: usize = 48;

/// Cuts text to `max` characters with a plain `...`, so a Windows console of any code page shows it.
fn shorten(text: &str, max: usize) -> String {
    let text = one_line(text);
    if text.chars().count() <= max {
        return text;
    }
    let cut: String = text.chars().take(max - 3).collect();
    format!("{}...", cut.trim_end())
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn fmt_iso(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

/// The newest modification date among the files git lists as changed or untracked. Read-only.
fn newest_edit(dir: &Path) -> Option<NaiveDate> {
    let list = git(dir, &["status", "--porcelain", "-z", "--untracked-files=all"])?;
    let mut parts = list.split('\0').filter(|p| !p.is_empty());
    let mut newest: Option<std::time::SystemTime> = None;
    while let Some(entry) = parts.next() {
        let (code, path) = entry.split_at(entry.char_indices().nth(3).map_or(entry.len(), |(i, _)| i));
        if code.starts_with('R') || code.starts_with('C') || code[1..].starts_with('R') || code[1..].starts_with('C') {
            parts.next(); // a rename or copy lists its old name next
        }
        if let Ok(t) = std::fs::metadata(dir.join(path)).and_then(|m| m.modified()) {
            newest = newest.max(Some(t));
        }
    }
    newest.map(|t| chrono::DateTime::<chrono::Local>::from(t).date_naive())
}

fn status_row(project: &Project, f: &Folder, today: NaiveDate) -> Row {
    let mut row = Row {
        project: project.key.clone(),
        folder: if f.worktree { format!("{} (worktree)", f.name) } else { f.name.clone() },
        branch: String::new(),
        dirty: String::new(),
        last: String::new(),
        edited: String::new(),
        work: String::new(),
        handoff: String::new(),
        notes: String::new(),
        worktree: f.worktree,
        subject: String::new(),
        edited_days: None,
        handoffs: Vec::new(),
        notes_live: None,
        damaged: false,
    };
    if !f.path.is_dir() {
        row.branch = "(missing)".into();
        return row;
    }
    if f.path.join(".git").exists() {
        row.branch = match git(&f.path, &["branch", "--show-current"]) {
            Some(b) if b.is_empty() => "(detached)".into(),
            Some(b) => b,
            None => "(git error)".into(),
        };
        row.dirty = git(&f.path, &["status", "--porcelain"]).map_or("?".into(), |s| s.lines().count().to_string());
        row.last = git(&f.path, &["log", "-1", "--format=%cs"]).filter(|s| !s.is_empty()).unwrap_or_else(|| "none".into());
        row.subject = git(&f.path, &["log", "-1", "--format=%s"]).map(|s| one_line(&s)).unwrap_or_default();
        row.work = shorten(&row.subject, WORK_WIDTH);
        if row.dirty != "0" {
            let edit = newest_edit(&f.path);
            row.edited = edit.map(fmt_iso).unwrap_or_default();
            row.edited_days = edit.map(|d| (today - d).num_days());
        }
    } else {
        row.branch = "(no git)".into();
    }
    let mut handoffs: Vec<String> = std::fs::read_dir(&f.path)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            let u = n.to_uppercase();
            u.starts_with("HANDOFF") && u.ends_with(".MD")
        })
        .collect();
    handoffs.sort();
    row.handoff = handoffs.join(", ");
    row.handoffs = handoffs;
    let claude = notes_path(&f.path);
    row.notes = match std::fs::read(&claude) {
        Err(_) => "-".into(),
        Ok(bytes) => match String::from_utf8(bytes).ok().map(|s| Doc::parse(&s)) {
            Some(Ok(d)) if d.has_block() => {
                row.notes_live = Some(d.live(today).len());
                d.live(today).len().to_string()
            }
            Some(Ok(_)) => "-".into(),
            _ => {
                row.damaged = true;
                "damaged".into()
            }
        },
    };
    row
}

/// Every registry folder's row, each with the project it belongs to. Git is asked about many folders at once: one
/// after another, about ninety repos take ten seconds.
fn status_rows(hub: &Hub, only: Option<&Project>, today: NaiveDate) -> Vec<(Project, Row)> {
    const WORKERS: usize = 8;
    let mut jobs: Vec<(Project, Folder)> = Vec::new();
    for p in hub.projects.iter().filter(|p| only.is_none_or(|o| o.key == p.key)) {
        for f in hub.status_folders(p) {
            jobs.push((p.clone(), f));
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(Vec::with_capacity(jobs.len()));
    std::thread::scope(|scope| {
        for _ in 0..WORKERS.min(jobs.len().max(1)) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let Some((p, f)) = jobs.get(i) else { break };
                    let row = status_row(p, f, today);
                    done.lock().unwrap().push((i, p.clone(), row));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap();
    done.sort_by_key(|(i, _, _)| *i);
    done.into_iter().map(|(_, p, r)| (p, r)).collect()
}

fn status(hub: &Hub, only: Option<&Project>, user_file: &Path, today: NaiveDate) -> Result<(), Fail> {
    println!("Registry: {}", hub.path.display());
    if let Some(m) = &hub.model {
        println!("Project sessions (builders, reviewers) run on: {m}");
    }
    match read(user_file).map(|s| Doc::parse(&s)) {
        Ok(Ok(d)) => println!("Every-project notes: {} live in {}", d.live(today).len(), user_file.display()),
        Ok(Err(e)) => println!("Every-project notes: {}: {e}", user_file.display()),
        Err(f) => println!("Every-project notes: {}", fail_text(f)),
    }
    let head = Row {
        project: "PROJECT".into(),
        folder: "FOLDER".into(),
        branch: "BRANCH".into(),
        dirty: "UNCOMMITTED".into(),
        last: "LAST COMMIT".into(),
        edited: "NEWEST EDIT".into(),
        work: "LAST WORK".into(),
        handoff: "HANDOFF".into(),
        notes: "NOTES".into(),
        worktree: false,
        subject: String::new(),
        edited_days: None,
        handoffs: Vec::new(),
        notes_live: None,
        damaged: false,
    };
    let mut rows = vec![head];
    rows.extend(status_rows(hub, only, today).into_iter().map(|(_, r)| r));
    let w = |get: fn(&Row) -> &str| rows.iter().map(|r| get(r).chars().count()).max().unwrap_or(0);
    let (wp, wf, wb, wd, wl, we, ww, wh) =
        (w(|r| &r.project), w(|r| &r.folder), w(|r| &r.branch), w(|r| &r.dirty), w(|r| &r.last), w(|r| &r.edited), w(|r| &r.work), w(|r| &r.handoff));
    for r in &rows {
        let line = format!(
            "{:<wp$}  {:<wf$}  {:<wb$}  {:>wd$}  {:<wl$}  {:<we$}  {:<ww$}  {:<wh$}  {}",
            r.project, r.folder, r.branch, r.dirty, r.last, r.edited, r.work, r.handoff, r.notes
        );
        println!("{}", line.trim_end());
    }
    Ok(())
}

#[cfg(windows)]
fn to_clipboard(text: &str) -> Result<(), Fail> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    // clip.exe detects UTF-16LE input; a byte-order mark would end up in the clipboard as a character.
    let mut bytes = Vec::new();
    for u in text.replace('\n', "\r\n").encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    let fail = |e: std::io::Error| Fail::File(format!("cannot reach the clipboard: {e}"));
    let mut child = Command::new("clip.exe").stdin(Stdio::piped()).spawn().map_err(fail)?;
    child.stdin.take().expect("piped").write_all(&bytes).map_err(fail)?;
    let status = child.wait().map_err(fail)?;
    if status.success() { Ok(()) } else { Err(Fail::File("clip.exe failed; run `broadcast paste` and copy the text.".into())) }
}

#[cfg(not(windows))]
fn to_clipboard(_: &str) -> Result<(), Fail> {
    Err(Fail::File("--copy needs Windows; run `broadcast paste` and copy the text.".into()))
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(Cmd::Scrub { args }) = cli.cmd {
        return ExitCode::from(release_scrub::main_entry(args, "broadcast scrub"));
    }
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Fail::Note(e @ Error::NoSuchNote(_))) => {
            eprintln!("broadcast: {e}");
            ExitCode::from(3)
        }
        Err(Fail::Note(e @ Error::BadText(_))) => {
            eprintln!("broadcast: {e}");
            ExitCode::from(2)
        }
        Err(Fail::Note(e)) => {
            eprintln!("broadcast: {e}");
            ExitCode::from(6)
        }
        Err(Fail::File(msg)) => {
            eprintln!("broadcast: {msg}");
            ExitCode::from(6)
        }
        Err(Fail::Usage(msg)) => {
            eprintln!("broadcast: {msg}");
            ExitCode::from(2)
        }
        Err(Fail::Partial) => ExitCode::from(6),
    }
}
