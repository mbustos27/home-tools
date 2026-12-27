//! The record of every move, so each one can be listed and undone: <home>\moves.tsv, one line per
//! move, tab-separated (Windows paths cannot hold tabs). Lines are rewritten, never removed.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Method {
    /// The folder now lives at `dest`; `source` is a junction to it.
    Junction,
    /// TEMP and TMP now name `dest`; `prev` holds their earlier values.
    TempVars,
}

impl Method {
    fn word(self) -> &'static str {
        match self {
            Method::Junction => "junction",
            Method::TempVars => "temp-vars",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum State {
    Moved,
    Undone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    pub id: u32,
    /// Local date and time of the move, "2026-12-18 7:42 PM".
    pub when: String,
    pub method: Method,
    pub source: PathBuf,
    pub dest: PathBuf,
    /// The original folder, renamed, kept until the person deletes it. Empty for TEMP moves.
    pub old: Option<PathBuf>,
    pub bytes: u64,
    pub files: u64,
    pub state: State,
    /// TEMP moves: the earlier values, "TEMP=...|TMP=...".
    pub prev: String,
}

pub fn path() -> PathBuf {
    crate::caches::home().join("moves.tsv")
}

pub fn load() -> Vec<Move> {
    std::fs::read_to_string(path()).map(|t| parse(&t)).unwrap_or_default()
}

pub fn parse(text: &str) -> Vec<Move> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() < 10 {
                return None;
            }
            Some(Move {
                id: f[0].parse().ok()?,
                when: f[1].into(),
                method: match f[2] {
                    "junction" => Method::Junction,
                    "temp-vars" => Method::TempVars,
                    _ => return None,
                },
                source: f[3].into(),
                dest: f[4].into(),
                old: (!f[5].is_empty()).then(|| f[5].into()),
                bytes: f[6].parse().ok()?,
                files: f[7].parse().ok()?,
                state: if f[8] == "undone" { State::Undone } else { State::Moved },
                prev: f[9].into(),
            })
        })
        .collect()
}

pub fn text(moves: &[Move]) -> String {
    let mut s = String::from("# cache-mover moves: id, when, method, source, destination, old copy, bytes, files, state, earlier values\n");
    for m in moves {
        let _ = writeln!(
            s,
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            m.id,
            m.when,
            m.method.word(),
            m.source.display(),
            m.dest.display(),
            m.old.as_deref().map(|p| p.display().to_string()).unwrap_or_default(),
            m.bytes,
            m.files,
            if m.state == State::Undone { "undone" } else { "moved" },
            m.prev
        );
    }
    s
}

/// Writes the whole ledger: to a side file first, then over the real one, so a crash cannot leave half a file.
pub fn save(moves: &[Move]) -> Result<(), String> {
    let p = path();
    let dir = p.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not make {}: {e}", dir.display()))?;
    let side = p.with_extension("tsv.new");
    std::fs::write(&side, text(moves)).map_err(|e| format!("Could not write {}: {e}", side.display()))?;
    std::fs::rename(&side, &p).map_err(|e| format!("Could not write {}: {e}", p.display()))
}

pub fn next_id(moves: &[Move]) -> u32 {
    moves.iter().map(|m| m.id).max().unwrap_or(0) + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let m = Move {
            id: 3,
            when: "2026-12-18 7:42 PM".into(),
            method: Method::Junction,
            source: r"C:\Users\pat\.nuget\packages".into(),
            dest: r"D:\cache-mover\C\Users\pat\.nuget\packages".into(),
            old: Some(r"C:\Users\pat\.nuget\packages.cache-mover-old".into()),
            bytes: 7_000_000_000,
            files: 12_345,
            state: State::Moved,
            prev: String::new(),
        };
        let t = temp_move();
        let all = vec![m.clone(), t.clone()];
        assert_eq!(parse(&text(&all)), all);
        assert_eq!(next_id(&all), 4);
        assert_eq!(parse("junk\n1\tx\n"), vec![]);
    }

    fn temp_move() -> Move {
        Move {
            id: 1,
            when: "2026-12-18 7:00 PM".into(),
            method: Method::TempVars,
            source: r"C:\Users\pat\AppData\Local\Temp".into(),
            dest: r"D:\cache-mover\Temp".into(),
            old: None,
            bytes: 0,
            files: 0,
            state: State::Undone,
            prev: r"TEMP=%USERPROFILE%\AppData\Local\Temp|TMP=%USERPROFILE%\AppData\Local\Temp".into(),
        }
    }
}
