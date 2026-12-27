//! Copies the program makes by itself, at most one a day, the last seven in `copies` beside the database. They guard
//! against a damaged file, not a lost drive. A damaged database is never copied over a good copy.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::{Connection, OpenFlags};

const DAY: u64 = 86_400;

pub struct DayCopy {
    pub path: PathBuf,
    pub made: SystemTime,
}

fn day(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / DAY)
}

fn folder(data: &Path) -> PathBuf {
    data.with_file_name("copies")
}

/// The copies there are, newest first.
pub fn list(data: &Path) -> Vec<DayCopy> {
    let files = std::fs::read_dir(folder(data))
        .into_iter()
        .flatten()
        .flatten();
    let mut all: Vec<DayCopy> = files
        .filter(|f| f.path().extension().is_some_and(|e| e == "db"))
        .filter_map(|f| {
            Some(DayCopy {
                path: f.path(),
                made: f.metadata().ok()?.modified().ok()?,
            })
        })
        .collect();
    all.sort_by_key(|c| std::cmp::Reverse(c.made));
    all
}

/// "3 hours ago", for a list of copies.
pub fn age(made: SystemTime, now: SystemTime) -> String {
    let h = now.duration_since(made).unwrap_or(Duration::ZERO).as_secs() / 3600;
    match h {
        0 => "less than an hour ago".into(),
        1 => "1 hour ago".into(),
        2..=47 => format!("{h} hours ago"),
        _ => format!("{} days ago", h / 24),
    }
}

fn sound(conn: &Connection) -> Result<(), String> {
    let said: String = conn
        .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if said == "ok" {
        Ok(())
    } else {
        Err(format!("the database is damaged: {said}"))
    }
}

fn flush(p: &Path) -> std::io::Result<()> {
    std::fs::File::options().write(true).open(p)?.sync_all()
}

/// Makes today's copy if there is none yet. True when one was made.
pub fn keep(conn: &Connection, data: &Path, now: SystemTime) -> Result<bool, String> {
    if list(data).first().is_some_and(|c| day(c.made) == day(now)) {
        return Ok(false);
    }
    sound(conn)?;
    let dest = folder(data).join(format!("copy-{}.db", day(now) % 7 + 1));
    let fail = |e: std::io::Error| format!("{}: {e}", dest.display());
    std::fs::create_dir_all(folder(data)).map_err(fail)?;
    // A name of its own, so the window and a command can do this at the same moment.
    let part = dest.with_extension(format!("{}.part", std::process::id()));
    let _ = std::fs::remove_file(&part);
    conn.execute("VACUUM INTO ?1", [part.to_string_lossy()])
        .map_err(|e| e.to_string())?;
    flush(&part)
        .and_then(|()| std::fs::rename(&part, &dest))
        .map_err(fail)?;
    Ok(true)
}

/// Puts a copy (or any backup file with this program's `table`) in place of the database. The file it replaces is kept
/// beside it; returns where.
pub fn restore(data: &Path, from: &Path, table: &str, now: SystemTime) -> Result<PathBuf, String> {
    {
        let c = Connection::open_with_flags(from, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| e.to_string())?;
        sound(&c)?;
        c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
            r.get::<_, i64>(0)
        })
        .map_err(|e| format!("{} is not a copy this program made: {e}", from.display()))?;
    }
    let fail = |e: std::io::Error| format!("{}: {e}", data.display());
    let part = data.with_extension("db.part");
    std::fs::copy(from, &part)
        .and_then(|_| flush(&part))
        .map_err(fail)?;
    let secs = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let old = data.with_extension(format!("replaced-{secs}.db"));
    // The write-ahead files go along: left behind, they would be applied to the copy.
    for end in ["", "-wal", "-shm"] {
        let name = |p: &Path| PathBuf::from(format!("{}{end}", p.display()));
        match std::fs::rename(name(data), name(&old)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(fail(e)),
            _ => {}
        }
    }
    std::fs::rename(&part, data).map_err(fail)?;
    Ok(old)
}

/// The `restore` command: lists the copies, or puts one in place. `prog` is how the person calls the program.
pub fn command(
    data: &Path,
    table: &str,
    which: Option<&str>,
    yes: bool,
    prog: &str,
) -> Result<String, String> {
    let (all, now) = (list(data), SystemTime::now());
    let Some(which) = which else {
        if all.is_empty() {
            return Err("there are no copies yet; one is made each day the program runs".into());
        }
        let rows: Vec<String> = all
            .iter()
            .enumerate()
            .map(|(i, c)| format!("  {}  {}", i + 1, age(c.made, now)))
            .collect();
        return Ok(format!(
            "Copies, newest first:\n{}\nTo use one: {prog} restore 1 --yes",
            rows.join("\n")
        ));
    };
    let from = match which
        .parse::<usize>()
        .ok()
        .and_then(|n| all.get(n.wrapping_sub(1)))
    {
        Some(c) => c.path.clone(),
        None if Path::new(which).is_file() => PathBuf::from(which),
        None => {
            return Err(format!(
                "there is no copy or file {which}; {prog} restore lists the copies"
            ))
        }
    };
    if !yes {
        return Err(format!(
            "this uses {} instead of the data now, and what changed since is not in it. The file it replaces is kept.\nNothing changed yet. To do it: {prog} restore {which} --yes",
            from.display()
        ));
    }
    let old = restore(data, &from, table, now).map_err(|e| {
        format!("nothing was put in place: {e}. If the window is open, close it first")
    })?;
    Ok(format!(
        "The copy is in place. The file it replaced is kept: {}",
        old.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("day-copies-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("data.db")
    }

    fn open(p: &Path) -> Connection {
        let c = Connection::open(p).unwrap();
        c.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE IF NOT EXISTS t (x)")
            .unwrap();
        c
    }

    #[test]
    fn a_damaged_file_comes_back_and_leftover_write_ahead_files_do_not_touch_it() {
        let p = data("back");
        let c = open(&p);
        c.execute("INSERT INTO t VALUES (1)", []).unwrap();
        let now = SystemTime::now();
        assert!(keep(&c, &p, now).unwrap());
        assert!(!keep(&c, &p, now).unwrap(), "one a day");
        c.execute("INSERT INTO t VALUES (2)", []).unwrap();
        // As after a crash: the newest row is only in the write-ahead file.
        let wal = PathBuf::from(format!("{}-wal", p.display()));
        let bytes = std::fs::read(&wal).unwrap();
        drop(c);
        std::fs::write(&p, b"damaged").unwrap();
        std::fs::write(&wal, bytes).unwrap();
        assert!(command(&p, "t", Some("1"), false, "x")
            .unwrap_err()
            .contains("Nothing changed yet"));
        command(&p, "t", Some("1"), true, "x").unwrap();
        let n: i64 = open(&p)
            .query_row("SELECT count(*) FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_week_keeps_seven_copies_and_another_programs_file_is_refused() {
        let p = data("week");
        let c = open(&p);
        for d in 0..9 {
            let when = SystemTime::now() + Duration::from_secs(d * DAY);
            assert!(keep(&c, &p, when).unwrap());
            let newest = folder(&p).join(format!("copy-{}.db", day(when) % 7 + 1));
            std::fs::File::options()
                .write(true)
                .open(newest)
                .unwrap()
                .set_modified(when)
                .unwrap();
        }
        assert_eq!(list(&p).len(), 7);
        drop(c);
        let other = p.with_file_name("other.db");
        Connection::open(&other)
            .unwrap()
            .execute_batch("CREATE TABLE u (x)")
            .unwrap();
        assert!(restore(&p, &other, "t", SystemTime::now()).is_err());
        assert!(p.exists());
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
}
