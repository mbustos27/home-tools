//! cache-mover: moves big caches that programs rebuild to a drive with room and leaves a junction
//! in their place, so programs keep using the same path. Every move is a dry run unless confirmed,
//! keeps the old copy until the person deletes it, and can be undone with `back`.
//! The only place it writes besides a move's own folders is its home folder
//! (%CACHE_MOVER_HOME%, else %USERPROFILE%\.cache-mover).

pub mod config;
pub mod copy;
pub mod find;
pub mod ledger;
pub mod mover;
pub mod tempvars;
pub mod ui;
pub mod win;

use std::path::{Path, PathBuf};

/// Home folder: settings and the move ledger.
pub fn home() -> PathBuf {
    if let Some(h) = std::env::var_os("CACHE_MOVER_HOME").filter(|h| !h.is_empty()) {
        return PathBuf::from(h);
    }
    let profile = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    profile.join(".cache-mover")
}

/// A path without the `\\?\` or `\??\` prefix Windows APIs sometimes add, backslashes only.
pub fn plain(p: &Path) -> PathBuf {
    let s = p.to_string_lossy().replace('/', "\\");
    let s = s
        .strip_prefix(r"\\?\UNC\")
        .map(|r| format!(r"\\{r}"))
        .or_else(|| s.strip_prefix(r"\\?\").map(str::to_string))
        .or_else(|| s.strip_prefix(r"\??\").map(str::to_string))
        .unwrap_or(s);
    PathBuf::from(s.trim_end_matches('\\').to_string() + if s.len() == 3 && s.ends_with(":\\") { "\\" } else { "" })
}

/// Case-insensitive path comparison, the way Windows compares them.
pub fn same(a: &Path, b: &Path) -> bool {
    low(a) == low(b)
}

/// Whether `inner` is `outer` or inside it.
pub fn inside(inner: &Path, outer: &Path) -> bool {
    let (i, o) = (low(inner), low(outer));
    i == o || i.starts_with(&format!("{}\\", o.trim_end_matches('\\')))
}

fn low(p: &Path) -> String {
    plain(p).to_string_lossy().trim_end_matches('\\').to_lowercase()
}

/// The drive letter a path is on, if it starts with one.
pub fn letter(p: &Path) -> Option<char> {
    let s = plain(p).to_string_lossy().into_owned();
    let mut c = s.chars();
    match (c.next(), c.next()) {
        (Some(l), Some(':')) if l.is_ascii_alphabetic() => Some(l.to_ascii_uppercase()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_compare_like_windows() {
        assert_eq!(plain(Path::new(r"\\?\D:\a\b")), PathBuf::from(r"D:\a\b"));
        assert_eq!(plain(Path::new(r"\??\D:\a\")), PathBuf::from(r"D:\a"));
        assert_eq!(plain(Path::new(r"D:\")), PathBuf::from(r"D:\"));
        assert!(same(Path::new(r"c:\Users\X"), Path::new(r"C:\users\x\")));
        assert!(inside(Path::new(r"C:\a\b\c"), Path::new(r"c:\A\b")));
        assert!(!inside(Path::new(r"C:\a\bc"), Path::new(r"C:\a\b")));
        assert_eq!(letter(Path::new(r"\\?\d:\x")), Some('D'));
        assert_eq!(letter(Path::new(r"\\server\share")), None);
    }
}
