//! Installs, updates and removes. Nothing here knows about the window.
//!
//! New files are unpacked beside the old ones first and swapped in at the end, so a failed install leaves what was there. Only files
//! setup wrote are ever removed: `installed.json` lists them.
/// This program without the tools packed behind it: opens tools from the Start menu, shows their pages, and uninstalls.
pub use crate::catalog::APP;
use crate::catalog::{self, LAUNCHER, Tool, exe};
use crate::win::{self, Value};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const RECORD: &str = "installed.json";
const MARK: &[u8; 8] = b"HOMETOOL";
/// The value Launch Deck itself writes, so its own switch shows the same.
const RUN_NAME: &str = "launch-deck";

/// Tools that were part of the package up to 0.6.2: name, folder, and what they put in the install folder. An update removes them.
const RETIRED: [(&str, &str, &[&str]); 4] = [
    ("Library", "library", &["library.exe", "library-app.exe"]),
    ("Museum Wing", "museum-wing", &["museum-wing.exe"]),
    ("Reddit Search", "reddit-search", &["rdt.exe"]),
    ("Broadcast", "broadcast", &["broadcast.exe", "lw.exe", "limit-watchdog-skill"]),
];

/// Where things go. `scratch` keeps everything in one folder, for trying setup out.
#[derive(Clone)]
pub struct Places {
    pub dir: PathBuf,
    pub menu: PathBuf,
    pub desktop: PathBuf,
    pub deck: PathBuf,
    pub key: String,
    pub run: String,
    /// The switch for the daily look for a newer version, and its last answer.
    pub updates: PathBuf,
    /// The folder everything is kept in, for a try.
    pub scratch: Option<PathBuf>,
}

impl Places {
    pub fn real() -> Places {
        let key = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\HomeTools".to_string();
        let home = std::env::var_os("LAUNCH_DECK_HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
        let user = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default());
        Places {
            dir: win::read_text(&key, "InstallLocation")
                .filter(|d| !d.is_empty())
                .map_or_else(|| win::local_app_data().join("Programs").join("Home Tools"), PathBuf::from),
            menu: win::start_menu().join("Home Tools"),
            desktop: win::desktop(),
            deck: home.unwrap_or_else(|| user.join(".launch-deck")),
            key,
            run: r"Software\Microsoft\Windows\CurrentVersion\Run".into(),
            updates: win::local_app_data().join("home-tools").join("updates.json"),
            scratch: None,
        }
    }

    /// The places of the installed copy in `dir`. Those of a try are around that folder.
    pub fn around(dir: &Path, usual: Places) -> Places {
        let tried = dir
            .parent()
            .map(Places::scratch)
            .filter(|s| win::read_text(&s.key, "InstallLocation").is_some());
        Places {
            dir: dir.into(),
            ..tried.unwrap_or(usual)
        }
    }

    pub fn scratch(root: &Path) -> Places {
        let name: String = root
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect();
        let base = format!(r"Software\home-tools-try\{name}");
        Places {
            dir: root.join("Home Tools"),
            menu: root.join("Start menu"),
            desktop: root.join("Desktop"),
            deck: root.join(".launch-deck"),
            run: format!(r"{base}\Run"),
            key: format!(r"{base}\Uninstall"),
            updates: root.join("updates.json"),
            scratch: Some(root.into()),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Choice {
    /// Folder names from tools.toml.
    pub tools: Vec<String>,
    pub menu: bool,
    pub desktop: bool,
    /// Launch Deck starts with Windows.
    pub startup: bool,
}

impl Choice {
    pub fn all() -> Choice {
        Choice {
            tools: catalog::load().into_iter().map(|t| t.folder).collect(),
            menu: true,
            desktop: false,
            startup: true,
        }
    }
}

/// The tools of a profile: Launch Deck, which opens the others, and one group from tools.toml.
pub fn profile(name: &str) -> Result<Vec<String>, String> {
    let all = catalog::load();
    if name != "everything" && !all.iter().any(|t| t.group == name) {
        let groups: BTreeSet<&str> = all.iter().map(|t| t.group.as_str()).collect();
        let names: Vec<&str> = groups.into_iter().collect();
        return Err(format!(
            "There is no profile named {name}. There are: everything, {}.",
            names.join(", ")
        ));
    }
    let wanted = |t: &Tool| name == "everything" || t.group == name || t.folder == LAUNCHER;
    Ok(all.into_iter().filter(wanted).map(|t| t.folder).collect())
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Record {
    /// The version each tool came from: they can be installed one at a time.
    pub versions: BTreeMap<String, String>,
    pub choice: Choice,
    files: Vec<String>,
    shortcuts: Vec<PathBuf>,
    /// Launch Deck's settings as setup wrote them. Changed since then, they are the person's own.
    deck_settings: Option<String>,
}

impl Record {
    /// The oldest version among these tools. None: none of them is installed.
    pub fn oldest(&self, tools: &[String]) -> Option<&str> {
        let number = |v: &str| v.split('.').map(|n| n.parse().unwrap_or(0)).collect::<Vec<u32>>();
        let had = self.versions.iter().filter(|(t, _)| tools.contains(t)).map(|(_, v)| v.as_str());
        had.min_by_key(|v| number(v))
    }
}

pub fn record(dir: &Path) -> Option<Record> {
    serde_json::from_slice(&fs::read(dir.join(RECORD)).ok()?).ok()
}

/// Installed tools that are not part of the package any more.
pub fn retired(rec: &Record) -> Vec<&'static str> {
    let had = RETIRED.iter().filter(|(_, folder, _)| rec.versions.contains_key(*folder));
    had.map(|(name, ..)| *name).collect()
}

fn from_retired(rel: &str) -> bool {
    let top = rel.split('/').next().unwrap_or(rel);
    RETIRED
        .iter()
        .any(|(_, folder, files)| files.contains(&top) || rel == format!("icons/{folder}.ico"))
}

/// The zip packed behind this program, if there is one.
pub fn payload(program: &Path) -> Option<Vec<u8>> {
    let mut f = fs::File::open(program).ok()?;
    let end = f.seek(SeekFrom::End(-16)).ok()?;
    let mut tail = [0; 16];
    f.read_exact(&mut tail).ok()?;
    let len = u64::from_le_bytes(tail[..8].try_into().ok()?);
    if &tail[8..] != MARK || len > end {
        return None;
    }
    f.seek(SeekFrom::Start(end - len)).ok()?;
    let mut out = vec![0; len as usize];
    f.read_exact(&mut out).ok()?;
    Some(out)
}

/// Puts the zip, or one tool out of it, behind the program: what the release ships.
pub fn pack(program: &Path, zip: &Path, out: &Path, only: Option<&str>) -> Result<(), String> {
    let (mut all, mut zip) = (alone(program)?, fs::read(zip).map_err(|e| format!("{}: {e}", zip.display()))?);
    if let Some(t) = only {
        zip = one_tool(zip, t)?;
    }
    all.extend(&zip);
    all.extend((zip.len() as u64).to_le_bytes());
    all.extend(MARK);
    fs::write(out, all).map_err(|e| format!("{}: {e}", out.display()))
}

fn one_tool(zip: Vec<u8>, tool: &str) -> Result<Vec<u8>, String> {
    let (mut from, tools) = (Pack::read(zip)?, catalog::load());
    let mut to = zip::ZipWriter::new(Cursor::new(vec![]));
    let mut found = false;
    for (rel, i, _) in from.files.clone() {
        let own = owner(&rel, &tools) == Some(tool);
        if own || rel == "LICENSE" {
            let f = from.zip.by_index_raw(i).map_err(|e| e.to_string())?;
            to.raw_copy_file(f).map_err(|e| e.to_string())?;
            found |= own;
        }
    }
    if !found {
        return Err(format!("There is no tool named {tool} in the zip."));
    }
    Ok(to.finish().map_err(|e| e.to_string())?.into_inner())
}

/// The program without a zip behind it.
fn alone(program: &Path) -> Result<Vec<u8>, String> {
    let mut b = fs::read(program).map_err(|e| format!("{}: {e}", program.display()))?;
    if let Some(z) = payload(program) {
        b.truncate(b.len() - 16 - z.len());
    }
    Ok(b)
}

/// The tool a packed file belongs to. None: it always comes along.
fn owner<'a>(rel: &str, tools: &'a [Tool]) -> Option<&'a str> {
    if let Some(t) = rel.strip_prefix("icons/").and_then(|i| i.strip_suffix(".ico")) {
        return tools.iter().map(|x| x.folder.as_str()).find(|x| *x == t);
    }
    let top = rel.split('/').next().unwrap_or(rel);
    let extra = |t: &Tool| {
        catalog::folders(&[&t.folder])
            .iter()
            .any(|f| f.extra.iter().any(|x| top == format!("{}-{x}", f.folder)))
    };
    tools
        .iter()
        .find(|t| t.programs.iter().any(|p| top == exe(p)) || extra(t))
        .map(|t| t.folder.as_str())
}

pub struct Pack {
    zip: zip::ZipArchive<Cursor<Vec<u8>>>,
    /// Path in the install folder, place in the zip, size.
    files: Vec<(String, usize, u64)>,
}

impl Pack {
    pub fn read(bytes: Vec<u8>) -> Result<Pack, String> {
        let wrong = |e: zip::result::ZipError| format!("This setup file is damaged ({e}). Download it again.");
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(wrong)?;
        let mut files = vec![];
        for i in 0..zip.len() {
            let f = zip.by_index(i).map_err(wrong)?;
            let name = f.name().map_err(wrong)?.replace('\\', "/");
            // Everything is in one folder named after the release.
            let rel = name.split_once('/').map_or("", |(_, r)| r);
            if f.is_dir() || rel.is_empty() || rel.ends_with('/') {
                continue;
            }
            if !Path::new(rel).components().all(|c| matches!(c, Component::Normal(_))) {
                return Err(format!("This setup file has a wrong path in it: {rel}"));
            }
            files.push((rel.to_string(), i, f.size()));
        }
        Ok(Pack { zip, files })
    }

    /// The tools in this setup file: all of them, or one.
    pub fn offers(&self) -> Vec<String> {
        let sizes = self.sizes();
        catalog::load()
            .into_iter()
            .map(|t| t.folder)
            .filter(|t| sizes.contains_key(t))
            .collect()
    }

    /// Bytes on the disk for each tool, and for what always comes along ("").
    pub fn sizes(&self) -> BTreeMap<String, u64> {
        let tools = catalog::load();
        let mut out = BTreeMap::new();
        for (rel, _, n) in &self.files {
            *out.entry(owner(rel, &tools).unwrap_or("").to_string()).or_insert(0) += n;
        }
        out
    }
}

/// Programs of these tools that run from the folder, with the name to call them. This program is not counted.
fn running(dir: &Path, which: &[String]) -> Vec<(u32, String)> {
    let (me, tools) = (std::process::id(), catalog::load());
    let mut out = vec![];
    for (pid, path) in win::programs() {
        if pid == me || !inside(&path, dir) {
            continue;
        }
        let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        match owner(&file.to_lowercase(), &tools).and_then(|o| tools.iter().find(|t| t.folder == o)) {
            Some(t) if which.contains(&t.folder) => out.push((pid, t.name.clone())),
            Some(_) => {}
            None if file.eq_ignore_ascii_case(APP) => out.push((pid, WINDOWS.into())),
            None => out.push((pid, file)),
        }
    }
    out
}

/// What an open window of a tool's page is called: this program shows it.
const WINDOWS: &str = "the open tool windows";

/// Launch Deck runs from this folder.
pub fn deck_runs(dir: &Path) -> bool {
    let deck = dir.join(exe(LAUNCHER));
    win::programs().iter().any(|(_, p)| same(p, &deck))
}

pub fn close_deck(dir: &Path) {
    let deck = dir.join(exe(LAUNCHER));
    for (pid, _) in win::programs().iter().filter(|(_, p)| same(p, &deck)) {
        win::end(*pid);
    }
}

fn same(a: &Path, b: &Path) -> bool {
    a.file_name().map(|n| n.to_ascii_lowercase()) == b.file_name().map(|n| n.to_ascii_lowercase()) && full(a) == full(b)
}

/// What to call the running programs, each once.
pub fn running_names(dir: &Path, which: &[String]) -> Vec<String> {
    let names: BTreeSet<String> = running(dir, which).into_iter().map(|(_, n)| n).collect();
    names.into_iter().collect()
}

pub fn close_running(dir: &Path, which: &[String]) -> Result<(), String> {
    for (pid, name) in running(dir, which) {
        if !win::end(pid) && running(dir, which).iter().any(|(p, _)| *p == pid) {
            return Err(format!("{name} did not close."));
        }
    }
    Ok(())
}

fn none_running(dir: &Path, which: &[String]) -> Result<(), String> {
    let busy = running_names(dir, which);
    if busy.is_empty() {
        Ok(())
    } else {
        Err(format!("Close these first: {}.", busy.join(", ")))
    }
}

/// The path as Windows itself writes it. A folder can also be named by a short name such as `HOMETO~1`, or reached through a link.
fn full(path: &Path) -> PathBuf {
    match (fs::canonicalize(path), path.parent(), path.file_name()) {
        (Ok(p), ..) => PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\")),
        (Err(_), Some(up), Some(name)) if !up.as_os_str().is_empty() => full(up).join(name),
        _ => path.into(),
    }
}

fn inside(path: &Path, dir: &Path) -> bool {
    let low = |p: &Path| full(p).to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    low(path).starts_with(&format!("{}\\", low(dir)))
}

/// A folder someone picked: an empty or new one is used as it is, any other gets a folder of our own inside.
pub fn settle(picked: &Path) -> PathBuf {
    let empty = fs::read_dir(picked).map_or(true, |mut d| d.next().is_none());
    if picked.parent().is_some() && (empty || record(picked).is_some()) {
        picked.into()
    } else {
        picked.join("Home Tools")
    }
}

fn check_dir(dir: &Path) -> Result<(), String> {
    if !dir.is_absolute() || dir.parent().is_none() {
        return Err(format!("{} is not a folder setup can use.", dir.display()));
    }
    let full = fs::read_dir(dir).is_ok_and(|mut d| d.next().is_some());
    // A run that was cut off leaves only the unpacked files.
    let ours = record(dir).is_some()
        || (full && fs::read_dir(dir).is_ok_and(|d| d.flatten().all(|e| [".new", ".old"].iter().any(|n| e.file_name() == *n))));
    if full && !ours {
        return Err(format!("{} has other files in it. Pick an empty folder.", dir.display()));
    }
    Ok(())
}

fn at(e: std::io::Error, p: &Path) -> String {
    match e.raw_os_error() {
        Some(112) => "The drive is full. Nothing was changed.".into(),
        Some(5) => format!("Windows did not allow writing to {}.", p.display()),
        Some(32) => format!("{} is in use by another program.", p.display()),
        _ => format!("{}: {e}", p.display()),
    }
}

fn mkdir(p: &Path) -> Result<(), String> {
    fs::create_dir_all(p).map_err(|e| at(e, p))
}

/// Moves files into place and can put every one of them back.
struct Swap<'a> {
    dir: &'a Path,
    moved: Vec<(PathBuf, PathBuf)>,
}

impl Swap<'_> {
    fn go(&mut self, from: PathBuf, to: PathBuf) -> Result<(), String> {
        mkdir(to.parent().unwrap_or(self.dir))?;
        fs::rename(&from, &to).map_err(|e| at(e, &to))?;
        self.moved.push((from, to));
        Ok(())
    }
    /// The file now at `rel` makes room.
    fn aside(&mut self, rel: &str) -> Result<(), String> {
        let here = self.dir.join(rel);
        if here.exists() {
            self.go(here, self.dir.join(".old").join(rel))
        } else {
            Ok(())
        }
    }
    fn back(self) {
        for (from, to) in self.moved.into_iter().rev() {
            let _ = fs::rename(to, from);
        }
    }
}

/// Removes the folders that held these files, when nothing is left in them.
fn prune(dir: &Path, files: &[String]) {
    let mut dirs: BTreeSet<PathBuf> = BTreeSet::new();
    for f in files {
        dirs.extend(
            Path::new(f)
                .ancestors()
                .skip(1)
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| dir.join(p)),
        );
    }
    for d in dirs.into_iter().rev() {
        let _ = fs::remove_dir(d); // fails when something is in it, which is what we want
    }
}

fn icon(folder: &str) -> &'static [u8] {
    macro_rules! icons { ($($n:literal),*) => { match folder { $($n => include_bytes!(concat!("../assets/icons/", $n, ".ico")),)* _ => include_bytes!("../assets/icons/house.ico") } } }
    icons!(
        "launch-deck",
        "budget-peek",
        "shop-hub",
        "health-suite",
        "game-night",
        "lane-check",
        "card-ledger",
        "jbod",
        "space-hunter",
        "drive-flipper"
    )
}

#[derive(Debug)]
pub struct Done {
    /// Launch Deck's settings were someone's own and were left alone.
    pub deck_kept: bool,
    /// Things that did not work and do not stop the tools from working.
    pub notes: Vec<String>,
}

/// Installs the chosen ones of the tools in `pack`. Tools it has and that are not chosen are removed; tools it does not have stay.
/// `step` hears each tool as it is unpacked.
pub fn install(pack: &mut Pack, me: &Path, p: &Places, c: &Choice, mut step: impl FnMut(&str)) -> Result<Done, String> {
    let tools: Vec<Tool> = catalog::load().into_iter().filter(|t| c.tools.contains(&t.folder)).collect();
    if tools.is_empty() {
        return Err("No tool is chosen.".into());
    }
    check_dir(&p.dir)?;
    let (offers, all) = (pack.offers(), catalog::load());
    none_running(&p.dir, &offers)?;
    let old = record(&p.dir);
    let (new, aside) = (p.dir.join(".new"), p.dir.join(".old"));
    let clean = || {
        let _ = fs::remove_dir_all(&new);
        let _ = fs::remove_dir_all(&aside);
    };
    clean();
    let fresh = !p.dir.exists();
    let unpacked = unpack(pack, me, &new, &tools, &mut step);
    let files = match unpacked {
        Ok(f) => f,
        Err(e) => {
            clean();
            if fresh {
                let _ = fs::remove_dir(&p.dir);
            }
            return Err(e);
        }
    };
    let gone = old.iter().flat_map(|r| &r.files).filter(|f| !files.contains(f)).cloned();
    let (stay, gone): (Vec<String>, Vec<String>) = gone.partition(|f| match owner(f, &all) {
        Some(t) => !offers.iter().any(|o| o == t),
        None => offers.len() < all.len() && !from_retired(f),
    });
    let mut swap = Swap {
        dir: &p.dir,
        moved: vec![],
    };
    let moved = (|| {
        for f in files.iter().chain(&gone) {
            swap.aside(f)?;
        }
        for f in &files {
            swap.go(new.join(f), p.dir.join(f))?;
        }
        Ok(())
    })();
    if let Err(e) = moved {
        swap.back();
        clean();
        return Err(e);
    }
    clean();
    prune(&p.dir, &gone);

    // From here on the tools are in place, so a problem is a note.
    let mut notes = vec![];
    let left_out = old.as_ref().map(retired).unwrap_or_default();
    if !left_out.is_empty() {
        notes.push(format!(
            "No longer part of Home Tools, and removed: {}. What you saved in them is still on this computer. Version 0.6.2 still has them.",
            left_out.join(", ")
        ));
    }
    let had = old.as_ref().map(|r| r.shortcuts.clone()).unwrap_or_default();
    let (again, mut links): (Vec<PathBuf>, Vec<PathBuf>) = had
        .into_iter()
        .partition(|l| tool_of(l, &all).is_none_or(|t| offers.contains(&t.folder)));
    for l in &again {
        drop_shortcut(l, &p.dir);
    }
    links.extend(shortcuts(p, c, &tools, &again, &mut notes));
    let mut versions = old.as_ref().map(|r| r.versions.clone()).unwrap_or_default();
    versions.retain(|t, _| !offers.contains(t) && all.iter().any(|a| a.folder == *t));
    versions.extend(tools.iter().map(|t| (t.folder.clone(), VERSION.to_string())));
    let mut choice = Choice {
        tools: all
            .iter()
            .filter(|t| versions.contains_key(&t.folder))
            .map(|t| t.folder.clone())
            .collect(),
        ..c.clone()
    };
    if let Some(o) = old.as_ref().filter(|_| offers.len() < all.len()) {
        // One more tool does not change what was chosen for the others.
        choice = Choice {
            tools: choice.tools,
            ..o.choice.clone()
        };
    }
    if offers.iter().any(|t| t == LAUNCHER) {
        choice.startup = c.startup;
        startup(p, c.startup && versions.contains_key(LAUNCHER), &mut notes);
    }
    let mut rec = Record {
        versions,
        choice,
        files: files.into_iter().chain(stay).collect(),
        shortcuts: links,
        deck_settings: old.and_then(|r| r.deck_settings),
    };
    let deck_kept = deck_settings(p, &mut rec, &mut notes);
    save(p, &rec, &mut notes)?;
    Ok(Done { deck_kept, notes })
}

/// Writes the list of what is installed, and the entry in Windows' own list.
fn save(p: &Places, rec: &Record, notes: &mut Vec<String>) -> Result<(), String> {
    let size: u64 = rec
        .files
        .iter()
        .filter_map(|f| fs::metadata(p.dir.join(f)).ok())
        .map(|m| m.len())
        .sum();
    let file = p.dir.join(RECORD);
    fs::write(&file, serde_json::to_vec_pretty(rec).expect("plain data")).map_err(|e| at(e, &file))?;
    let app = p.dir.join(APP);
    let run = |what: &str| format!("\"{}\" {what}", app.display());
    let listed = win::write_key(
        &p.key,
        &[
            ("DisplayName", Value::Text("Home Tools")),
            ("DisplayVersion", Value::Text(rec.oldest(&rec.choice.tools).unwrap_or(VERSION))),
            ("DisplayIcon", Value::Text(&app.to_string_lossy())),
            ("Publisher", Value::Text("Home Tools")),
            ("InstallLocation", Value::Text(&p.dir.to_string_lossy())),
            ("UninstallString", Value::Text(&run("uninstall"))),
            ("QuietUninstallString", Value::Text(&run("uninstall --quiet"))),
            ("EstimatedSize", Value::Number((size / 1024) as u32)),
            ("NoModify", Value::Number(1)),
            ("NoRepair", Value::Number(1)),
        ],
    );
    notes.extend(listed.err());
    win::icons_changed();
    Ok(())
}

/// The tool a shortcut opens: shortcuts are named after it.
fn tool_of<'a>(link: &Path, tools: &'a [Tool]) -> Option<&'a Tool> {
    tools.iter().find(|t| link.file_stem().is_some_and(|s| s == t.name.as_str()))
}

fn unpack(pack: &mut Pack, me: &Path, new: &Path, tools: &[Tool], step: &mut impl FnMut(&str)) -> Result<Vec<String>, String> {
    let all = catalog::load();
    let mut out = vec![];
    let put = |rel: &str, bytes: &[u8], out: &mut Vec<String>| {
        let to = new.join(rel);
        mkdir(to.parent().unwrap_or(new))?;
        fs::write(&to, bytes).map_err(|e| at(e, &to))?;
        out.push(rel.to_string());
        Ok::<(), String>(())
    };
    put(APP, &alone(me)?, &mut out)?;
    let order = std::iter::once(None).chain(tools.iter().map(|t| Some(t.folder.as_str())));
    for who in order {
        for (rel, i, size) in pack.files.clone() {
            // The zip has this program too, for use without installing.
            if owner(&rel, &all) != who || rel == APP {
                continue;
            }
            let mut b = Vec::with_capacity(size as usize);
            // The zip's own checksum is compared while it is read.
            let read = pack
                .zip
                .by_index(i)
                .map_err(|e| e.to_string())
                .and_then(|mut f| f.read_to_end(&mut b).map_err(|e| e.to_string()));
            read.map_err(|e| format!("This setup file is damaged ({rel}: {e}). Download it again."))?;
            put(&rel, &b, &mut out)?;
        }
        if let Some(t) = who {
            if let Some(p) = tools
                .iter()
                .find(|x| x.folder == t)
                .and_then(|x| x.programs.iter().find(|p| !out.contains(&exe(p))))
            {
                return Err(format!("This setup file has no {}. Download it again.", exe(p)));
            }
            put(&format!("icons/{t}.ico"), icon(t), &mut out)?;
            step(t);
        }
    }
    Ok(out)
}

fn shortcuts(p: &Places, c: &Choice, tools: &[Tool], had: &[PathBuf], notes: &mut Vec<String>) -> Vec<PathBuf> {
    let mut want = vec![];
    for t in tools {
        let file = format!("{}.lnk", t.name);
        if c.menu {
            want.push((p.menu.join(&file), t));
        }
        let on_desktop = p.desktop.join(&file);
        if c.desktop && (t.folder == LAUNCHER || tools.len() == 1) || t.folder != LAUNCHER && tools.len() > 1 && had.contains(&on_desktop) {
            want.push((on_desktop, t));
        }
    }
    let mut out = vec![];
    for (at, t) in want {
        // Someone else's shortcut with this name stays.
        if at.exists() && !win::shortcut_target(&at).is_some_and(|x| inside(&x, &p.dir)) {
            notes.push(format!("{} was already there and was left as it is.", at.display()));
            continue;
        }
        let (target, args) = match &t.launcher {
            Some(_) => (p.dir.join(APP), format!("open {}", t.folder)),
            None => (p.dir.join(exe(&t.programs[0])), String::new()),
        };
        match win::shortcut(
            &at,
            &target,
            &args,
            &t.about,
            &p.dir.join("icons").join(format!("{}.ico", t.folder)),
        ) {
            Ok(()) => out.push(at),
            Err(e) => notes.push(e),
        }
    }
    out
}

fn drop_shortcut(at: &Path, dir: &Path) {
    if win::shortcut_target(at).is_some_and(|t| inside(&t, dir)) {
        let _ = fs::remove_file(at);
    }
    if let Some(d) = at.parent().filter(|d| d.ends_with("Home Tools") || d.ends_with("Start menu")) {
        let _ = fs::remove_dir(d);
    }
}

/// Writes Launch Deck's settings when there are none, or when they are still as setup left them. True: they are someone's own.
fn deck_settings(p: &Places, rec: &mut Record, notes: &mut Vec<String>) -> bool {
    if !rec.versions.contains_key(LAUNCHER) {
        return false;
    }
    let file = p.deck.join("config.toml");
    let text = catalog::launcher_settings(&catalog::load(), &p.dir, "Home Tools setup");
    match fs::read_to_string(&file) {
        Ok(now) if Some(&now) != rec.deck_settings.as_ref() && now != text => return true,
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            notes.push(at(e, &file));
            return true;
        }
        _ => {}
    }
    match mkdir(&p.deck).and_then(|()| fs::write(&file, &text).map_err(|e| at(e, &file))) {
        Ok(()) => rec.deck_settings = Some(text),
        Err(e) => notes.push(e),
    }
    false
}

/// The program that starts with Windows as Launch Deck, when it is not the one in this folder.
pub fn other_startup(p: &Places) -> Option<PathBuf> {
    program_in(&win::read_text(&p.run, RUN_NAME)?).filter(|x| !inside(x, &p.dir))
}

/// The program in a command line such as `"C:\a b\x.exe" --hidden`.
fn program_in(cmd: &str) -> Option<PathBuf> {
    let c = cmd.trim();
    let end = |s: &str| s.to_lowercase().find(".exe").map(|i| s[..i + 4].to_string());
    c.strip_prefix('"')
        .and_then(|r| r.split_once('"'))
        .map(|(a, _)| a.to_string())
        .or_else(|| end(c))
        .map(PathBuf::from)
}

fn startup(p: &Places, on: bool, notes: &mut Vec<String>) {
    if other_startup(p).is_some() {
        return;
    }
    if on {
        let cmd = format!("\"{}\" --hidden", p.dir.join(exe(LAUNCHER)).display());
        notes.extend(win::write_key(&p.run, &[(RUN_NAME, Value::Text(&cmd))]).err());
    } else {
        win::delete_value(&p.run, RUN_NAME);
    }
}

#[derive(Debug)]
pub struct Removed {
    /// Files in the folder that setup did not write. They stay.
    pub left: usize,
}

/// Deletes the program that uninstalled, once it has ended, and its folder if nothing else is in it.
pub fn clean(dir: &Path, pid: u32) {
    win::wait_for(pid);
    if dir.is_absolute() && record(dir).is_none() {
        let _ = fs::remove_file(dir.join(APP));
        let _ = fs::remove_dir(dir);
    }
}

/// Removes these tools. With the last one, everything setup wrote goes.
pub fn uninstall(p: &Places, which: &[String]) -> Result<Removed, String> {
    let mut rec = record(&p.dir).ok_or_else(|| format!("{} has no list of installed files, so nothing was removed.", p.dir.display()))?;
    let all = rec.choice.tools.iter().all(|t| which.contains(t));
    none_running(&p.dir, which)?;
    let tools = catalog::load();
    let goes = |t: Option<&str>| t.map_or(all, |t| all || which.iter().any(|w| w == t));
    let (drop, stay): (Vec<PathBuf>, Vec<PathBuf>) = rec
        .shortcuts
        .into_iter()
        .partition(|l| goes(tool_of(l, &tools).map(|t| t.folder.as_str())));
    for l in &drop {
        drop_shortcut(l, &p.dir);
    }
    rec.shortcuts = stay;
    // Launch Deck and Medication Reminders can start with Windows; their own switches write these.
    for name in win::value_names(&p.run) {
        let program = win::read_text(&p.run, &name)
            .and_then(|v| program_in(&v))
            .filter(|x| inside(x, &p.dir));
        let file = program.and_then(|x| Some(x.file_name()?.to_string_lossy().to_lowercase()));
        if file.is_some_and(|f| goes(owner(&f, &tools))) {
            win::delete_value(&p.run, &name);
        }
    }
    let settings = p.deck.join("config.toml");
    if goes(Some(LAUNCHER)) && rec.deck_settings.is_some() && fs::read_to_string(&settings).ok() == rec.deck_settings {
        let _ = fs::remove_file(&settings);
        rec.deck_settings = None;
    }
    let me = std::env::current_exe().unwrap_or_default();
    let mut later = false;
    let (files, stay): (Vec<String>, Vec<String>) = rec.files.into_iter().partition(|f| goes(owner(f, &tools)));
    for f in &files {
        // Written by setup, but a changed file could still point elsewhere.
        if !Path::new(f).components().all(|c| matches!(c, Component::Normal(_))) {
            continue;
        }
        let file = p.dir.join(f);
        // A running program cannot be deleted, but it can be moved. A later run clears it from the temporary folder.
        if file == me {
            let to = std::env::temp_dir().join(format!("home-tools-removed-{}.exe", std::process::id()));
            if fs::rename(&me, &to).is_ok() {
                continue;
            }
            // The tools are on another drive than the temporary folder, and a move cannot cross drives. A copy there finishes the job.
            fs::copy(&me, &to).map_err(|e| at(e, &to))?;
            let pid = std::process::id().to_string();
            let started = std::process::Command::new(&to)
                .arg("clean")
                .arg(&p.dir)
                .arg(pid)
                .current_dir(std::env::temp_dir())
                .spawn();
            started.map_err(|e| at(e, &to))?;
            later = true;
            continue;
        }
        match fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound && file != me => return Err(at(e, &file)),
            _ => {}
        }
    }
    prune(&p.dir, &files);
    if !all {
        rec.files = stay;
        rec.choice.tools.retain(|t| !which.contains(t));
        rec.versions.retain(|t, _| !which.contains(t));
        let mut notes = vec![];
        deck_settings(p, &mut rec, &mut notes);
        save(p, &rec, &mut notes)?;
        return Ok(Removed { left: 0 });
    }
    let _ = fs::remove_file(p.dir.join(RECORD));
    let left = fs::read_dir(&p.dir).map_or(0, |d| d.count()).saturating_sub(later as usize);
    let _ = fs::remove_dir(&p.dir);
    win::delete_key(&p.key)?;
    win::icons_changed();
    Ok(Removed { left })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::Write;

    pub struct Fx {
        root: PathBuf,
        pub p: Places,
        me: PathBuf,
    }
    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = win::delete_key(self.p.key.trim_end_matches(r"\Uninstall"));
            let _ = fs::remove_dir_all(&self.root);
        }
    }
    impl Fx {
        pub fn new(name: &str) -> Fx {
            let root = std::env::temp_dir().join(format!("home-tools-setup-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            let me = root.join("setup.exe");
            fs::write(&me, "the setup program").unwrap();
            Fx {
                p: Places::scratch(&root),
                root,
                me,
            }
        }
        pub fn installed(&self) {
            self.install("one", &Choice::all()).unwrap();
        }
        fn install(&self, says: &str, c: &Choice) -> Result<Done, String> {
            install(&mut Pack::read(zip_of(says, None)).unwrap(), &self.me, &self.p, c, |_| {})
        }
        fn text(&self, rel: &str) -> String {
            fs::read_to_string(self.p.dir.join(rel)).unwrap_or_default()
        }
        fn has(&self, rel: &str) -> bool {
            self.p.dir.join(rel).exists()
        }
    }

    /// A release zip whose programs say `says`.
    fn zip_of(says: &str, leave_out: Option<&str>) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
        let mut names = vec!["home-tools.exe".to_string(), "README.md".into(), "LICENSE".into()];
        for t in catalog::folders(&[]) {
            names.extend(t.programs.iter().map(|p| exe(p)));
            names.extend(t.extra.iter().map(|x| format!("{}-{x}/deep/file.txt", t.folder)));
        }
        for n in names.iter().filter(|n| Some(n.as_str()) != leave_out) {
            z.start_file(format!("home-tools-9-windows-x64/{n}"), zip::write::SimpleFileOptions::default())
                .unwrap();
            write!(z, "{says} {n}").unwrap();
        }
        z.finish().unwrap().into_inner()
    }
    fn only(tools: &[&str]) -> Choice {
        Choice {
            tools: tools.iter().map(|t| t.to_string()).collect(),
            ..Choice::all()
        }
    }

    #[test]
    fn a_first_install_puts_everything_in_place_and_uninstall_takes_only_that_away() {
        let f = Fx::new("first");
        let mut heard = vec![];
        let done = install(
            &mut Pack::read(zip_of("one", None)).unwrap(),
            &f.me,
            &f.p,
            &Choice {
                desktop: true,
                ..Choice::all()
            },
            |t| heard.push(t.to_string()),
        )
        .unwrap();
        assert!(done.notes.is_empty() && !done.deck_kept, "{:?}", done.notes);
        assert_eq!(heard, Choice::all().tools, "every tool is heard once, in the order of the list");
        assert_eq!(f.text("peek.exe"), "one peek.exe");
        assert_eq!(f.text(APP), "the setup program");
        assert!(f.has("buy-check-extension/deep/file.txt") && f.has("icons/jbod.ico") && !f.has(".new") && !f.has(".old"));
        let link = f.p.menu.join("Budget.lnk");
        assert_eq!(full(&win::shortcut_target(&link).unwrap()), full(&f.p.dir.join(APP)));
        assert_eq!(
            full(&win::shortcut_target(&f.p.desktop.join("Launch Deck.lnk")).unwrap()),
            full(&f.p.dir.join("launch-deck.exe"))
        );
        assert_eq!(win::read_text(&f.p.key, "DisplayVersion").as_deref(), Some(VERSION));
        assert!(win::read_text(&f.p.run, RUN_NAME).unwrap().ends_with("launch-deck.exe\" --hidden"));
        assert!(
            fs::read_to_string(f.p.deck.join("config.toml"))
                .unwrap()
                .contains("name = \"Budget\"")
        );

        // The person's own files, and a program of theirs that starts with Windows, stay.
        fs::write(f.p.dir.join("notes.txt"), "mine").unwrap();
        fs::write(f.p.dir.join("buy-check-extension/mine.txt"), "mine").unwrap();
        win::write_text(&f.p.run, "Other", r"C:\Other\x.exe -s").unwrap();
        win::write_text(&f.p.run, "Meds", &format!("\"{}\" --hidden", f.p.dir.join("hs-meds.exe").display())).unwrap();
        let r = uninstall(&f.p, &Choice::all().tools).unwrap();
        assert_eq!(r.left, 2);
        assert_eq!(
            win::value_names(&f.p.run),
            ["Other"],
            "only programs in the folder stop starting with Windows"
        );
        assert!(f.has("notes.txt") && f.has("buy-check-extension/mine.txt") && !f.has("peek.exe") && !f.has("icons") && !f.has(RECORD));
        assert!(!link.exists() && !f.p.menu.exists() && !f.p.deck.join("config.toml").exists());
        assert_eq!(win::read_text(&f.p.key, "DisplayName"), None);
        assert!(uninstall(&f.p, &Choice::all().tools).unwrap_err().contains("nothing was removed"));
    }

    #[test]
    fn an_update_replaces_programs_and_drops_tools_that_are_not_wanted_any_more() {
        let f = Fx::new("update");
        f.install("one", &Choice::all()).unwrap();
        fs::write(f.p.dir.join("notes.txt"), "mine").unwrap();
        f.install("two", &only(&["launch-deck", "budget-peek"])).unwrap();
        assert_eq!((f.text("peek.exe"), f.text("notes.txt")), ("two peek.exe".into(), "mine".into()));
        assert!(!f.has("shop.exe") && !f.has("buy-check-extension") && f.has("budget-peek-tools/deep/file.txt"));
        assert!(!f.p.menu.join("Shop Hub.lnk").exists() && f.p.menu.join("Budget.lnk").exists());
        let deck = fs::read_to_string(f.p.deck.join("config.toml")).unwrap();
        assert!(
            deck.contains("Budget") && !deck.contains("Shop Hub"),
            "settings nobody changed follow the tools"
        );
        assert_eq!(record(&f.p.dir).unwrap().choice.tools, ["launch-deck", "budget-peek"]);
    }

    /// A folder as 0.6.2 left it, with tools that are gone from the package since.
    fn with_retired(name: &str) -> Fx {
        let f = Fx::new(name);
        f.install("one", &Choice::all()).unwrap();
        let mut rec = record(&f.p.dir).unwrap();
        for n in [
            "library.exe",
            "library-app.exe",
            "icons/library.ico",
            "broadcast.exe",
            "lw.exe",
            "limit-watchdog-skill/SKILL.md",
        ] {
            let at = f.p.dir.join(n);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            fs::write(at, "old").unwrap();
            rec.files.push(n.into());
        }
        for (name, folder) in [("Library", "library"), ("Broadcast", "broadcast")] {
            let link = f.p.menu.join(format!("{name}.lnk"));
            win::shortcut(&link, &f.p.dir.join(APP), &format!("open {folder}"), "", &f.p.dir.join(APP)).unwrap();
            rec.shortcuts.push(link);
            rec.versions.insert(folder.into(), "0.6.2".into());
            rec.choice.tools.push(folder.into());
        }
        fs::write(f.p.dir.join(RECORD), serde_json::to_vec(&rec).unwrap()).unwrap();
        f
    }

    #[test]
    fn an_update_removes_tools_that_left_the_package_and_says_so() {
        for one in [false, true] {
            let f = with_retired(if one { "retired-one" } else { "retired-all" });
            assert_eq!(retired(&record(&f.p.dir).unwrap()), ["Library", "Broadcast"]);
            fs::write(f.p.dir.join("notes.txt"), "mine").unwrap();
            let done = if one {
                add(&f, "two", "budget-peek", Choice::all())
            } else {
                f.install("two", &Choice::all()).unwrap()
            };
            assert!(done.notes.iter().any(|n| n.contains("Library, Broadcast")), "{:?}", done.notes);
            assert!(!f.has("library.exe") && !f.has("library-app.exe") && !f.has("icons/library.ico"));
            assert!(!f.has("broadcast.exe") && !f.has("lw.exe") && !f.has("limit-watchdog-skill"));
            assert!(!f.p.menu.join("Library.lnk").exists() && !f.p.menu.join("Broadcast.lnk").exists());
            assert!(f.has("notes.txt") && f.has("home-tools.exe") && f.has("shop.exe") && f.p.menu.join("Shop Hub.lnk").exists());
            let rec = record(&f.p.dir).unwrap();
            assert!(retired(&rec).is_empty() && rec.choice.tools == Choice::all().tools);
            let again = f.install("three", &Choice::all()).unwrap();
            assert!(again.notes.is_empty(), "it is said once: {:?}", again.notes);
        }
    }

    #[test]
    fn a_failed_update_leaves_the_old_version_working() {
        let f = Fx::new("failed");
        f.install("one", &Choice::all()).unwrap();
        let mut bad = Pack::read(zip_of("two", Some("shop.exe"))).unwrap();
        assert!(
            install(&mut bad, &f.me, &f.p, &Choice::all(), |_| {})
                .unwrap_err()
                .contains("no shop.exe")
        );
        assert_eq!(f.text("peek.exe"), "one peek.exe");
        // A file another program holds: the swap starts and is taken back.
        use std::os::windows::fs::OpenOptionsExt;
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(f.p.dir.join("jbod.exe"))
            .unwrap();
        assert!(f.install("two", &Choice::all()).unwrap_err().contains("in use"));
        drop(held);
        for x in ["peek.exe", "jbod.exe", "space-hunter.exe", "launch-deck.exe"] {
            assert_eq!(f.text(x), format!("one {x}"));
        }
        assert!(!f.has(".new") && !f.has(".old"));
        f.install("two", &Choice::all()).unwrap();
        assert_eq!(f.text("jbod.exe"), "two jbod.exe");
    }

    #[test]
    fn what_someone_made_themselves_is_left_alone() {
        let f = Fx::new("own");
        fs::create_dir_all(&f.p.deck).unwrap();
        fs::write(f.p.deck.join("config.toml"), "hotkey = \"Ctrl+Space\"").unwrap();
        win::write_key(&f.p.run, &[(RUN_NAME, Value::Text(r#""C:\Mine\launch-deck.exe" --hidden"#))]).unwrap();
        let theirs = f.p.menu.join("Budget.lnk");
        win::shortcut(
            &theirs,
            Path::new(r"C:\Windows\notepad.exe"),
            "",
            "",
            Path::new(r"C:\Windows\notepad.exe"),
        )
        .unwrap();
        assert_eq!(other_startup(&f.p).unwrap(), Path::new(r"C:\Mine\launch-deck.exe"));
        let done = f.install("one", &Choice::all()).unwrap();
        assert!(
            done.deck_kept && done.notes.len() == 1 && done.notes[0].contains("Budget.lnk"),
            "{:?}",
            done.notes
        );
        uninstall(&f.p, &Choice::all().tools).unwrap();
        assert_eq!(fs::read_to_string(f.p.deck.join("config.toml")).unwrap(), "hotkey = \"Ctrl+Space\"");
        assert!(theirs.exists() && win::read_text(&f.p.run, RUN_NAME).unwrap().contains("Mine"));
    }

    #[test]
    fn a_folder_with_other_files_is_refused_and_a_picked_one_gets_its_own_folder() {
        let f = Fx::new("folder");
        fs::create_dir_all(&f.p.dir).unwrap();
        fs::write(f.p.dir.join("photo.jpg"), "x").unwrap();
        assert!(f.install("one", &Choice::all()).unwrap_err().contains("other files"));
        assert_eq!(settle(&f.p.dir), f.p.dir.join("Home Tools"));
        assert_eq!(settle(&f.root.join("new")), f.root.join("new"));
        assert_eq!(settle(Path::new("C:\\")), Path::new("C:\\Home Tools"));
        assert!(f.install("one", &only(&[])).is_err());
    }

    #[test]
    fn the_zip_behind_the_program_is_found_and_taken_off_again() {
        let f = Fx::new("pack");
        let (zip, out) = (f.root.join("a.zip"), f.root.join("out.exe"));
        fs::write(&zip, zip_of("x", None)).unwrap();
        assert!(payload(&f.me).is_none());
        pack(&f.me, &zip, &out, None).unwrap();
        assert_eq!(payload(&out).unwrap(), fs::read(&zip).unwrap());
        assert_eq!(alone(&out).unwrap(), fs::read(&f.me).unwrap());
        let p = Pack::read(payload(&out).unwrap()).unwrap();
        let s = p.sizes();
        assert_eq!(s.len(), catalog::load().len() + 1, "every tool has files of its own: {s:?}");
    }

    /// Installs from the small setup file of one tool.
    fn add(f: &Fx, says: &str, tool: &str, c: Choice) -> Done {
        let mut one = Pack::read(one_tool(zip_of(says, None), tool).unwrap()).unwrap();
        assert_eq!(one.offers(), [tool]);
        install(
            &mut one,
            &f.me,
            &f.p,
            &Choice {
                tools: vec![tool.into()],
                ..c
            },
            |_| {},
        )
        .unwrap()
    }

    #[test]
    fn one_tool_installs_alone_and_the_next_one_joins_it() {
        let f = Fx::new("one");
        add(
            &f,
            "one",
            "budget-peek",
            Choice {
                desktop: true,
                ..Choice::all()
            },
        );
        assert!(f.has("peek.exe") && f.has("budget-peek-tools/deep/file.txt") && f.has(APP) && f.has("LICENSE"));
        assert!(!f.has("home-tools.exe") && !f.has("shop.exe") && f.p.desktop.join("Budget.lnk").exists());
        assert!(
            !f.p.deck.exists() && win::value_names(&f.p.run).is_empty(),
            "Launch Deck is not there, so nothing is set for it"
        );

        add(&f, "two", "shop-hub", Choice::all());
        assert_eq!(
            (f.text("peek.exe"), f.text("shop.exe")),
            ("one peek.exe".into(), "two shop.exe".into())
        );
        assert!(
            f.has("buy-check-bg.exe") && f.has("buy-check-extension/deep/file.txt"),
            "a tool brings its parts"
        );
        assert!(f.p.menu.join("Budget.lnk").exists() && f.p.desktop.join("Budget.lnk").exists() && f.p.menu.join("Shop Hub.lnk").exists());

        add(&f, "two", "launch-deck", Choice::all());
        let deck = || fs::read_to_string(f.p.deck.join("config.toml")).unwrap();
        assert!(deck().contains("Budget") && deck().contains("Shop Hub") && !deck().contains("Card Ledger"));
        add(
            &f,
            "two",
            "card-ledger",
            Choice {
                startup: false,
                ..Choice::all()
            },
        );
        assert!(deck().contains("Card Ledger"), "Launch Deck lists a tool added later");
        assert_eq!(
            win::value_names(&f.p.run),
            [RUN_NAME],
            "another tool does not change how Launch Deck starts"
        );
        assert_eq!(
            record(&f.p.dir).unwrap().choice.tools,
            ["launch-deck", "budget-peek", "shop-hub", "card-ledger"]
        );

        // The big one takes over: what it is not asked for goes, and Budget keeps its place on the desktop.
        f.install("three", &only(&["budget-peek", "jbod"])).unwrap();
        assert!(f.text("peek.exe").starts_with("three") && !f.has("shop.exe") && !f.has("launch-deck.exe") && f.has("home-tools.exe"));
        assert!(f.p.desktop.join("Budget.lnk").exists() && !f.p.menu.join("Shop Hub.lnk").exists());
        assert_eq!(uninstall(&f.p, &Choice::all().tools).unwrap().left, 0);
        assert!(!f.p.dir.exists() && !f.p.menu.exists() && !f.p.desktop.join("Budget.lnk").exists());
    }

    #[test]
    fn one_tool_can_be_removed_and_the_rest_stay() {
        let f = Fx::new("remove-one");
        f.install("one", &Choice::all()).unwrap();
        uninstall(&f.p, &["shop-hub".to_string()]).unwrap();
        assert!(!f.has("shop.exe") && !f.has("buy-check-bg.exe") && !f.has("buy-check-extension") && !f.has("icons/shop-hub.ico"));
        assert!(
            f.has("peek.exe")
                && f.has(APP)
                && f.has("LICENSE")
                && f.p.menu.join("Budget.lnk").exists()
                && !f.p.menu.join("Shop Hub.lnk").exists()
        );
        assert!(!fs::read_to_string(f.p.deck.join("config.toml")).unwrap().contains("Shop Hub"));
        assert_eq!(win::value_names(&f.p.run), [RUN_NAME]);
        uninstall(&f.p, &["launch-deck".to_string()]).unwrap();
        assert!(win::value_names(&f.p.run).is_empty() && !f.p.deck.join("config.toml").exists() && f.has("peek.exe"));
        let rest = record(&f.p.dir).unwrap().choice.tools;
        assert_eq!(rest.len(), 8);
        uninstall(&f.p, &rest).unwrap();
        assert!(!f.p.dir.exists() && win::read_text(&f.p.key, "DisplayName").is_none());
    }

    #[test]
    fn a_profile_is_launch_deck_and_one_group() {
        assert_eq!(
            profile("games").unwrap(),
            ["launch-deck", "game-night", "lane-check", "card-ledger"]
        );
        assert_eq!(profile("everything").unwrap(), Choice::all().tools);
        assert!(profile("x").unwrap_err().contains("everyday"));
    }

    #[test]
    fn the_last_program_goes_only_when_nothing_is_installed() {
        let f = Fx::new("clean");
        f.install("one", &Choice::all()).unwrap();
        clean(&f.p.dir, 0);
        assert!(f.has(APP), "tools are installed, so it stays");
        let other = f.root.join("left");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join(APP), "x").unwrap();
        clean(&other, 0);
        assert!(!other.exists());
    }

    #[test]
    fn the_oldest_version_among_some_tools() {
        let versions = [("budget-peek", "0.10.0"), ("shop-hub", "0.9.2")]
            .map(|(t, v)| (t.to_string(), v.to_string()))
            .into();
        let r = Record {
            versions,
            choice: Choice::all(),
            files: vec![],
            shortcuts: vec![],
            deck_settings: None,
        };
        assert_eq!(r.oldest(&Choice::all().tools), Some("0.9.2"));
        assert_eq!(r.oldest(&["budget-peek".into()]), Some("0.10.0"));
        assert_eq!(r.oldest(&["jbod".into()]), None);
    }

    #[test]
    fn the_program_in_a_command_line() {
        assert_eq!(program_in(r#""C:\a b\x.exe" --hidden"#).unwrap(), Path::new(r"C:\a b\x.exe"));
        assert_eq!(program_in(r"C:\a b\x.EXE -s").unwrap(), Path::new(r"C:\a b\x.EXE"));
        assert_eq!(program_in("rundll"), None);
        assert!(inside(Path::new(r"C:\Home Tools\x.exe"), Path::new("c:/home tools/")));
        assert!(!inside(Path::new(r"C:\Home Tools 2\x.exe"), Path::new(r"C:\Home Tools")));
        // Two names of one folder: here a link, on some PCs a short name.
        let root = std::env::temp_dir().join(format!("home-tools-setup-{}-names", std::process::id()));
        fs::create_dir_all(root.join("real")).unwrap();
        let link = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(root.join("other"))
            .arg(root.join("real"))
            .output()
            .unwrap();
        assert!(link.status.success());
        assert!(
            inside(&root.join("other").join("gone.exe"), &root.join("real")) && inside(&root.join("real").join("x"), &root.join("other"))
        );
        fs::remove_dir(root.join("other")).unwrap();
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn setup_and_package_have_one_version_and_every_tool_an_icon() {
        let root: toml::Value = toml::from_str(include_str!("../../Cargo.toml")).unwrap();
        assert_eq!(root["package"]["version"].as_str(), Some(VERSION));
        for t in catalog::load() {
            assert_ne!(icon(&t.folder), icon("house"), "{}", t.folder);
        }
    }
}
