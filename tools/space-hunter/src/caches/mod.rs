//! Moving caches: big folders that programs rebuild go to a drive with room, with a junction left in
//! their place, so programs keep using the same path. Every move is a dry run unless confirmed,
//! keeps the old copy until the person deletes it, and can be undone with `back`.
//! This was the separate tool cache-mover; its record, settings and folder names are used as they are,
//! so moves made with it show here and either program can undo them.

pub mod cmd;
pub mod config;
pub mod copy;
pub mod find;
pub mod ledger;
pub mod mover;
pub mod page;
pub mod tempvars;
pub mod win;

use std::path::{Path, PathBuf};

/// Where the settings and the record of moves are: %CACHE_MOVER_HOME%; else %SPACE_HUNTER_HOME%; else
/// cache-mover's own folder when it has a record or settings; else space-hunter's folder.
pub fn home() -> PathBuf {
    let var = |n: &str| std::env::var_os(n).filter(|h| !h.is_empty()).map(PathBuf::from);
    if let Some(h) = var("CACHE_MOVER_HOME").or_else(|| var("SPACE_HUNTER_HOME")) {
        return h;
    }
    let earlier = var("USERPROFILE").unwrap_or_else(|| PathBuf::from(".")).join(".cache-mover");
    if ["moves.tsv", "config.toml"].iter().any(|f| earlier.join(f).exists()) {
        return earlier;
    }
    crate::filegraph::home()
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
