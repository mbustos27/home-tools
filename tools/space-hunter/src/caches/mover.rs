//! Planning, doing and undoing a move. A plan only reads; `run` and `undo` change things and are
//! called only after the person confirmed with --yes. Nothing here deletes a file: each leftover
//! gets a PowerShell command the person runs.

use crate::caches::config::{Config, LimitFrom};
use crate::caches::copy::{self, Listing};
use crate::caches::find::{self, How, Places};
use crate::caches::ledger::{self, Method, Move, State};
use crate::caches::{tempvars, win};
use crate::fmt::{count, gb2, ps_quote};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// The folder made on the destination drive when --to names only a drive.
pub const FOLDER: &str = "cache-mover";
/// Added to the original folder's name while it waits to be deleted.
pub const OLD_SUFFIX: &str = ".cache-mover-old";
const BACK_SUFFIX: &str = ".cache-mover-back";

/// Where moves go: a drive letter means <drive>:\cache-mover; a folder is used as given.
pub fn dest_root(to: &str) -> Result<PathBuf, String> {
    let t = to.trim().trim_matches('"');
    let chars: Vec<char> = t.trim_end_matches(['\\', '/']).chars().collect();
    match chars.as_slice() {
        [c] | [c, ':'] if c.is_ascii_alphabetic() => return Ok(PathBuf::from(format!("{}:\\{FOLDER}", c.to_ascii_uppercase()))),
        _ => {}
    }
    let p = crate::caches::plain(Path::new(t));
    if crate::caches::letter(&p).is_none() || !p.is_absolute() {
        return Err(format!(
            "--to needs a drive letter or a full folder path on a local drive, not {t}."
        ));
    }
    Ok(p)
}

/// The place a folder goes: <root>\<its drive letter>\<the rest of its path>.
pub fn dest_for(root: &Path, source: &Path) -> PathBuf {
    let s = crate::caches::plain(source).to_string_lossy().into_owned();
    let (drive, rest) = match crate::caches::letter(source) {
        Some(l) => (l.to_string(), s.get(2..).unwrap_or("").trim_start_matches('\\').to_string()),
        None => ("other".to_string(), s.trim_start_matches('\\').to_string()),
    };
    root.join(drive).join(rest)
}

pub fn old_path(source: &Path) -> PathBuf {
    with_suffix(source, OLD_SUFFIX)
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = crate::caches::plain(p).into_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

pub fn delete_command(p: &Path) -> String {
    format!("Remove-Item -LiteralPath {} -Recurse -Force", ps_quote(&p.display().to_string()))
}

fn empty_command(p: &Path) -> String {
    format!(
        "Get-ChildItem -LiteralPath {} -Force | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue",
        ps_quote(&p.display().to_string())
    )
}

fn size(bytes: u64) -> String {
    format!("{} GB ({} bytes)", gb2(bytes), count(bytes))
}

/// Facts about the destination drive.
#[derive(Debug, Clone, PartialEq)]
pub struct Room {
    pub letter: char,
    pub total: u64,
    pub free: u64,
    pub limit: u8,
    pub limit_from: LimitFrom,
    pub usb: Option<bool>,
}

impl Room {
    pub fn read(letter: char, cfg: &Config) -> Option<Room> {
        let (total, free) = crate::drives::space(Path::new(&format!("{letter}:\\")))?;
        let (limit, limit_from) = cfg.limit(letter);
        Some(Room {
            letter,
            total,
            free,
            limit,
            limit_from,
            usb: win::is_usb(letter),
        })
    }

    fn pct(&self, used: u64) -> f64 {
        if self.total == 0 {
            return 100.0;
        }
        used as f64 * 100.0 / self.total as f64
    }

    /// Used percent after adding `bytes`.
    pub fn pct_after(&self, bytes: u64) -> f64 {
        self.pct(self.total.saturating_sub(self.free) + bytes)
    }

    pub fn line(&self, bytes: u64) -> String {
        format!(
            "{}:  {:.1}% used now, {:.1}% after; limit {}%{}. Free: {} GB now, {} GB after.",
            self.letter,
            self.pct(self.total.saturating_sub(self.free)),
            self.pct_after(bytes),
            self.limit,
            match self.limit_from {
                LimitFrom::Own => "",
                LimitFrom::SpaceHunter => "",
                LimitFrom::Default => " (default; set limit.X in config.toml)",
            },
            gb2(self.free),
            gb2(self.free.saturating_sub(bytes))
        )
    }
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub source: PathBuf,
    pub kind: String,
    pub how: How,
    pub dest: PathBuf,
    pub old: PathBuf,
    pub listing: Listing,
    pub bytes: u64,
    pub files: u64,
    pub room: Option<Room>,
    /// Reasons the move cannot go ahead. Empty means it can.
    pub problems: Vec<String>,
}

/// Folders no move may touch, whatever they hold.
fn protected(p: &Path, places: &Places) -> bool {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let mut list: Vec<PathBuf> = vec![
        places.ctx.home.clone(),
        places.ctx.home.join("AppData"),
        places.ctx.home.join(r"AppData\Roaming"),
        places.ctx.home.join(r"AppData\LocalLow"),
        places.ctx.local.clone(),
        places.program_data.clone(),
    ];
    list.extend(
        ["WINDIR", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
            .iter()
            .filter_map(|k| var(k)),
    );
    if let Some(users) = places.ctx.home.parent() {
        list.push(users.to_path_buf());
    }
    let s = crate::caches::plain(p).to_string_lossy().into_owned();
    let is_root = s.len() <= 3 && s.ends_with(":\\") || s.len() == 2 && s.ends_with(':');
    is_root || list.iter().any(|l| crate::caches::same(p, l)) || var("WINDIR").is_some_and(|w| crate::caches::inside(p, &w))
}

/// Reads everything a move needs to know and lists every reason it cannot go ahead. Changes nothing.
pub fn plan(source: &Path, to: Option<&str>, any: bool, cfg: &Config, places: &Places, moves: &[Move]) -> Plan {
    let source = crate::caches::plain(source);
    let mut p = Plan {
        source: source.clone(),
        kind: String::new(),
        how: How::Junction,
        dest: PathBuf::new(),
        old: old_path(&source),
        listing: Listing::default(),
        bytes: 0,
        files: 0,
        room: None,
        problems: Vec::new(),
    };
    if let Some(t) = win::link_target(&source) {
        let by = moves
            .iter()
            .find(|m| m.state == State::Moved && crate::caches::same(&m.source, &source))
            .map(|m| format!(" (move {})", m.id))
            .unwrap_or_default();
        p.problems
            .push(format!("{} is already a junction to {}{by}.", source.display(), t.display()));
        return p;
    }
    if !source.is_dir() {
        p.problems.push(format!("{} does not exist or is not a folder.", source.display()));
        return p;
    }
    if protected(&source, places) {
        p.problems.push(format!(
            "{} is a drive or Windows folder; space-hunter does not move it.",
            source.display()
        ));
        return p;
    }
    if let Some(m) = moves
        .iter()
        .find(|m| m.state == State::Moved && crate::caches::inside(&source, &m.dest))
    {
        p.problems
            .push(format!("{} is inside the copy made by move {}.", source.display(), m.id));
        return p;
    }

    if let Some(k) = cfg.skip.iter().find(|k| crate::caches::inside(&source, k)) {
        p.problems.push(format!(
            "{} is under `skip = {}` in the settings; space-hunter leaves it alone.",
            source.display(),
            k.display()
        ));
        return p;
    }
    if let Some(k) = cfg.skip.iter().find(|k| crate::caches::inside(k, &source)) {
        p.problems.push(format!(
            "{} holds {}, which `skip` in the settings keeps out; space-hunter leaves it alone.",
            source.display(),
            k.display()
        ));
        return p;
    }
    // The whole folder is sized: a move copies everything in it.
    let scan = crate::scan::scan(&source, &[]);
    match find::movable(&scan.root, places) {
        Some((kind, how)) => {
            p.kind = kind.to_string();
            p.how = how;
        }
        None if any => p.kind = "folder (not a known cache)".into(),
        None => {
            p.problems.push(format!(
                "{} is not a cache space-hunter recognizes. Add --any to move it anyway.",
                source.display()
            ));
            return p;
        }
    }

    let Some(to) = to else {
        p.problems.push(format!(
            "Name where it goes with --to <drive>, or set `to = <drive>` in {}.",
            crate::config::path().display()
        ));
        return p;
    };
    let root = match dest_root(to) {
        Ok(r) => r,
        Err(e) => {
            p.problems.push(e);
            return p;
        }
    };
    p.dest = dest_for(&root, &source);
    let dl = crate::caches::letter(&root).unwrap_or('?');
    if crate::caches::letter(&source) == Some(dl) {
        p.problems.push(format!(
            "{} is on {dl}: already; a move to the same drive frees nothing.",
            source.display()
        ));
    }
    if !Path::new(&format!("{dl}:\\")).exists() {
        p.problems.push(format!("{dl}: is not connected."));
        return p;
    }
    if !win::is_fixed(dl) {
        p.problems.push(format!("{dl}: is not a local fixed drive; junctions need one."));
    }
    if p.dest.exists() && !p.dest.is_dir() {
        p.problems.push(format!("{} exists and is a file.", p.dest.display()));
    }
    p.room = Room::read(dl, cfg);

    if how_is_temp(&p) {
        p.bytes = scan.root.total_bytes;
        p.files = scan.root.total_files;
        if p.dest.is_dir() && std::fs::read_dir(&p.dest).is_ok_and(|mut d| d.next().is_some()) {
            p.problems.push(format!("{} exists and is not empty.", p.dest.display()));
        }
        return p;
    }

    p.listing = copy::list(&source);
    p.bytes = p.listing.bytes();
    p.files = p.listing.files.len() as u64;
    if let Some(l) = p.listing.links.first() {
        p.problems.push(format!(
            "{} holds {} junction(s) or link(s), first {}; space-hunter moves only folders without them.",
            source.display(),
            p.listing.links.len(),
            l.display()
        ));
    }
    if let Some(u) = p.listing.unreadable.first() {
        p.problems.push(format!(
            "{} place(s) inside could not be read, first {}.",
            p.listing.unreadable.len(),
            u.display()
        ));
    }
    if p.old.exists() {
        p.problems.push(format!(
            "{} exists from an earlier move. Delete or rename it first.",
            p.old.display()
        ));
    }
    if let Some(r) = &p.room {
        // A copy left by an earlier stopped run already takes some of the room.
        let have: u64 = if p.dest.is_dir() { copy::list(&p.dest).bytes() } else { 0 };
        let need = p.bytes.saturating_sub(have);
        if need > r.free {
            p.problems.push(format!(
                "{}: has {} GB free; the move needs {} GB.",
                r.letter,
                gb2(r.free),
                gb2(need)
            ));
        } else if r.pct_after(need) > f64::from(r.limit) {
            p.problems.push(format!(
                "{}: would be {:.1}% used, over its {}% limit.",
                r.letter,
                r.pct_after(need),
                r.limit
            ));
        }
    }
    p
}

fn how_is_temp(p: &Plan) -> bool {
    p.how == How::TempVars
}

/// The dry-run text: what would happen, with exact sizes.
pub fn plan_text(p: &Plan, yes_hint: bool) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "Move plan for {}", p.source.display());
    if !p.kind.is_empty() {
        let _ = writeln!(s, "  What    {}, {} in {} files", p.kind, size(p.bytes), count(p.files));
    }
    if !p.dest.as_os_str().is_empty() {
        let _ = writeln!(s, "  To      {}", p.dest.display());
        match p.how {
            How::Junction => {
                let _ = writeln!(
                    s,
                    "  Then    {} becomes a junction to the new place; programs keep using the same path.",
                    p.source.display()
                );
                let _ = writeln!(
                    s,
                    "  Old     The original is renamed to {} and kept until you delete it; that frees {} GB on {}.",
                    p.old.display(),
                    gb2(p.bytes),
                    crate::caches::letter(&p.source).map(|l| format!("{l}:")).unwrap_or_default()
                );
            }
            How::TempVars => {
                let _ = writeln!(
                    s,
                    "  Then    TEMP and TMP name the new folder. Programs started after the move use it; running ones keep the old folder until they restart."
                );
                let _ = writeln!(
                    s,
                    "  Old     {} stays; after a restart its leftovers can be deleted, up to {} GB.",
                    p.source.display(),
                    gb2(p.bytes)
                );
            }
        }
    }
    if let Some(r) = &p.room {
        let adds = if p.how == How::TempVars { 0 } else { p.bytes };
        let _ = writeln!(s, "  {}", r.line(adds));
        if r.usb == Some(true) {
            let _ = writeln!(
                s,
                "  {}:  connected over USB. While it is disconnected, programs that use this folder find it missing.",
                r.letter
            );
        }
    }
    if p.problems.is_empty() {
        if yes_hint {
            s.push_str("Dry run: nothing was changed. Add --yes to move.\n");
        }
    } else {
        s.push_str("Cannot move:\n");
        for e in &p.problems {
            let _ = writeln!(s, "  - {e}");
        }
    }
    s
}

/// Checks folders moved in one command against each other: none may sit inside another, and
/// together they must fit each destination drive's room and limit. Adds the problems to the plans.
pub fn check_together(plans: &mut [Plan]) {
    if plans.len() < 2 {
        return;
    }
    let paths: Vec<PathBuf> = plans.iter().map(|p| p.source.clone()).collect();
    for p in plans.iter_mut() {
        if let Some(outer) = paths
            .iter()
            .find(|o| !crate::caches::same(o, &p.source) && crate::caches::inside(&p.source, o))
        {
            p.problems.push(format!(
                "{} is inside {}, which is also named.",
                p.source.display(),
                outer.display()
            ));
        }
    }
    for (letter, total, room) in together(plans) {
        let Some(r) = room else { continue };
        let why = if total > r.free {
            Some(format!(
                "Together they need {} GB on {letter}:, which has {} GB free.",
                gb2(total),
                gb2(r.free)
            ))
        } else if r.pct_after(total) > f64::from(r.limit) {
            Some(format!(
                "Together they would put {letter}: at {:.1}% used, over its {}% limit.",
                r.pct_after(total),
                r.limit
            ))
        } else {
            None
        };
        if let Some(why) = why {
            for p in plans.iter_mut().filter(|p| p.room.as_ref().is_some_and(|q| q.letter == letter)) {
                if !p.problems.contains(&why) {
                    p.problems.push(why.clone());
                }
            }
        }
    }
}

/// Per destination drive: the bytes the junction moves add, and the drive's facts.
fn together(plans: &[Plan]) -> Vec<(char, u64, Option<Room>)> {
    let mut out: Vec<(char, u64, Option<Room>)> = Vec::new();
    for p in plans {
        let Some(r) = &p.room else { continue };
        let add = if p.how == How::Junction { p.bytes } else { 0 };
        match out.iter_mut().find(|(l, _, _)| *l == r.letter) {
            Some(e) => e.1 += add,
            None => out.push((r.letter, add, Some(r.clone()))),
        }
    }
    out
}

/// The summary under several plans: the folders' total and each destination drive after all of them.
pub fn together_text(plans: &[Plan]) -> String {
    let mut s = String::new();
    let bytes: u64 = plans.iter().map(|p| p.bytes).sum();
    let files: u64 = plans.iter().map(|p| p.files).sum();
    let _ = writeln!(s, "\nTogether: {} folders, {} in {} files", plans.len(), size(bytes), count(files));
    for (_, total, room) in together(plans) {
        if let Some(r) = room {
            let _ = writeln!(s, "  {}", r.line(total));
        }
    }
    s
}

/// Does a junction move. On any failure the original folder is back under its own name.
pub fn run_junction(p: &Plan, moves: &mut Vec<Move>) -> Result<String, String> {
    let (src, dst, old) = (&p.source, &p.dest, &p.old);
    let partial = |why: String| {
        format!(
            "{why}\nNothing at {} was changed. The partial copy at {} is reused by the next run, or delete it:\n  {}",
            src.display(),
            dst.display(),
            delete_command(dst)
        )
    };
    eprintln!("Copying {} to {} ...", size(p.bytes), dst.display());
    copy::sync(src, dst, &p.listing).map_err(|e| partial(format!("Copying stopped:\n  {}", e.join("\n  "))))?;
    // The rename fails while a program has a file inside open, which is how "in use" is detected.
    std::fs::rename(src, old).map_err(|e| {
        partial(format!(
            "{} is in use ({e}). Close the programs using it and run the move again.",
            src.display()
        ))
    })?;
    let restore = |why: String| -> String {
        match std::fs::rename(old, src) {
            Ok(()) => partial(why),
            Err(e) => format!(
                "{why}\nThe original is at {} and could not be renamed back ({e}). To put it back:\n  Rename-Item -LiteralPath {} -NewName {}",
                old.display(),
                ps_quote(&old.display().to_string()),
                ps_quote(&src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
            ),
        }
    };
    // Files changed between the first copy and the rename are copied now; then every file is checked.
    let listing = copy::list(old);
    if let Err(e) = copy::sync(old, dst, &listing) {
        return Err(restore(format!("Copying stopped:\n  {}", e.join("\n  "))));
    }
    let bad = copy::differences(dst, &listing);
    if let Some(first) = bad.first() {
        return Err(restore(format!(
            "The copy does not match: {} file(s) differ, first {}.",
            bad.len(),
            first.display()
        )));
    }
    if let Err(e) = win::make_junction(src, dst) {
        return Err(restore(format!("Could not make the junction at {}: {e}.", src.display())));
    }
    let m = Move {
        id: ledger::next_id(moves),
        when: crate::fmt::local_stamp(),
        method: Method::Junction,
        source: src.clone(),
        dest: dst.clone(),
        old: Some(old.clone()),
        bytes: listing.bytes(),
        files: listing.files.len() as u64,
        state: State::Moved,
        prev: String::new(),
    };
    moves.push(m.clone());
    let mut s = String::new();
    let _ = writeln!(s, "Moved {} files, {}; every file checked.", count(m.files), size(m.bytes));
    let _ = writeln!(s, "{} is now a junction to {}.", src.display(), dst.display());
    let _ = writeln!(s, "Old copy: {}. To free {} GB, run:", old.display(), gb2(m.bytes));
    let _ = writeln!(s, "  {}", delete_command(old));
    let _ = writeln!(s, "Undo: space-hunter back {}", m.id);
    if let Err(e) = ledger::save(moves) {
        let _ = writeln!(
            s,
            "The move is done but was not recorded ({e}). To undo it by hand: Remove-Item -LiteralPath {} (removes the junction only), then rename the old copy back.",
            ps_quote(&src.display().to_string())
        );
    }
    Ok(s)
}

/// Points TEMP and TMP at the new folder.
pub fn run_temp(p: &Plan, moves: &mut Vec<Move>) -> Result<String, String> {
    std::fs::create_dir_all(&p.dest).map_err(|e| format!("Could not make {}: {e}", p.dest.display()))?;
    let prev: Vec<(String, String)> = tempvars::NAMES
        .iter()
        .map(|n| (n.to_string(), tempvars::get(n).unwrap_or_default()))
        .collect();
    let value = p.dest.display().to_string();
    for n in tempvars::NAMES {
        if let Err(e) = tempvars::set(n, &value) {
            // Put back whatever was already changed.
            for (k, v) in &prev {
                if !v.is_empty() {
                    let _ = tempvars::set(k, v);
                }
            }
            return Err(format!("Could not set {n}: {e}. TEMP and TMP are as they were."));
        }
    }
    tempvars::announce();
    let m = Move {
        id: ledger::next_id(moves),
        when: crate::fmt::local_stamp(),
        method: Method::TempVars,
        source: p.source.clone(),
        dest: p.dest.clone(),
        old: None,
        bytes: p.bytes,
        files: p.files,
        state: State::Moved,
        prev: tempvars::pack(&prev),
    };
    moves.push(m.clone());
    ledger::save(moves).map_err(|e| {
        format!(
            "TEMP and TMP now name {} but the move was not recorded ({e}). Earlier values: {}",
            p.dest.display(),
            m.prev
        )
    })?;
    let mut s = String::new();
    let _ = writeln!(s, "TEMP and TMP now name {}.", p.dest.display());
    let _ = writeln!(
        s,
        "Programs started from now on use it; running ones keep {} until they restart.",
        p.source.display()
    );
    let _ = writeln!(
        s,
        "After a restart, the old folder's leftovers can be deleted (files in use are skipped):"
    );
    let _ = writeln!(s, "  {}", empty_command(&p.source));
    let _ = writeln!(s, "Undo: space-hunter back {}", m.id);
    Ok(s)
}

/// What undoing a move would do, and why it cannot, if it cannot.
pub struct Undo {
    pub text: String,
    pub ok: bool,
}

pub fn undo_plan(m: &Move, cfg: &Config) -> Undo {
    let mut s = String::new();
    let mut problems: Vec<String> = Vec::new();
    let _ = writeln!(s, "Undo move {}: {} (moved {})", m.id, m.source.display(), m.when);
    if m.state == State::Undone {
        return Undo {
            text: format!("Move {} was already undone.\n", m.id),
            ok: false,
        };
    }
    match m.method {
        Method::TempVars => {
            let _ = writeln!(s, "  TEMP and TMP go back to: {}", m.prev.replace('|', ", "));
            let _ = writeln!(
                s,
                "  {} stays; once nothing uses it, delete it with the command printed after the undo.",
                m.dest.display()
            );
        }
        Method::Junction => {
            match win::link_target(&m.source) {
                Some(t) if crate::caches::same(&t, &m.dest) => {}
                Some(t) => problems.push(format!(
                    "{} is a junction to {}, not to {}.",
                    m.source.display(),
                    t.display(),
                    m.dest.display()
                )),
                None if m.source.exists() => problems.push(format!(
                    "{} is no longer a junction (a program or a clean-up replaced it). The copy at {} is not in use: {}",
                    m.source.display(),
                    m.dest.display(),
                    delete_command(&m.dest)
                )),
                None => problems.push(format!("{} is missing.", m.source.display())),
            }
            let old_there = m.old.as_ref().is_some_and(|o| o.is_dir());
            if old_there {
                let old = m.old.as_ref().map(|o| o.display().to_string()).unwrap_or_default();
                let _ = writeln!(s, "  The junction is removed (the link only) and {old} is renamed back.");
                let _ = writeln!(
                    s,
                    "  {} keeps its files, including any written since the move; delete it with the command printed after the undo.",
                    m.dest.display()
                );
            } else if !m.dest.is_dir() {
                problems.push(format!(
                    "The old copy was deleted and {} cannot be reached; there is nothing to copy back.",
                    m.dest.display()
                ));
            } else {
                let back = copy::list(&m.dest);
                let _ = writeln!(
                    s,
                    "  The old copy was deleted, so {} in {} files is copied back from {}, checked, and then the junction is replaced.",
                    size(back.bytes()),
                    count(back.files.len() as u64),
                    m.dest.display()
                );
                if let Some(l) = crate::caches::letter(&m.source) {
                    if let Some(r) = Room::read(l, cfg) {
                        let _ = writeln!(s, "  {}", r.line(back.bytes()));
                        if back.bytes() > r.free {
                            problems.push(format!(
                                "{l}: has {} GB free; copying back needs {} GB.",
                                gb2(r.free),
                                gb2(back.bytes())
                            ));
                        }
                    }
                }
            }
        }
    }
    let ok = problems.is_empty();
    if ok {
        s.push_str("Dry run: nothing was changed. Add --yes to undo.\n");
    } else {
        s.push_str("Cannot undo:\n");
        for e in &problems {
            let _ = writeln!(s, "  - {e}");
        }
    }
    Undo { text: s, ok }
}

/// Undoes move `id`. Call only after `undo_plan` said ok and the person confirmed.
pub fn undo(id: u32, moves: &mut [Move]) -> Result<String, String> {
    let Some(i) = moves.iter().position(|m| m.id == id) else {
        return Err(format!("No move {id}. `space-hunter moves` lists them."));
    };
    let m = moves[i].clone();
    let mut s = String::new();
    match m.method {
        Method::TempVars => {
            for (k, v) in tempvars::unpack(&m.prev) {
                let v = if v.is_empty() {
                    r"%USERPROFILE%\AppData\Local\Temp".to_string()
                } else {
                    v
                };
                tempvars::set(&k, &v).map_err(|e| format!("Could not set {k} back: {e}"))?;
            }
            tempvars::announce();
            let _ = writeln!(s, "TEMP and TMP are back to {}.", m.prev.replace('|', ", "));
            let _ = writeln!(
                s,
                "Programs started from now on use the old folder. After a restart, {} can be deleted:",
                m.dest.display()
            );
            let _ = writeln!(s, "  {}", delete_command(&m.dest));
        }
        Method::Junction => {
            let old = m.old.clone().filter(|o| o.is_dir());
            match old {
                Some(old) => {
                    win::remove_junction(&m.source).map_err(|e| format!("Could not remove the junction at {}: {e}", m.source.display()))?;
                    if let Err(e) = std::fs::rename(&old, &m.source) {
                        // Put the junction back so programs still find their files.
                        let again = win::make_junction(&m.source, &m.dest);
                        return Err(format!(
                            "Could not rename {} back ({e}). {}",
                            old.display(),
                            if again.is_ok() {
                                "The junction is back in place; nothing changed."
                            } else {
                                "The junction could not be remade either; run the undo again."
                            }
                        ));
                    }
                    let _ = writeln!(s, "{} is a folder on its own drive again.", m.source.display());
                }
                None => {
                    let back = with_suffix(&m.source, BACK_SUFFIX);
                    let listing = copy::list(&m.dest);
                    eprintln!("Copying {} back to {} ...", size(listing.bytes()), back.display());
                    copy::sync(&m.dest, &back, &listing).map_err(|e| {
                        format!(
                            "Copying back stopped:\n  {}\nThe junction is untouched. The partial copy {} can be deleted:\n  {}",
                            e.join("\n  "),
                            back.display(),
                            delete_command(&back)
                        )
                    })?;
                    let bad = copy::differences(&back, &listing);
                    if !bad.is_empty() {
                        return Err(format!(
                            "The copy back does not match ({} files differ). The junction is untouched.\n  {}",
                            bad.len(),
                            delete_command(&back)
                        ));
                    }
                    win::remove_junction(&m.source).map_err(|e| format!("Could not remove the junction at {}: {e}", m.source.display()))?;
                    std::fs::rename(&back, &m.source).map_err(|e| {
                        let _ = win::make_junction(&m.source, &m.dest);
                        format!(
                            "Could not rename {} into place ({e}). The junction is back in place.",
                            back.display()
                        )
                    })?;
                    let _ = writeln!(
                        s,
                        "{} is a folder on its own drive again ({} copied back).",
                        m.source.display(),
                        size(listing.bytes())
                    );
                }
            }
            let _ = writeln!(s, "The copy at {} is no longer used. To delete it, run:", m.dest.display());
            let _ = writeln!(s, "  {}", delete_command(&m.dest));
        }
    }
    moves[i].state = State::Undone;
    if let Err(e) = ledger::save(moves) {
        let _ = writeln!(s, "The undo is done but was not recorded ({e}).");
    }
    Ok(s)
}

/// One move as the person reads it in `status`: what it is now, and any leftover to delete.
/// What `status` shows for one move: its lines, and whether something is wrong with it (a leftover
/// waiting to be deleted is not wrong).
pub struct Status {
    pub lines: Vec<String>,
    pub attention: bool,
}

/// The --to that would put a folder back at `m.dest`: the drive letter for the default
/// `<drive>:\cache-mover` root, otherwise the root folder.
fn to_arg(m: &Move) -> Option<String> {
    let rel = dest_for(Path::new(""), &m.source).to_string_lossy().into_owned();
    let dest = crate::caches::plain(&m.dest).to_string_lossy().into_owned();
    let cut = dest.len().checked_sub(rel.len())?;
    if !dest.is_char_boundary(cut) || !dest[cut..].eq_ignore_ascii_case(&rel) {
        return None;
    }
    let root = dest[..cut].trim_end_matches('\\');
    let l = crate::caches::letter(Path::new(root))?;
    Some(if root.eq_ignore_ascii_case(&format!("{l}:\\{FOLDER}")) {
        format!("{l}:")
    } else {
        ps_quote(root)
    })
}

/// Why `dest` cannot be reached: its drive is gone, or the folder is.
fn unreachable(dest: &Path) -> String {
    match crate::caches::letter(dest) {
        Some(l) if !Path::new(&format!("{l}:\\")).exists() => {
            format!("{l}: is not connected. Programs that open this folder fail until it is.")
        }
        Some(l) => format!("{l}: is connected, but the copy is not there."),
        None => "the copy is not there.".into(),
    }
}

pub fn status(m: &Move) -> Status {
    let mut v = vec![format!(
        "{:>3}  {}  {}  {} GB  {}",
        m.id,
        m.when,
        if m.state == State::Undone { "undone" } else { "moved " },
        gb2(m.bytes),
        m.source.display()
    )];
    let mut attention = false;
    let line = |v: &mut Vec<String>, s: String| v.push(format!("       {s}"));
    let old = m.old.as_ref().filter(|o| o.is_dir());
    match (m.state, m.method) {
        (State::Moved, Method::Junction) => {
            let mut again = None;
            match win::link_target(&m.source) {
                Some(t) if crate::caches::same(&t, &m.dest) => {
                    if m.dest.is_dir() {
                        line(&mut v, format!("junction to {}", m.dest.display()));
                    } else {
                        attention = true;
                        line(
                            &mut v,
                            format!(
                                "junction to {}, which cannot be reached: {}",
                                m.dest.display(),
                                unreachable(&m.dest)
                            ),
                        );
                        if old.is_some() {
                            line(&mut v, format!("puts the old copy back: space-hunter back {}", m.id));
                        }
                    }
                }
                Some(t) => {
                    attention = true;
                    line(&mut v, format!("junction to {}, not to {}", t.display(), m.dest.display()));
                }
                None if m.source.exists() => {
                    attention = true;
                    line(
                        &mut v,
                        "no longer a junction: a program or a clean-up replaced it with a new folder.".into(),
                    );
                    if m.dest.is_dir() {
                        line(&mut v, format!("copy no longer in use: {}", delete_command(&m.dest)));
                    }
                    if let Some(to) = to_arg(m) {
                        again = Some(format!(
                            "move the new folder again{}: space-hunter move {} --to {to}",
                            if m.dest.is_dir() || old.is_some() {
                                " (after the delete commands above)"
                            } else {
                                ""
                            },
                            ps_quote(&m.source.display().to_string())
                        ));
                    }
                }
                None => {
                    attention = true;
                    line(
                        &mut v,
                        format!("missing: nothing is at this path. The copy is at {}", m.dest.display()),
                    );
                }
            }
            if let Some(o) = old {
                line(&mut v, format!("old copy waiting: {}", delete_command(o)));
            }
            if let Some(a) = again {
                line(&mut v, a);
            }
        }
        (State::Moved, Method::TempVars) => {
            let now = tempvars::get("TEMP").unwrap_or_default();
            if crate::caches::same(Path::new(&now), &m.dest) {
                if m.dest.is_dir() {
                    line(&mut v, format!("TEMP and TMP name {}", m.dest.display()));
                } else {
                    attention = true;
                    line(
                        &mut v,
                        format!(
                            "TEMP and TMP name {}, which cannot be reached: {}",
                            m.dest.display(),
                            unreachable(&m.dest)
                        ),
                    );
                }
            } else {
                attention = true;
                line(&mut v, format!("TEMP is now {now}, not {}", m.dest.display()));
            }
            line(&mut v, format!("old temp leftovers: {}", empty_command(&m.source)));
        }
        (State::Undone, _) => {
            if m.dest.is_dir() {
                line(&mut v, format!("copy left on the other drive: {}", delete_command(&m.dest)));
            }
        }
    }
    Status { lines: v, attention }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destinations() {
        assert_eq!(dest_root("d").unwrap(), PathBuf::from(r"D:\cache-mover"));
        assert_eq!(dest_root(r"D:\").unwrap(), PathBuf::from(r"D:\cache-mover"));
        assert_eq!(dest_root(r"D:\moved\").unwrap(), PathBuf::from(r"D:\moved"));
        assert!(dest_root("moved").is_err());
        assert_eq!(
            dest_for(Path::new(r"D:\cache-mover"), Path::new(r"C:\Users\pat\.nuget\packages")),
            PathBuf::from(r"D:\cache-mover\C\Users\pat\.nuget\packages")
        );
        assert_eq!(
            old_path(Path::new(r"C:\Users\pat\.nuget\packages\")),
            PathBuf::from(r"C:\Users\pat\.nuget\packages.cache-mover-old")
        );
        assert_eq!(
            delete_command(Path::new(r"C:\it's")),
            r"Remove-Item -LiteralPath 'C:\it''s' -Recurse -Force"
        );
    }

    #[test]
    fn status_names_the_drive_that_is_gone() {
        let gone = ('D'..='Z').find(|l| !Path::new(&format!("{l}:\\")).exists()).unwrap();
        assert_eq!(
            unreachable(Path::new(&format!(r"{gone}:\cache-mover\C\x"))),
            format!("{gone}: is not connected. Programs that open this folder fail until it is.")
        );
        let here = std::env::temp_dir().join("cache-mover-no-such-folder");
        let l = crate::caches::letter(&here).unwrap();
        assert_eq!(unreachable(&here), format!("{l}: is connected, but the copy is not there."));
    }

    #[test]
    fn move_again_names_the_same_destination() {
        let m = |dest: &str| Move {
            id: 1,
            when: String::new(),
            state: State::Moved,
            method: Method::Junction,
            source: PathBuf::from(r"C:\Users\pat\proj\target"),
            dest: PathBuf::from(dest),
            old: None,
            bytes: 0,
            files: 0,
            prev: String::new(),
        };
        assert_eq!(to_arg(&m(r"D:\cache-mover\C\Users\pat\proj\target")).as_deref(), Some("D:"));
        assert_eq!(to_arg(&m(r"d:\Cache-Mover\c\users\pat\proj\target")).as_deref(), Some("D:"));
        assert_eq!(
            to_arg(&m(r"D:\moved here\C\Users\pat\proj\target")).as_deref(),
            Some(r"'D:\moved here'")
        );
        assert_eq!(to_arg(&m(r"D:\elsewhere\target")), None);
    }

    #[test]
    fn folders_together_must_fit_the_drive() {
        let room = Room {
            letter: 'D',
            total: 1000,
            free: 100,
            limit: 95,
            limit_from: LimitFrom::Own,
            usb: None,
        };
        let plan = |src: &str, bytes: u64| Plan {
            source: PathBuf::from(src),
            kind: "NuGet cache".into(),
            how: How::Junction,
            dest: PathBuf::new(),
            old: PathBuf::new(),
            listing: Listing::default(),
            bytes,
            files: 1,
            room: Some(room.clone()),
            problems: vec![],
        };
        let mut two = vec![plan(r"C:\a", 60), plan(r"C:\b", 60)];
        check_together(&mut two);
        assert!(two
            .iter()
            .all(|p| p.problems == ["Together they need 0.00 GB on D:, which has 0.00 GB free."]));
        let mut fits = vec![plan(r"C:\a", 20), plan(r"C:\b", 20)];
        check_together(&mut fits);
        assert!(fits.iter().all(|p| p.problems.is_empty()), "{:?}", fits[0].problems);
        let mut limit = vec![plan(r"C:\a", 30), plan(r"C:\b", 30)];
        check_together(&mut limit);
        assert!(limit[0].problems[0].contains("over its 95% limit"), "{:?}", limit[0].problems);
    }

    #[test]
    fn room_line_and_limit() {
        let r = Room {
            letter: 'D',
            total: 1000 * 1_073_741_824,
            free: 500 * 1_073_741_824,
            limit: 85,
            limit_from: LimitFrom::Own,
            usb: Some(true),
        };
        let l = r.line(100 * 1_073_741_824);
        assert_eq!(
            l,
            "D:  50.0% used now, 60.0% after; limit 85%. Free: 500.00 GB now, 400.00 GB after."
        );
        assert!(r.pct_after(400 * 1_073_741_824) > 85.0);
    }
}
