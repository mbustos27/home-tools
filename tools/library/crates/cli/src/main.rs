//! The library suite command line. Read-only unless a command says otherwise: `add --apply` and `settle --apply` are the writers, and they write the manifest only, never a content file. `plan` describes a fetch and never makes one; `fetch` is the only command that uses the network, and only with --apply and a named batch; `serve --run` is the only one that starts a program (a local web server on 127.0.0.1).
//! Exit codes (`Exit`): 0 fine, 1 something needs attention, 2 usage, 4 could not determine (the root or the manifest could not be read: nothing was judged). The numbers are the same as the JBOD suite's.
mod window;

use clap::{Parser, Subcommand};
use library_core::basis::Basis;
use library_core::fetch;
use library_core::manifest::{self, Entry, Manifest};
use library_core::plan::{self, Fit, Status};
use library_core::rel;
use library_core::serve;
use library_core::settle;
use library_core::shelf::{self, Method};
use library_core::summary::{human_bytes, summarize};
use library_core::verify::{self, Finding, Seen};
use library_sys as sys;
use library_sys::http::DownloadError;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Exit {
    Fine = 0,
    Attention = 1,
    Usage = 2,
    CouldNotDetermine = 4,
}

impl From<Exit> for ExitCode {
    fn from(exit: Exit) -> ExitCode {
        ExitCode::from(exit as u8)
    }
}

#[derive(Parser)]
#[command(
    name = "library",
    version,
    about = "Keep a record of what is in the offline library and why it may be held. Read-only unless a command says otherwise."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(clap::Args)]
struct Where {
    /// the library folder (or set LIBRARY_ROOT)
    #[arg(long, env = "LIBRARY_ROOT")]
    root: PathBuf,
    /// the manifest file (default: manifest.csv inside the root)
    #[arg(long)]
    manifest: Option<PathBuf>,
}

impl Where {
    fn manifest(&self) -> PathBuf {
        self.manifest.clone().unwrap_or_else(|| self.root.join("manifest.csv"))
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// How big the library is and what it rests on. Read-only.
    Status {
        #[command(flatten)]
        at: Where,
    },
    /// Check every listed file against the manifest, and list files the manifest does not cover. Read-only; hashing a big library takes a while.
    Verify {
        #[command(flatten)]
        at: Where,
        /// compare sizes only, without reading the files' contents (cannot see a same-size change)
        #[arg(long)]
        quick: bool,
    },
    /// Record files already in the library: hash them and add manifest rows. Shows what it would add; writes the manifest only with --apply. Never touches the files themselves.
    Add {
        #[command(flatten)]
        at: Where,
        /// files or folders inside the root: relative paths are taken from the root, absolute ones as given ("." is the whole library)
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// where they came from: a URL, or "local"
        #[arg(long)]
        source: String,
        /// why they may be held; see `library basis`
        #[arg(long, value_parser = parse_basis)]
        basis: Basis,
        /// which edition, which license version, why the basis holds
        #[arg(long, default_value = "")]
        note: String,
        /// write the manifest (without this, only show)
        #[arg(long)]
        apply: bool,
    },
    /// Lay the shelf list against the manifest: what is held, what is still to fetch, how big, and whether it fits. Read-only; it never fetches.
    Plan {
        #[command(flatten)]
        at: Where,
        /// the shelf list (CSV; see docs/SHELVES.md)
        #[arg(long)]
        shelves: PathBuf,
        /// plan only these shelves (repeat the flag for more); default all
        #[arg(long = "shelf")]
        only: Vec<String>,
        /// say so if the estimated fetch is bigger than this many GB
        #[arg(long)]
        budget_gb: Option<u64>,
        /// GB of the drive to leave free after the fetch
        #[arg(long, default_value_t = 100)]
        keep_free_gb: u64,
    },
    /// Fetch the files of a named batch from the shelf list, one at a time, into the library, and record each in the manifest. Without --apply it only shows what it would do: no network, no writes.
    Fetch {
        #[command(flatten)]
        at: Where,
        /// the shelf list (CSV; see docs/SHELVES.md)
        #[arg(long)]
        shelves: PathBuf,
        /// fetch the items on this shelf (repeat for more)
        #[arg(long = "shelf")]
        only_shelves: Vec<String>,
        /// fetch only the item with this id (repeat for more)
        #[arg(long = "only")]
        only: Vec<String>,
        /// GB of the drive to leave free
        #[arg(long, default_value_t = 100)]
        keep_free_gb: u64,
        /// seconds to wait between files
        #[arg(long, default_value_t = 3)]
        pause_secs: u64,
        /// really fetch (needs --shelf or --only)
        #[arg(long)]
        apply: bool,
    },
    /// Give rows whose rights were left unknown their real basis, with the reason. Changes only the basis, the note and the checked date of a row. Shows what it would change; writes the manifest only with --apply.
    Settle {
        #[command(flatten)]
        at: Where,
        /// files or folders as the manifest spells them ("." is every row); a folder reaches every row below it
        #[arg(required = true)]
        paths: Vec<String>,
        /// the basis to record (see `library basis`)
        #[arg(long, value_parser = parse_settled_basis)]
        basis: Basis,
        /// why the basis holds: the license and where it was read; it is added to the row's note, dated
        #[arg(long)]
        note: String,
        /// also replace a basis that was already settled (without this, settled rows are skipped)
        #[arg(long)]
        change: bool,
        /// write the manifest (without this, only show)
        #[arg(long)]
        apply: bool,
    },
    /// Start `kiwix-serve` over the library's ZIM files so they can be read in a browser with no internet. Serves only ZIMs the manifest lists at their recorded size; listens on this machine only. Without --run it shows the command and starts nothing.
    Serve {
        #[command(flatten)]
        at: Where,
        /// the port on 127.0.0.1
        #[arg(long, default_value_t = serve::DEFAULT_PORT)]
        port: u16,
        /// the kiwix-serve program (default: the one unpacked under tools in the library)
        #[arg(long)]
        kiwix_serve: Option<PathBuf>,
        /// serve only ZIMs whose path contains this word (repeat for more)
        #[arg(long = "only")]
        only: Vec<String>,
        /// really start the server (stop it with Ctrl+C)
        #[arg(long)]
        run: bool,
    },
    /// Open a read-only window on the library: a page on this machine only (127.0.0.1) showing the items, shelves, rights and what is still to fetch, with a search. Reads the manifest and sizes; never reads a file's bytes, never writes, never starts a program.
    Ui {
        #[command(flatten)]
        at: Where,
        /// the shelf list (CSV), to name the shelves and show what is not on the drive yet
        #[arg(long)]
        shelves: Option<PathBuf>,
        /// reader-facing shelf names and one-line descriptions (CSV: shelf,title,about; see shelves/titles.csv)
        #[arg(long)]
        shelf_titles: Option<PathBuf>,
        /// the port on 127.0.0.1
        #[arg(long, default_value_t = window::DEFAULT_PORT)]
        port: u16,
        /// the port `library serve` uses, to say whether kiwix-serve is answering
        #[arg(long, default_value_t = serve::DEFAULT_PORT)]
        serve_port: u16,
    },
    /// The values --basis accepts, and what each claims.
    Basis,
}

fn parse_settled_basis(text: &str) -> Result<Basis, String> {
    match parse_basis(text)? {
        Basis::Unknown => Err("settling to unknown changes nothing; pick the basis that holds".to_string()),
        basis => Ok(basis),
    }
}

fn parse_basis(text: &str) -> Result<Basis, String> {
    Basis::parse(text).ok_or_else(|| format!("{text:?} is not a basis; run `library basis` to see them"))
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Basis => basis(),
        Cmd::Status { at } => status(&at),
        Cmd::Verify { at, quick } => verify_cmd(&at, quick),
        Cmd::Add { at, paths, source, basis, note, apply } => add(&at, &paths, &source, basis, &note, apply),
        Cmd::Plan { at, shelves, only, budget_gb, keep_free_gb } => plan_cmd(&at, &shelves, &only, budget_gb, keep_free_gb),
        Cmd::Settle { at, paths, basis, note, change, apply } => settle_cmd(&at, &paths, basis, &note, change, apply),
        Cmd::Serve { at, port, kiwix_serve, only, run } => serve_cmd(&at, port, kiwix_serve.as_deref(), &only, run),
        Cmd::Ui { at, shelves, shelf_titles, port, serve_port } => ui_cmd(&at, shelves.as_deref(), shelf_titles.as_deref(), port, serve_port),
        Cmd::Fetch { at, shelves, only_shelves, only, keep_free_gb, pause_secs, apply } => {
            fetch_cmd(&at, &FetchOpts { shelves: &shelves, only_shelves: &only_shelves, only: &only, keep_free_gb, pause_secs, apply })
        }
    }
    .into()
}

fn basis() -> Exit {
    for b in Basis::ALL {
        println!("{:<16} {}", b.as_str(), b.meaning());
    }
    Exit::Fine
}

/// The root must be a readable folder: a locked or unplugged drive shows up here, and nothing has been judged yet.
fn check_root(root: &Path) -> Result<(), Exit> {
    match std::fs::read_dir(root) {
        Ok(_) => Ok(()),
        Err(e) => {
            eprintln!("could not read the library folder {}: {e}\nIs the drive plugged in and unlocked?", root.display());
            Err(Exit::CouldNotDetermine)
        }
    }
}

/// A manifest that is missing is "could not determine" here; `add` starts a new one itself.
fn load(at: &Where, missing_ok: bool) -> Result<Manifest, Exit> {
    let path = at.manifest();
    let text = match sys::read_manifest(&path) {
        Ok(Some(text)) => text,
        Ok(None) if missing_ok => String::new(),
        Ok(None) => {
            eprintln!("there is no manifest at {}; `library add` starts one", path.display());
            return Err(Exit::CouldNotDetermine);
        }
        Err(e) => {
            eprintln!("could not read the manifest {}: {e}", path.display());
            return Err(Exit::CouldNotDetermine);
        }
    };
    manifest::parse(&text).map_err(|problems| {
        eprintln!("the manifest {} has problems and was not used:", path.display());
        for p in problems {
            eprintln!("  line {}: {}", p.line, p.why);
        }
        Exit::CouldNotDetermine
    })
}

/// The manifest's own files, as paths relative to the root, so `unlisted` does not report them.
fn own_files(at: &Where) -> Vec<String> {
    sys::own_paths(&at.root, &at.manifest())
}

fn status(at: &Where) -> Exit {
    if let Err(exit) = check_root(&at.root) {
        return exit;
    }
    let manifest = match load(at, false) {
        Ok(m) => m,
        Err(exit) => return exit,
    };
    let s = summarize(&manifest);
    println!("{} items, {}", s.items, human_bytes(s.bytes));
    for (basis, (items, bytes)) in &s.by_basis {
        println!("  {:<16} {:>6} items  {:>9}", basis.as_str(), items, human_bytes(*bytes));
    }
    if let Some(oldest) = s.oldest_check {
        println!("oldest rights check: {oldest}");
    }
    if s.unsettled > 0 {
        println!("{} items have basis unknown: settle them with a note and a basis (see `library basis`)", s.unsettled);
        return Exit::Attention;
    }
    Exit::Fine
}

fn verify_cmd(at: &Where, quick: bool) -> Exit {
    if let Err(exit) = check_root(&at.root) {
        return exit;
    }
    let manifest = match load(at, false) {
        Ok(m) => m,
        Err(exit) => return exit,
    };
    let walked = match sys::walk(&at.root) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("could not list the library folder {}: {e}", at.root.display());
            return Exit::CouldNotDetermine;
        }
    };
    let on_disk: HashMap<String, &(String, u64)> = walked.files.iter().map(|f| (rel::key(&f.0), f)).collect();
    let total = manifest.entries.len();
    let mut findings: Vec<Finding> = Vec::new();
    let mut hashed = 0u64;
    for (n, entry) in manifest.entries.iter().enumerate() {
        let Some((disk_path, size)) = on_disk.get(&rel::key(&entry.path)).map(|f| (&f.0, f.1)) else {
            findings.extend(verify::judge(entry, None));
            continue;
        };
        let seen = if quick || size != entry.bytes {
            Seen { bytes: size, sha256: None }
        } else {
            if size >= 256 * 1024 * 1024 {
                eprintln!("[{}/{total}] reading {} ({})", n + 1, entry.path, human_bytes(size));
            }
            match sys::hash_file(&at.root.join(disk_path), |_| {}) {
                Ok((hash, bytes)) => {
                    hashed += bytes;
                    Seen { bytes, sha256: Some(hash) }
                }
                Err(e) => {
                    findings.push(Finding::Unreadable { path: entry.path.clone(), why: e.to_string() });
                    continue;
                }
            }
        };
        findings.extend(verify::judge(entry, Some(&seen)));
    }
    findings.extend(verify::unlisted(&manifest, &walked.files, &own_files(at)));
    findings.extend(verify::rights(&manifest));
    for (path, why) in &walked.unreadable {
        findings.push(Finding::Unreadable { path: path.clone(), why: why.clone() });
    }
    verify::order(&mut findings);
    for f in &findings {
        println!("{:<17} {}{}", f.kind(), f.path(), detail(f));
    }
    let how = if quick { "sizes only".to_string() } else { format!("{} read", human_bytes(hashed)) };
    if findings.is_empty() {
        println!("OK: {total} items match the manifest ({how}), nothing unlisted, every right settled.");
        Exit::Fine
    } else {
        println!("ATTENTION: {} finding(s) among {total} listed items ({how}).", findings.len());
        Exit::Attention
    }
}

fn detail(f: &Finding) -> String {
    match f {
        Finding::SizeChanged { expected, found, .. } => format!("  (manifest says {} bytes, found {} bytes)", expected, found),
        Finding::Unlisted { bytes, .. } => format!("  ({})", human_bytes(*bytes)),
        Finding::Unreadable { why, .. } => format!("  ({why})"),
        _ => String::new(),
    }
}

fn add(at: &Where, paths: &[PathBuf], source: &str, basis: Basis, note: &str, apply: bool) -> Exit {
    if source.trim().is_empty() {
        eprintln!("--source must not be empty (use local for something made here)");
        return Exit::CouldNotDetermine;
    }
    if let Err(exit) = check_root(&at.root) {
        return exit;
    }
    let _lock = if apply {
        match sys::lock(&at.manifest()) {
            Ok(lock) => Some(lock),
            Err(e) => {
                eprintln!("{e}");
                return Exit::CouldNotDetermine;
            }
        }
    } else {
        None
    };
    let mut manifest = match load(at, true) {
        Ok(m) => m,
        Err(exit) => return exit,
    };
    let own = own_files(at);
    let today = sys::today();
    let mut files: Vec<String> = Vec::new();
    for path in paths {
        let full = if path.is_absolute() { path.clone() } else { at.root.join(path) };
        match sys::inside(&at.root, &full) {
            Ok(Some(rel_path)) if full.is_dir() => match sys::walk(&full) {
                Ok(walked) => files.extend(walked.files.into_iter().map(|(f, _)| if rel_path.is_empty() { f } else { format!("{rel_path}/{f}") })),
                Err(e) => {
                    eprintln!("could not list {}: {e}", full.display());
                    return Exit::CouldNotDetermine;
                }
            },
            Ok(Some(rel_path)) => files.push(rel_path),
            Ok(None) => {
                eprintln!("{} is not inside the library folder {}", path.display(), at.root.display());
                return Exit::CouldNotDetermine;
            }
            Err(e) => {
                eprintln!("could not read {}: {e}", path.display());
                return Exit::CouldNotDetermine;
            }
        }
    }
    files.retain(|f| !own.iter().any(|o| rel::key(o) == rel::key(f)) && !rel::is_own_artifact(f));
    // a download that failed its checksum is set aside under this name: recording it would make `verify` call known-bad bytes fine
    let set_aside: Vec<&String> = files.iter().filter(|f| f.to_lowercase().ends_with(rel::BAD)).collect();
    if !set_aside.is_empty() {
        for f in &set_aside {
            eprintln!(
                "{f} failed its checksum and was set aside by `fetch`; it is not recorded. Remove it (you run deletes) or fetch the item again, then run `add` again."
            );
        }
        return Exit::Attention;
    }
    files.sort();
    files.dedup();
    let mut added: Vec<Entry> = Vec::new();
    let mut skipped = 0usize;
    for rel_path in &files {
        let (hash, bytes) = match sys::hash_file(&at.root.join(rel_path), |_| {}) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("could not read {rel_path}: {e}");
                return Exit::CouldNotDetermine;
            }
        };
        if let Some(existing) = manifest.find(rel_path) {
            if existing.sha256 == hash {
                skipped += 1;
                continue;
            }
            eprintln!("{rel_path} is already listed with different contents; this version of `add` does not replace rows");
            return Exit::Attention;
        }
        added.push(Entry {
            path: rel_path.clone(),
            sha256: hash,
            bytes,
            source: source.to_string(),
            basis,
            note: note.to_string(),
            checked: today,
            added: today,
        });
    }
    for e in &added {
        println!("{} {}  {}  {}", if apply { "added" } else { "would add" }, e.path, human_bytes(e.bytes), basis);
    }
    println!("{} to add, {} already listed unchanged. Dates are {today} (UTC).", added.len(), skipped);
    if !apply {
        if !added.is_empty() {
            println!("Nothing written. Run again with --apply to write the manifest.");
        }
        return Exit::Fine;
    }
    if added.is_empty() {
        return Exit::Fine;
    }
    for e in added {
        if let Err(why) = manifest.insert(e) {
            eprintln!("{why}");
            return Exit::Attention;
        }
    }
    match sys::write_manifest(&at.manifest(), &manifest::render(&manifest)) {
        Ok(()) => {
            println!("Manifest written: {}", at.manifest().display());
            Exit::Fine
        }
        Err(e) => {
            eprintln!("could not write the manifest {}: {e}", at.manifest().display());
            Exit::CouldNotDetermine
        }
    }
}

const GB: u64 = 1024 * 1024 * 1024;

fn plan_cmd(at: &Where, shelves_path: &Path, only: &[String], budget_gb: Option<u64>, keep_free_gb: u64) -> Exit {
    if let Err(exit) = check_root(&at.root) {
        return exit;
    }
    let shelves = match load_shelves(shelves_path) {
        Ok(s) => s,
        Err(exit) => return exit,
    };
    let manifest = match load(at, true) {
        Ok(m) => m,
        Err(exit) => return exit,
    };
    let free = match sys::free_space(&at.root) {
        Ok(free) => free,
        Err(e) => {
            eprintln!("could not read the free space on {}: {e}", at.root.display());
            return Exit::CouldNotDetermine;
        }
    };
    let mut names: Vec<&str> = shelves.items.iter().map(|i| i.shelf.as_str()).collect();
    names.sort();
    names.dedup();
    if let Some(unknown) = only.iter().find(|s| !names.contains(&s.as_str())) {
        eprintln!("no shelf called {unknown:?} in the list; the shelves are: {}", names.join(", "));
        return Exit::CouldNotDetermine;
    }
    let plan = plan::plan(&shelves, &manifest, only);
    let mut current = "";
    for line in &plan.lines {
        let item = line.item;
        if item.shelf != current {
            println!("shelf {}", item.shelf);
            current = &item.shelf;
        }
        let (word, extra) = match line.status {
            Status::Have => ("have", String::new()),
            Status::Todo if line.listed_under > 0 => ("todo", format!("  ({} files already listed)", line.listed_under)),
            Status::Todo => ("todo", String::new()),
            Status::NeedsLook(why) => ("look", format!("  ({why})")),
        };
        let size = item.bytes.map_or("size ?".to_string(), |b| format!("about {}", human_bytes(b)));
        println!("  {:<5} {:<28} {:>16}  {:<8} {:<15} {}{}", word, item.id, size, item.method.as_str(), item.basis, item.dest, extra);
    }
    let how = |m: Method| plan.lines.iter().filter(|l| l.status == Status::Todo && l.item.method == m).count();
    println!(
        "\nTo fetch: {} items, about {} counting only known sizes ({} of unknown size are not counted, so the real total is larger). Already held: {}. Need a look first: {}.",
        plan.todo,
        human_bytes(plan.todo_bytes),
        plan.unknown_size,
        plan.have,
        plan.needs_look
    );
    println!("By method: {} downloads, {} rsync, {} mirrors.", how(Method::Download), how(Method::Rsync), how(Method::Mirror));
    let mut exit = Exit::Fine;
    match plan::fit(plan.todo_bytes, free, keep_free_gb.saturating_mul(GB)) {
        Fit::Fits { spare } => {
            println!("Free on the drive: {}. Keeping {} GB free, the fetch fits with {} to spare.", human_bytes(free), keep_free_gb, human_bytes(spare))
        }
        Fit::Short { missing } => {
            println!("Free on the drive: {}. Keeping {} GB free, the fetch is short by {}.", human_bytes(free), keep_free_gb, human_bytes(missing));
            exit = Exit::Attention;
        }
    }
    if let Some(budget) = budget_gb {
        let budget_bytes = budget.saturating_mul(GB);
        if plan.todo_bytes > budget_bytes {
            println!("Over the {budget} GB budget by {}.", human_bytes(plan.todo_bytes - budget_bytes));
            exit = Exit::Attention;
        } else {
            println!("Within the {budget} GB budget.");
        }
    }
    println!("Nothing was fetched. `library fetch` does that, one named batch at a time, and only with --apply.");
    exit
}

fn load_titles(path: &Path) -> Result<library_core::titles::Titles, Exit> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text.strip_prefix('\u{feff}').map(str::to_string).unwrap_or(text),
        Err(e) => {
            eprintln!("could not read the shelf titles {}: {e}", path.display());
            return Err(Exit::CouldNotDetermine);
        }
    };
    library_core::titles::parse(&text).map_err(|problems| {
        eprintln!("the shelf titles {} have problems and were not used:", path.display());
        for p in problems {
            eprintln!("  line {}: {}", p.line, p.why);
        }
        Exit::CouldNotDetermine
    })
}

fn load_shelves(path: &Path) -> Result<shelf::Shelves, Exit> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text.strip_prefix('\u{feff}').map(str::to_string).unwrap_or(text),
        Err(e) => {
            eprintln!("could not read the shelf list {}: {e}", path.display());
            return Err(Exit::CouldNotDetermine);
        }
    };
    shelf::parse(&text).map_err(|problems| {
        eprintln!("the shelf list {} has problems and was not used:", path.display());
        for p in problems {
            eprintln!("  line {}: {}", p.line, p.why);
        }
        Exit::CouldNotDetermine
    })
}

struct FetchOpts<'a> {
    shelves: &'a Path,
    only_shelves: &'a [String],
    only: &'a [String],
    keep_free_gb: u64,
    pause_secs: u64,
    apply: bool,
}

enum Outcome {
    Fetched,
    Failed,
    /// Failed in a way that makes the next item pointless or unkind (the server said slow down, the disk is full, the manifest could not be written): end the run.
    Stop,
}

fn fetch_cmd(at: &Where, o: &FetchOpts) -> Exit {
    if let Err(exit) = check_root(&at.root) {
        return exit;
    }
    let shelves = match load_shelves(o.shelves) {
        Ok(s) => s,
        Err(exit) => return exit,
    };
    let mut names: Vec<&str> = shelves.items.iter().map(|i| i.shelf.as_str()).collect();
    names.sort();
    names.dedup();
    if let Some(unknown) = o.only_shelves.iter().find(|s| !names.contains(&s.as_str())) {
        eprintln!("no shelf called {unknown:?} in the list; the shelves are: {}", names.join(", "));
        return Exit::CouldNotDetermine;
    }
    if let Some(unknown) = o.only.iter().find(|id| !shelves.items.iter().any(|i| &i.id == *id)) {
        eprintln!("no item with the id {unknown:?} in the list");
        return Exit::CouldNotDetermine;
    }
    if o.apply && o.only_shelves.is_empty() && o.only.is_empty() {
        eprintln!("--apply needs a batch: name it with --shelf or --only, so a fetch is never the whole list by accident");
        return Exit::Usage;
    }
    let _lock = if o.apply {
        match sys::lock(&at.manifest()) {
            Ok(lock) => Some(lock),
            Err(e) => {
                eprintln!("{e}");
                return Exit::CouldNotDetermine;
            }
        }
    } else {
        None
    };
    let mut manifest = match load(at, true) {
        Ok(m) => m,
        Err(exit) => return exit,
    };
    let allow_http = std::env::var_os("LIBRARY_ALLOW_HTTP").is_some();
    let plan = plan::plan(&shelves, &manifest, o.only_shelves);
    let mut batch: Vec<&shelf::Item> = Vec::new();
    let mut refused_by_name = false;
    for line in plan.lines.iter().filter(|l| o.only.is_empty() || o.only.contains(&l.item.id)) {
        let item = line.item;
        let named = o.only.contains(&item.id);
        let skip = match line.status {
            Status::Have => {
                println!("have   {}", item.id);
                continue;
            }
            Status::NeedsLook(why) => Some(format!("needs a look first: {why}")),
            Status::Todo => match fetch::refusal(item, allow_http) {
                Some(why) => Some(why),
                None if at.root.join(&item.dest).exists() => {
                    Some(format!("{} exists but is not in the manifest; it is not overwritten (`library add` records it)", item.dest))
                }
                None => None,
            },
        };
        if let Some(why) = skip {
            println!("skip   {:<28} ({why})", item.id);
            refused_by_name |= named;
            continue;
        }
        let part_len = std::fs::metadata(format!("{}{}", at.root.join(&item.dest).display(), rel::PART)).map(|m| m.len()).unwrap_or(0);
        let size = item.bytes.map_or("size ?".to_string(), |b| format!("about {}", human_bytes(b)));
        let resume = if part_len > 0 { format!("  (continues from {})", human_bytes(part_len)) } else { String::new() };
        println!("{} {:<28} {:>16}  {}{resume}", if o.apply { "queue " } else { "fetch " }, item.id, size, item.dest);
        batch.push(item);
    }
    let known: u64 = batch.iter().filter_map(|i| i.bytes).sum();
    let unknown = batch.iter().filter(|i| i.bytes.is_none()).count();
    println!("\n{} items to fetch, about {} counting known sizes ({unknown} of unknown size).", batch.len(), human_bytes(known));
    let keep = o.keep_free_gb.saturating_mul(GB);
    let mut exit = if refused_by_name { Exit::Attention } else { Exit::Fine };
    match sys::free_space(&at.root) {
        Ok(free) => match plan::fit(known, free, keep) {
            Fit::Fits { spare } => {
                println!("Free on the drive: {}. Keeping {} GB free, this fits with {} to spare.", human_bytes(free), o.keep_free_gb, human_bytes(spare))
            }
            Fit::Short { missing } => {
                println!("Free on the drive: {}. Keeping {} GB free, this is short by {}.", human_bytes(free), o.keep_free_gb, human_bytes(missing));
                exit = Exit::Attention;
            }
        },
        Err(e) => {
            eprintln!("could not read the free space on {}: {e}", at.root.display());
            return Exit::CouldNotDetermine;
        }
    }
    if !o.apply {
        println!("Nothing written and no network used. Run again with --apply to fetch these {} items, one at a time.", batch.len());
        return exit;
    }
    if exit == Exit::Attention && known > 0 && sys::free_space(&at.root).is_ok_and(|free| matches!(plan::fit(known, free, keep), Fit::Short { .. })) {
        println!("Not starting: the batch does not fit. Name a smaller batch, or lower --keep-free-gb.");
        return exit;
    }
    let today = sys::today();
    let (mut fetched, mut failed) = (0usize, 0usize);
    let mut stopped = false;
    for (n, item) in batch.iter().enumerate() {
        if n > 0 && o.pause_secs > 0 {
            std::thread::sleep(Duration::from_secs(o.pause_secs));
        }
        println!("[{}/{}] {}", n + 1, batch.len(), item.id);
        match fetch_one(at, item, &mut manifest, today, keep) {
            Outcome::Fetched => fetched += 1,
            Outcome::Failed => failed += 1,
            Outcome::Stop => {
                failed += 1;
                stopped = true;
                break;
            }
        }
    }
    let left = batch.len() - fetched - failed;
    println!("\nFetched {fetched}, failed {failed}{}.", if stopped { format!(", {left} not tried (the run stopped)") } else { String::new() });
    if failed > 0 || refused_by_name { Exit::Attention } else { Exit::Fine }
}

fn fetch_one(at: &Where, item: &shelf::Item, manifest: &mut Manifest, today: library_core::date::Date, keep: u64) -> Outcome {
    let dest = at.root.join(&item.dest);
    let name = fetch::file_name(&item.dest);
    let part = dest.with_file_name(format!("{name}{}", rel::PART));
    if dest.exists() {
        eprintln!("  {} exists now and is not overwritten", item.dest);
        return Outcome::Failed;
    }
    if let Some(parent) = dest.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            eprintln!("  could not create {}: {e}", parent.display());
            return Outcome::Failed;
        }
        // a folder inside the library can be a junction or a link to somewhere else: the file goes only where the library really is
        match (std::fs::canonicalize(parent), std::fs::canonicalize(&at.root)) {
            (Ok(real), Ok(root)) if real.starts_with(&root) => {}
            (real, _) => {
                eprintln!(
                    "  {} leads outside the library folder{}; nothing was fetched into it",
                    parent.display(),
                    real.map_or_else(|e| format!(" (could not be resolved: {e})"), |_| String::new())
                );
                return Outcome::Failed;
            }
        }
    }
    let root = at.root.clone();
    let check = move |remaining: u64| -> Result<(), String> {
        match sys::free_space(&root) {
            Ok(free) if free >= remaining.saturating_add(keep) => Ok(()),
            Ok(free) => {
                Err(format!("not enough free space: {} free, {} still to come, keeping {} free", human_bytes(free), human_bytes(remaining), human_bytes(keep)))
            }
            Err(e) => Err(format!("could not read the free space: {e}")),
        }
    };
    let mut last = Instant::now();
    let mut progress = |have: u64, total: Option<u64>| {
        if last.elapsed() >= Duration::from_secs(10) {
            last = Instant::now();
            eprintln!("  {} of {}", human_bytes(have), total.map_or("?".to_string(), human_bytes));
        }
    };
    let done = match sys::http::download(&item.url, &part, item.bytes, &check, &mut progress) {
        Ok(done) => done,
        Err(e) => {
            eprintln!("  failed: {e}");
            return match e {
                DownloadError::Status { code: 429 | 503, .. } => {
                    eprintln!("  stopping the run so the server is not hammered; try again later");
                    Outcome::Stop
                }
                DownloadError::Refused(_) => Outcome::Stop,
                DownloadError::Network(_) | DownloadError::Incomplete { .. } => {
                    eprintln!("  the partial file is kept; run the same command again to continue it");
                    Outcome::Failed
                }
                _ => Outcome::Failed,
            };
        }
    };
    if done.resumed_from > 0 {
        println!("  continued from {}", human_bytes(done.resumed_from));
    }
    if item.sum.is_empty() {
        println!("  the site publishes no checksum for this file; recording its SHA-256 {}", &done.sha256[..12]);
    } else {
        let algo = fetch::sum_algo(&item.sum).expect("refusal() already rejected an unrecognised checksum address");
        let text = match sys::http::fetch_text(&item.sum) {
            Ok(text) => text,
            Err(e) => {
                eprintln!("  downloaded, but the checksum file could not be read ({e}); the file stays as {name}{} and a rerun will check it", rel::PART);
                return Outcome::Failed;
            }
        };
        let Some(expected) = fetch::parse_sum(&text, name, algo) else {
            eprintln!("  downloaded, but the checksum file does not list {name}; the file stays as {name}{}", rel::PART);
            return Outcome::Failed;
        };
        let actual = match algo {
            fetch::Algo::Sha256 => done.sha256.clone(),
            fetch::Algo::Md5 => match sys::md5_file(&part) {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("  could not read the file back to check it: {e}");
                    return Outcome::Failed;
                }
            },
        };
        if actual != expected {
            let bad = dest.with_file_name(format!("{name}{}", rel::BAD));
            // an earlier set-aside file is replaced, but never a file the manifest lists
            if manifest.find(&format!("{}{}", item.dest, rel::BAD)).is_none() {
                let _ = std::fs::remove_file(&bad);
            }
            let moved = !bad.exists() && std::fs::rename(&part, &bad).is_ok();
            let _ = std::fs::remove_file(sys::http::meta_path(&part));
            eprintln!(
                "  CHECKSUM MISMATCH: the site says {expected}, the file is {actual}. It is {} and is not in the manifest.",
                if moved { format!("set aside as {name}{}", rel::BAD) } else { "left as the partial file".to_string() }
            );
            return Outcome::Failed;
        }
        println!("  checksum matches the one the site publishes");
    }
    if let Err(e) = sys::http::finish(&part, &dest) {
        eprintln!("  could not move the file into place: {e}");
        return Outcome::Failed;
    }
    let mut note = item.note.clone();
    if let Some(size_note) = fetch::size_note(item.bytes, done.bytes) {
        eprintln!("  note: {size_note}");
        if !note.is_empty() {
            note.push_str("; ");
        }
        note.push_str(&size_note);
    }
    let sha = done.sha256.clone();
    let entry = Entry {
        path: item.dest.clone(),
        sha256: done.sha256,
        bytes: done.bytes,
        source: item.url.clone(),
        basis: item.basis,
        note,
        checked: today,
        added: today,
    };
    if let Err(why) = manifest.insert(entry) {
        eprintln!("  {why}");
        return Outcome::Failed;
    }
    if let Err(e) = sys::write_manifest(&at.manifest(), &manifest::render(manifest)) {
        eprintln!("  the file is in place at {} but the manifest could not be written ({e}); `library add` will record it", item.dest);
        return Outcome::Stop;
    }
    println!("  fetched {} ({}), SHA-256 {}", item.dest, human_bytes(done.bytes), &sha[..12]);
    Outcome::Fetched
}

fn settle_cmd(at: &Where, paths: &[String], basis: Basis, note: &str, change: bool, apply: bool) -> Exit {
    if note.trim().is_empty() {
        eprintln!("--note must say why the basis holds (the license and where it was read)");
        return Exit::Usage;
    }
    if let Err(exit) = check_root(&at.root) {
        return exit;
    }
    let _lock = if apply {
        match sys::lock(&at.manifest()) {
            Ok(lock) => Some(lock),
            Err(e) => {
                eprintln!("{e}");
                return Exit::CouldNotDetermine;
            }
        }
    } else {
        None
    };
    let mut manifest = match load(at, false) {
        Ok(m) => m,
        Err(exit) => return exit,
    };
    let mut targets = Vec::new();
    for path in paths {
        if Path::new(path).is_absolute() {
            match sys::inside(&at.root, Path::new(path)) {
                Ok(Some(rel_path)) => targets.push(if rel_path.is_empty() { ".".to_string() } else { rel_path }),
                _ => {
                    eprintln!("{path} is not inside the library folder {}", at.root.display());
                    return Exit::CouldNotDetermine;
                }
            }
        } else {
            targets.push(path.clone());
        }
    }
    let plan = match settle::plan(&manifest, &targets, change) {
        Ok(plan) => plan,
        Err(why) => {
            eprintln!("{why}");
            return Exit::CouldNotDetermine;
        }
    };
    if !plan.unmatched.is_empty() {
        for target in &plan.unmatched {
            eprintln!("no manifest row matches {target}");
        }
        eprintln!("Nothing was changed: a settle either applies to everything named or to nothing.");
        return Exit::CouldNotDetermine;
    }
    for &i in &plan.change {
        let entry = &manifest.entries[i];
        println!("{} {}  {} -> {}", if apply { "settled" } else { "would settle" }, entry.path, entry.basis, basis);
    }
    for (path, current) in &plan.skipped {
        println!("skip {path}  already {current} (--change replaces a settled basis)");
    }
    println!("{} to settle as {basis}, {} skipped.", plan.change.len(), plan.skipped.len());
    if !apply {
        if !plan.change.is_empty() {
            println!("Nothing written. Run again with --apply to write the manifest.");
        }
        return Exit::Fine;
    }
    if plan.change.is_empty() {
        return Exit::Fine;
    }
    settle::apply(&mut manifest, &plan, basis, note, sys::today());
    match sys::write_manifest(&at.manifest(), &manifest::render(&manifest)) {
        Ok(()) => {
            println!("Manifest written: {}", at.manifest().display());
            Exit::Fine
        }
        Err(e) => {
            eprintln!("could not write the manifest {}: {e}", at.manifest().display());
            Exit::CouldNotDetermine
        }
    }
}

fn serve_cmd(at: &Where, port: u16, program: Option<&Path>, only: &[String], run: bool) -> Exit {
    if let Err(exit) = check_root(&at.root) {
        return exit;
    }
    let manifest = match load(at, false) {
        Ok(m) => m,
        Err(exit) => return exit,
    };
    let walked = match sys::walk(&at.root) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("could not list the library folder {}: {e}", at.root.display());
            return Exit::CouldNotDetermine;
        }
    };
    let on_disk: HashMap<String, u64> = walked.files.iter().map(|(p, b)| (rel::key(p), *b)).collect();
    let selection = serve::select(&manifest, &on_disk, only);
    for (path, bytes) in &selection.serve {
        println!("serve  {path}  {}", human_bytes(*bytes));
    }
    for (path, why) in &selection.skipped {
        println!("skip   {path}  ({})", why.describe());
    }
    let paths: Vec<String> = selection.serve.iter().map(|(p, _)| at.root.join(p).display().to_string()).collect();
    let args = match serve::args(port, &paths) {
        Ok(args) => args,
        Err(why) => {
            eprintln!("{why}");
            return Exit::Attention;
        }
    };
    let exe = match program {
        Some(path) if path.is_file() => Some(path.to_path_buf()),
        Some(path) => {
            eprintln!("{} is not a file", path.display());
            return Exit::CouldNotDetermine;
        }
        None => sys::find_kiwix_serve(&at.root),
    };
    let Some(exe) = exe else {
        println!(
            "
kiwix-serve.exe is not unpacked yet. The library holds the zip under tools; unpack it there (PowerShell):"
        );
        println!(r"  Expand-Archive -Path '{0}\tools\kiwix-tools_win-x86_64-3.8.1.zip' -DestinationPath '{0}\tools\kiwix-tools'", at.root.display());
        println!("then run this command again.");
        return Exit::Attention;
    };
    let quote = |a: &String| if a.contains(' ') { format!("\"{a}\"") } else { a.clone() };
    println!(
        "
Command: {} {}",
        exe.display(),
        args.iter().map(quote).collect::<Vec<_>>().join(" ")
    );
    println!("Address: {} (this machine only)", serve::url(port));
    if !run {
        println!("Nothing started. Run again with --run to start the server; stop it with Ctrl+C.");
        return Exit::Fine;
    }
    if !sys::port_is_free(port) {
        eprintln!("port {port} is already in use (another copy of this server or another tool); choose another with --port");
        return Exit::CouldNotDetermine;
    }
    println!("Serving {} ZIM files at {} (Ctrl+C to stop)", selection.serve.len(), serve::url(port));
    match std::process::Command::new(&exe).args(&args).status() {
        Ok(status) if status.success() => Exit::Fine,
        Ok(status) => {
            eprintln!("kiwix-serve ended with {status}");
            Exit::Attention
        }
        Err(e) => {
            eprintln!("could not start {}: {e}", exe.display());
            Exit::CouldNotDetermine
        }
    }
}

fn ui_cmd(at: &Where, shelves_path: Option<&Path>, titles_path: Option<&Path>, port: u16, serve_port: u16) -> Exit {
    if port < 1024 {
        eprintln!("port {port} is a privileged port; use 1024 or higher");
        return Exit::Usage;
    }
    let shelves = match shelves_path.map(load_shelves).transpose() {
        Ok(s) => s,
        Err(exit) => return exit,
    };
    let titles = match titles_path.map(load_titles).transpose() {
        Ok(t) => t.unwrap_or_default(),
        Err(exit) => return exit,
    };
    // a titled shelf the shelf list never uses is most likely a misspelled id: say so rather than leave the real shelf untitled without a word
    if let Some(list) = &shelves {
        for t in &titles.shelves {
            if !list.items.iter().any(|i| i.shelf == t.id) {
                eprintln!("the shelf titles name shelf {}, which the shelf list does not use", t.id);
            }
        }
    }
    let src = std::sync::Arc::new(window::Source::new(at.root.clone(), at.manifest(), shelves, serve_port).with_titles(titles));
    // a drive that cannot be read at the start is said here and in the page; the window stays up so it can pick up once the drive is unlocked
    if let Err(why) = window::snapshot(&src, &library_ui::Query { fresh: true, ..Default::default() }) {
        eprintln!("the first read failed: {why}");
    }
    let provider = {
        let src = src.clone();
        Box::new(move |query: &library_ui::Query| window::snapshot(&src, query))
    };
    let running = match library_ui::start(library_ui::Config { port, provider }) {
        Ok(running) => running,
        Err(why) => {
            eprintln!("{why}");
            return Exit::CouldNotDetermine;
        }
    };
    println!("Library window: {} (this machine only; Ctrl+C to stop)", running.url());
    running.wait();
    Exit::Fine
}
