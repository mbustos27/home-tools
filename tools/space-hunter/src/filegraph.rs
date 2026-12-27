//! Saves a scan in the FileGraph SQLite format (same tables and columns as
//! scripts\filegraph.py), in space-hunter's own folder. Point FileGraph at it with
//! FILEGRAPH_DB=%USERPROFILE%\.space-hunter\filegraph.db. Sample file names are not stored.

use crate::scan::{visit, Node, Scan};
use rusqlite::{params, Connection, OpenFlags};
use std::path::{Path, PathBuf};

/// %SPACE_HUNTER_HOME%, else %USERPROFILE%\.space-hunter. The only place space-hunter writes.
pub fn home() -> PathBuf {
    if let Some(h) = std::env::var_os("SPACE_HUNTER_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(h);
    }
    let profile = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    profile.join(".space-hunter")
}

pub fn db_path() -> PathBuf {
    home().join("filegraph.db")
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS scans(id INTEGER PRIMARY KEY AUTOINCREMENT, started REAL, finished REAL, roots TEXT, dirs INTEGER, files INTEGER, bytes INTEGER);
CREATE TABLE IF NOT EXISTS dirs(path TEXT PRIMARY KEY, parent TEXT, name TEXT, drive TEXT, depth INTEGER, own_files INTEGER, own_bytes INTEGER,
    total_files INTEGER, total_bytes INTEGER, newest REAL, exts TEXT, samples TEXT, children TEXT, sig TEXT, seen_scan INTEGER, first_seen REAL, changed_scan INTEGER);
CREATE TABLE IF NOT EXISTS cats(path TEXT PRIMARY KEY, sig TEXT, category TEXT, purpose TEXT, tags TEXT, summary TEXT, confidence REAL, source TEXT, ts REAL);
CREATE TABLE IF NOT EXISTS big_files(path TEXT PRIMARY KEY, dir TEXT, size INTEGER, disk INTEGER, mtime REAL, ext TEXT, seen_scan INTEGER);
CREATE TABLE IF NOT EXISTS history(scan_id INTEGER, path TEXT, total_bytes INTEGER, total_files INTEGER);
CREATE INDEX IF NOT EXISTS i_dirs_parent ON dirs(parent);
CREATE INDEX IF NOT EXISTS i_dirs_drive ON dirs(drive, depth);
CREATE INDEX IF NOT EXISTS i_big_dir ON big_files(dir);
CREATE INDEX IF NOT EXISTS i_hist ON history(scan_id, path);
";

fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn log_bucket(n: u64) -> u32 {
    64 - n.leading_zeros()
}

/// The last saved read of exactly this root, if the database has one: when it started, and the
/// saved size of every folder under the root. Opens read-only and never creates the file.
pub fn previous(db: &Path, root: &Path) -> Option<crate::changes::Previous> {
    if !db.is_file() {
        return None;
    }
    let con = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let root_s = root.display().to_string();
    let started: f64 = con
        .query_row(
            "SELECT started FROM scans WHERE roots = ?1 AND finished IS NOT NULL ORDER BY id DESC LIMIT 1",
            params![root_s],
            |r| r.get(0),
        )
        .ok()?;
    // LIKE also matches other cases and treats _ as any character, so rows are checked again here.
    let base = root_s.trim_end_matches('\\');
    let prefix = format!("{base}\\");
    let mut q = con
        .prepare("SELECT path, total_bytes FROM dirs WHERE path = ?1 OR path LIKE ?2")
        .ok()?;
    let bytes = q
        .query_map(params![root_s, format!("{prefix}%")], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as u64))
        })
        .ok()?
        .filter_map(Result::ok)
        .filter(|(p, _)| *p == root_s || p.starts_with(&prefix))
        .collect();
    Some(crate::changes::Previous { started, bytes })
}

/// Saves one scan. Returns the scan id.
pub fn save(db: &Path, scan: &Scan, started: f64) -> rusqlite::Result<i64> {
    if let Some(dir) = db.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut con = Connection::open(db)?;
    con.execute_batch(SCHEMA)?;
    let tx = con.transaction()?;
    let root = &scan.root;
    let root_s = root.path.display().to_string();
    tx.execute("INSERT INTO scans(started, roots) VALUES(?1, ?2)", params![started, root_s])?;
    let id = tx.last_insert_rowid();
    let drive = {
        let b = root_s.as_bytes();
        if b.len() > 1 && b[1] == b':' {
            root_s[..2].to_uppercase()
        } else {
            String::new()
        }
    };
    let now = crate::fmt::now() as f64;
    {
        let mut ins = tx.prepare(
            "INSERT INTO dirs(path,parent,name,drive,depth,own_files,own_bytes,total_files,total_bytes,newest,exts,samples,children,sig,seen_scan,first_seen,changed_scan)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'[]',?12,?13,?14,?15,?14)
             ON CONFLICT(path) DO UPDATE SET parent=excluded.parent,name=excluded.name,drive=excluded.drive,depth=excluded.depth,
             own_files=excluded.own_files,own_bytes=excluded.own_bytes,total_files=excluded.total_files,total_bytes=excluded.total_bytes,
             newest=excluded.newest,exts=excluded.exts,children=excluded.children,
             changed_scan=CASE WHEN dirs.sig=excluded.sig THEN dirs.changed_scan ELSE excluded.changed_scan END,
             sig=excluded.sig,seen_scan=excluded.seen_scan",
        )?;
        let mut big =
            tx.prepare("INSERT OR REPLACE INTO big_files(path,dir,size,disk,mtime,ext,seen_scan) VALUES(?1,?2,?3,?3,?4,?5,?6)")?;
        let mut hist = tx.prepare("INSERT INTO history(scan_id,path,total_bytes,total_files) VALUES(?1,?2,?3,?4)")?;
        let mut err = None;
        visit(root, &mut |d: &Node| {
            if err.is_some() {
                return;
            }
            let p = d.path.display().to_string();
            let parent = if d.depth == 0 {
                None
            } else {
                d.path.parent().map(|x| x.display().to_string())
            };
            let exts = format!(
                "[{}]",
                d.exts
                    .iter()
                    .map(|(e, b)| format!("[{},{}]", json_str(e), b))
                    .collect::<Vec<_>>()
                    .join(",")
            );
            let children = format!("[{}]", d.children.iter().map(|c| json_str(&c.name)).collect::<Vec<_>>().join(","));
            let top: Vec<&str> = d.exts.iter().take(3).map(|(e, _)| e.as_str()).collect();
            let sig = format!(
                "{}|{}|{}|{}",
                d.name.to_lowercase(),
                log_bucket(d.total_files),
                log_bucket(d.total_bytes),
                top.join(",")
            );
            let r = ins
                .execute(params![
                    p,
                    parent,
                    d.name,
                    drive,
                    d.depth,
                    d.own_files,
                    d.own_bytes,
                    d.total_files,
                    d.total_bytes,
                    d.newest as f64,
                    exts,
                    children,
                    sig,
                    id,
                    now
                ])
                .and_then(|_| {
                    for f in d.files.iter().filter(|f| f.size >= crate::scan::BIG_FILE) {
                        let ext = f.path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                        big.execute(params![f.path.display().to_string(), p, f.size, f.mtime as f64, ext, id])?;
                    }
                    if d.depth <= crate::changes::DEPTH {
                        hist.execute(params![id, p, d.total_bytes, d.total_files])?;
                    }
                    Ok(())
                });
            if let Err(e) = r {
                err = Some(e);
            }
        });
        if let Some(e) = err {
            return Err(e);
        }
    }
    let like = format!("{}\\%", root_s.trim_end_matches('\\'));
    tx.execute(
        "DELETE FROM dirs WHERE (path = ?1 OR path LIKE ?2) AND seen_scan != ?3",
        params![root_s, like, id],
    )?;
    tx.execute(
        "DELETE FROM big_files WHERE (dir = ?1 OR dir LIKE ?2) AND seen_scan != ?3",
        params![root_s, like, id],
    )?;
    tx.execute(
        "UPDATE scans SET finished=?1, dirs=?2, files=?3, bytes=?4 WHERE id=?5",
        params![crate::fmt::now() as f64, scan.dirs, root.total_files, root.total_bytes, id],
    )?;
    tx.commit()?;
    Ok(id)
}
