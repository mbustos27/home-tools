//! The ledger file. One JSON file in the data folder, replaced atomically, with the previous version kept as `ledger.json.bak`.
//! A ledger that cannot be read is an error, never "empty": an unreadable file is not overwritten.
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ingest::parse_date;
use crate::model::{Item, Status};
use crate::policy::Policy;
use crate::report;

pub const HOME_ENV: &str = "INBOX_LEDGER_HOME";
const FORMAT: u32 = 1;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ledger {
    pub format: u32,
    pub next_id: u32,
    pub items: Vec<Item>,
}

/// `INBOX_LEDGER_HOME`, else `%LOCALAPPDATA%\inbox-ledger`.
pub fn home() -> Result<PathBuf, String> {
    if let Some(h) = std::env::var_os(HOME_ENV).filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(h));
    }
    let base = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set, so the data folder is unknown; set INBOX_LEDGER_HOME")?;
    Ok(PathBuf::from(base).join("inbox-ledger"))
}

pub fn ledger_path(home: &Path) -> PathBuf {
    home.join("ledger.json")
}

pub fn load(home: &Path) -> Result<Ledger, String> {
    let path = ledger_path(home);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Ledger { format: FORMAT, next_id: 1, items: Vec::new() }),
        Err(e) => return Err(format!("{} could not be read: {e}", path.display())),
    };
    let ledger: Ledger = serde_json::from_str(&text).map_err(|e| {
        format!(
            "{} is not a ledger this program can read ({e}); it was left as it is. deadlines undo goes back to the version before the last change",
            path.display()
        )
    })?;
    if ledger.format != FORMAT {
        return Err(format!("{} is format {}, this program reads format {FORMAT}", path.display(), ledger.format));
    }
    Ok(ledger)
}

/// Held while a change is read, made and saved, so the window and a command never save over each other.
/// It lets go when dropped, also when the program is ended.
pub fn lock(home: &Path) -> Result<std::fs::File, String> {
    let p = home.join("changing.lock");
    let fail = |e: std::io::Error| format!("{} could not be opened: {e}", p.display());
    std::fs::create_dir_all(home).map_err(fail)?;
    let f = std::fs::File::options().create(true).truncate(false).write(true).open(&p).map_err(fail)?;
    for _ in 0..200 {
        match f.try_lock() {
            Ok(()) => return Ok(f),
            Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(50)),
            Err(std::fs::TryLockError::Error(e)) => return Err(fail(e)),
        }
    }
    Err("Inbox Ledger is saving another change and has not finished in 10 seconds. Nothing was changed.".into())
}

/// An unchanged ledger is not written, so the backup copy stays the version before the last change.
pub fn save(home: &Path, ledger: &Ledger) -> Result<(), String> {
    std::fs::create_dir_all(home).map_err(|e| format!("{} could not be created: {e}", home.display()))?;
    let path = ledger_path(home);
    if path.exists() && load(home).is_ok_and(|old| old == *ledger) {
        return Ok(());
    }
    // A temp name per process, so two runs at once never write the same temp file; flushed to disk before the rename.
    let tmp = home.join(format!("ledger.json.{}.tmp", std::process::id()));
    let text = serde_json::to_string_pretty(ledger).map_err(|e| e.to_string())?;
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp).map_err(|e| format!("{} could not be written: {e}", tmp.display()))?;
        f.write_all(text.as_bytes()).and_then(|_| f.sync_all()).map_err(|e| format!("{} could not be written: {e}", tmp.display()))?;
    }
    if path.exists() {
        std::fs::copy(&path, home.join("ledger.json.bak")).map_err(|e| format!("the backup copy could not be made: {e}"))?;
    }
    std::fs::rename(&tmp, &path).map_err(|e| format!("{} could not be replaced: {e}", path.display()))
}

/// Marks rows done, dismissed or open again, all or none, and returns them. A row reopened after it closed by itself as of
/// `today` stays open.
pub fn set_status(home: &Path, wanted: &[u32], status: Status, today: chrono::NaiveDate) -> Result<Vec<Item>, String> {
    let _held = lock(home)?;
    let mut ledger = load(home)?;
    for id in wanted {
        if !ledger.items.iter().any(|i| i.id == *id) {
            return Err(format!("there is no row {id}; nothing was changed"));
        }
    }
    let stays: Vec<u32> = if status == Status::Open {
        // A done row would close again at once when it is reopened, so it is looked at as if it were open.
        let mut open = ledger.clone();
        open.items.iter_mut().filter(|i| wanted.contains(&i.id)).for_each(|i| i.status = Status::Open);
        open.items.iter().filter(|i| wanted.contains(&i.id) && (i.keep || report::closed(&open, i, today).is_some())).map(|i| i.id).collect()
    } else {
        Vec::new()
    };
    let mut out = Vec::new();
    for it in ledger.items.iter_mut().filter(|i| wanted.contains(&i.id)) {
        it.status = status;
        it.keep = stays.contains(&it.id);
        if status == Status::Open {
            it.snoozed_until = None;
        }
        out.push(it.clone());
    }
    save(home, &ledger)?;
    Ok(out)
}

/// Hides a row until a day. A day past the row's own deadline would hide it until it no longer matters, so that needs `past_ok`.
pub fn snooze(home: &Path, id: u32, until: chrono::NaiveDate, past_ok: bool) -> Result<Item, String> {
    let _held = lock(home)?;
    let mut ledger = load(home)?;
    let it = ledger.items.iter_mut().find(|i| i.id == id).ok_or(format!("there is no row {id}"))?;
    if let Some(d) = it.deadline.as_deref().and_then(|d| parse_date(d).ok())
        && until > d
        && !past_ok
    {
        return Err(format!("row {id}'s deadline is {d}, before {until}; add --past-deadline if that is what you want"));
    }
    it.snoozed_until = Some(until.to_string());
    let it = it.clone();
    save(home, &ledger)?;
    Ok(it)
}

/// Swaps the ledger with the version before the last change. A damaged ledger is set aside instead, and the copy stays.
pub fn undo(home: &Path) -> Result<String, String> {
    let _held = lock(home)?;
    let (path, bak) = (ledger_path(home), home.join("ledger.json.bak"));
    let text = match std::fs::read_to_string(&bak) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err("there is no earlier version to go back to".into()),
        Err(e) => return Err(format!("{} could not be read: {e}", bak.display())),
    };
    let old: Ledger = serde_json::from_str(&text).map_err(|e| format!("the earlier version is damaged too: {e}"))?;
    let mut said = "Went back to the version before the last change.".to_string();
    if load(home).is_err() {
        let aside = home.join(format!("ledger.damaged-{}.json", chrono::Local::now().format("%Y-%m-%d-%H%M%S")));
        std::fs::rename(&path, &aside).map_err(|e| format!("{} could not be set aside: {e}", path.display()))?;
        said += &format!(" The damaged file is kept: {}", aside.display());
    }
    save(home, &old)?;
    Ok(said)
}

/// The user's own return windows, if `policies.json` exists. A file that cannot be read is an error.
pub fn user_policies(home: &Path) -> Result<Vec<Policy>, String> {
    let path = home.join("policies.json");
    match std::fs::read_to_string(&path) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| format!("{} could not be read: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{} could not be read: {e}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_is_empty_but_unreadable_is_an_error_and_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).unwrap().items.is_empty());
        std::fs::write(ledger_path(dir.path()), "{not json").unwrap();
        assert!(load(dir.path()).is_err());
        assert_eq!(std::fs::read_to_string(ledger_path(dir.path())).unwrap(), "{not json");
    }

    #[test]
    fn save_keeps_the_previous_version() {
        let dir = tempfile::tempdir().unwrap();
        let mut l = load(dir.path()).unwrap();
        save(dir.path(), &l).unwrap();
        l.next_id = 7;
        save(dir.path(), &l).unwrap();
        let bak: Ledger = serde_json::from_str(&std::fs::read_to_string(dir.path().join("ledger.json.bak")).unwrap()).unwrap();
        assert_eq!(bak.next_id, 1);
        assert_eq!(load(dir.path()).unwrap().next_id, 7);
        save(dir.path(), &l).unwrap();
        undo(dir.path()).unwrap();
        assert_eq!(load(dir.path()).unwrap().next_id, 1, "saving the same thing again keeps the version before");
        undo(dir.path()).unwrap();
        assert_eq!(load(dir.path()).unwrap().next_id, 7, "a second undo swaps back");
        std::fs::write(ledger_path(dir.path()), "{not json").unwrap();
        let said = undo(dir.path()).unwrap();
        assert_eq!(load(dir.path()).unwrap().next_id, 1);
        assert_eq!(std::fs::read_to_string(said.split("kept: ").nth(1).unwrap()).unwrap(), "{not json");
    }

    #[test]
    fn changes_made_at_the_same_moment_are_all_kept() {
        let dir = tempfile::tempdir().unwrap();
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for _ in 0..25 {
                        let _held = lock(dir.path()).unwrap();
                        let mut l = load(dir.path()).unwrap();
                        l.next_id += 1;
                        save(dir.path(), &l).unwrap();
                    }
                });
            }
        });
        assert_eq!(load(dir.path()).unwrap().next_id, 101);
    }
}
