//! Copies the program makes by itself: one for each weekday, in `copies` beside the data file. A damaged file then costs at most a day.
//! They guard against a damaged file, not a lost drive: `Store::backup_into` is for another drive.
use super::{Store, StoreError};
use crate::domain::local_date;
use jiff::{Timestamp, tz::TimeZone};
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};

pub struct DayCopy {
    pub path: PathBuf,
    pub made: Timestamp,
}

fn folder(data: &Path) -> PathBuf {
    data.with_file_name("copies")
}

/// The copies there are, newest first.
pub fn list(data: &Path) -> Vec<DayCopy> {
    let files = std::fs::read_dir(folder(data)).into_iter().flatten().flatten();
    let mut all: Vec<DayCopy> = files
        .filter(|f| f.path().extension().is_some_and(|e| e == "db"))
        .filter_map(|f| Some(DayCopy { path: f.path(), made: Timestamp::try_from(f.metadata().ok()?.modified().ok()?).ok()? }))
        .collect();
    all.sort_by_key(|c| std::cmp::Reverse(c.made));
    all
}

/// Every page and index reads back as it should.
fn sound(conn: &Connection) -> Result<(), StoreError> {
    let said: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    if said == "ok" { Ok(()) } else { Err(StoreError::Corrupt(said)) }
}

fn io(what: &Path) -> impl Fn(std::io::Error) -> StoreError + '_ {
    move |e| StoreError::File(format!("{}: {e}", what.display()))
}

impl Store {
    /// Makes today's copy if there is none yet. A damaged file is never copied over a good copy. True when one was made.
    pub fn keep_day_copy(&self, data: &Path, tz: &TimeZone, now: Timestamp) -> Result<bool, StoreError> {
        let today = local_date(tz, now);
        let dest = folder(data).join(format!("{}.db", today.strftime("%A")));
        if list(data).iter().any(|c| c.path == dest && local_date(tz, c.made) == today) {
            return Ok(false);
        }
        sound(&self.conn)?;
        std::fs::create_dir_all(folder(data)).map_err(io(&dest))?;
        // a name of its own, so the app and the command line can do this at the same moment
        let part = dest.with_extension(format!("{}.part", std::process::id()));
        let _ = std::fs::remove_file(&part);
        self.backup(&part)?;
        std::fs::File::options().write(true).open(&part).and_then(|f| f.sync_all()).map_err(io(&part))?;
        std::fs::rename(&part, &dest).map_err(io(&dest))?;
        Ok(true)
    }
}

/// Puts a copy in place of the data file. The file it replaces is kept beside it; returns where.
pub fn restore(data: &Path, from: &Path, now: Timestamp) -> Result<PathBuf, StoreError> {
    {
        let c = Connection::open_with_flags(from, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        sound(&c)?;
        // a good file of some other program is not this one's data
        c.query_row("SELECT count(*) FROM med", [], |r| r.get::<_, i64>(0))?;
    }
    let part = data.with_extension("db.part");
    std::fs::copy(from, &part).map_err(io(&part))?;
    std::fs::File::options().write(true).open(&part).and_then(|f| f.sync_all()).map_err(io(&part))?;
    let old = data.with_file_name(format!("meds.replaced-{}.db", now.as_second()));
    // the write-ahead files go along: left behind, they would be applied to the copy
    for end in ["", "-wal", "-shm"] {
        let name = |p: &Path| PathBuf::from(format!("{}{end}", p.display()));
        match std::fs::rename(name(data), name(&old)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(data)(e)),
            _ => {}
        }
    }
    std::fs::rename(&part, data).map_err(io(data))?;
    Ok(old)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{info, ready};
    use super::*;
    use crate::store::crypto::Dpapi;

    fn now() -> Timestamp {
        Timestamp::now()
    }

    fn names(s: &Store) -> Vec<String> {
        s.meds().unwrap().into_iter().map(|m| m.info.name).collect()
    }

    #[test]
    fn a_damaged_or_missing_file_comes_back_from_the_days_copy() {
        for damage in ["cut", "zero", "missing", "empty"] {
            let dir = tempfile::tempdir().unwrap();
            let data = dir.path().join("meds.db");
            {
                let (s, _) = ready(Store::open(&data, &Dpapi).unwrap());
                s.add_med(&info("Med Alpha"), now()).unwrap();
                assert!(s.keep_day_copy(&data, &TimeZone::UTC, now()).unwrap());
                assert!(!s.keep_day_copy(&data, &TimeZone::UTC, now()).unwrap(), "one a day");
            }
            let bytes = std::fs::read(&data).unwrap();
            match damage {
                "cut" => std::fs::write(&data, &bytes[..bytes.len() / 2]).unwrap(),
                "zero" => std::fs::write(&data, vec![0; bytes.len()]).unwrap(),
                "empty" => std::fs::write(&data, b"").unwrap(),
                _ => std::fs::remove_file(&data).unwrap(),
            }
            let Err(e) = Store::open(&data, &Dpapi) else { panic!("{damage}: opened") };
            assert!(e.damaged(), "{damage}: {e}");
            let old = restore(&data, &list(&data)[0].path, now()).unwrap();
            assert_eq!(old.exists(), damage != "missing", "the replaced file is kept");
            assert_eq!(names(&ready(Store::open(&data, &Dpapi).unwrap()).0), ["Med Alpha"], "{damage}");
        }
    }

    #[test]
    fn a_file_damaged_inside_is_not_copied_over_a_good_copy() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("meds.db");
        let (s, _) = ready(Store::open(&data, &Dpapi).unwrap());
        s.add_med(&info("Med Alpha"), now()).unwrap();
        s.keep_day_copy(&data, &TimeZone::UTC, now()).unwrap();
        let good = std::fs::read(&list(&data)[0].path).unwrap();
        // an index that points at nothing: the file still opens
        s.conn.execute_batch("PRAGMA writable_schema=ON; UPDATE sqlite_schema SET rootpage=2 WHERE name='event_med'; PRAGMA writable_schema=RESET;").unwrap();
        let week = crate::domain::add_secs(now(), 7 * 86_400);
        assert!(s.keep_day_copy(&data, &TimeZone::UTC, week).is_err());
        assert_eq!(std::fs::read(&list(&data)[0].path).unwrap(), good);
    }

    #[test]
    fn restore_refuses_a_file_that_is_not_a_sound_copy_and_leaves_the_data() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("meds.db");
        {
            let (s, _) = ready(Store::open(&data, &Dpapi).unwrap());
            s.add_med(&info("Med Alpha"), now()).unwrap();
        }
        let bad = dir.path().join("bad.db");
        std::fs::write(&bad, b"not a database at all").unwrap();
        let other = dir.path().join("other.db");
        Connection::open(&other).unwrap().execute_batch("CREATE TABLE t (x)").unwrap();
        for f in [&bad, &other, &dir.path().join("gone.db")] {
            assert!(restore(&data, f, now()).is_err(), "{}", f.display());
            assert_eq!(names(&ready(Store::open(&data, &Dpapi).unwrap()).0), ["Med Alpha"]);
        }
    }
}
