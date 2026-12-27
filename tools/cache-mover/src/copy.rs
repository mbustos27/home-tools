//! Copying a folder tree and checking the copy file by file. Never deletes anything.

use rayon::prelude::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Path below the root.
    pub rel: PathBuf,
    pub len: u64,
    /// Last change, in nanoseconds since 1970 (NTFS keeps 100 ns steps).
    pub mtime: u64,
}

#[derive(Debug, Default, Clone)]
pub struct Listing {
    pub files: Vec<Entry>,
    pub dirs: Vec<PathBuf>,
    /// Junctions and links inside the tree. A move refuses trees that have any.
    pub links: Vec<PathBuf>,
    /// Folders that could not be read.
    pub unreadable: Vec<PathBuf>,
}

impl Listing {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.len).sum()
    }
}

fn mtime(m: &fs::Metadata) -> u64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

/// Every file and folder under `root`, without following junctions or links.
pub fn list(root: &Path) -> Listing {
    let mut out = Listing::default();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let dir = root.join(&rel);
        let Ok(rd) = fs::read_dir(&dir) else {
            out.unreadable.push(dir);
            continue;
        };
        for e in rd.flatten() {
            let r = rel.join(e.file_name());
            let Ok(m) = fs::symlink_metadata(e.path()) else {
                out.unreadable.push(e.path());
                continue;
            };
            if crate::win::is_link(&e.path()) {
                out.links.push(e.path());
            } else if m.is_dir() {
                out.dirs.push(r.clone());
                stack.push(r);
            } else {
                out.files.push(Entry {
                    rel: r,
                    len: m.len(),
                    mtime: mtime(&m),
                });
            }
        }
    }
    out.files.sort_by(|a, b| a.rel.cmp(&b.rel));
    out.dirs.sort();
    out
}

/// Copies every file of `src` into `dst`, skipping files already there with the same length and
/// change time (so a second run picks up where the first stopped). Prints progress to stderr.
/// Returns the first few failures as sentences.
pub fn sync(src: &Path, dst: &Path, listing: &Listing) -> Result<(), Vec<String>> {
    fs::create_dir_all(dst).map_err(|e| vec![format!("Could not make {}: {e}", dst.display())])?;
    for d in &listing.dirs {
        if let Err(e) = fs::create_dir_all(dst.join(d)) {
            return Err(vec![format!("Could not make {}: {e}", dst.join(d).display())]);
        }
    }
    let total = listing.bytes();
    let done = AtomicU64::new(0);
    let finished = AtomicBool::new(false);
    let errors = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        s.spawn(|| {
            let mut last = std::time::Instant::now();
            while !finished.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(200));
                if last.elapsed() >= Duration::from_secs(3) && total > 0 {
                    last = std::time::Instant::now();
                    let d = done.load(Ordering::Relaxed);
                    eprintln!(
                        "Copied {} of {} GB ({}%).",
                        space_hunter::fmt::gb2(d),
                        space_hunter::fmt::gb2(total),
                        d * 100 / total
                    );
                }
            }
        });
        listing.files.par_iter().for_each(|f| {
            let (from, to) = (src.join(&f.rel), dst.join(&f.rel));
            let current = fs::metadata(&to).ok().is_some_and(|m| m.len() == f.len && mtime(&m) == f.mtime);
            if !current {
                // A read-only file left by an earlier run would refuse the overwrite.
                if let Ok(m) = fs::metadata(&to) {
                    let mut p = m.permissions();
                    #[allow(clippy::permissions_set_readonly_false)]
                    p.set_readonly(false);
                    let _ = fs::set_permissions(&to, p);
                }
                if let Err(e) = fs::copy(&from, &to) {
                    if let Ok(mut v) = errors.lock() {
                        v.push(format!("{}: {e}", from.display()));
                    }
                }
            }
            done.fetch_add(f.len, Ordering::Relaxed);
        });
        finished.store(true, Ordering::Relaxed);
    });
    let mut errors = errors.into_inner().unwrap_or_default();
    if errors.is_empty() {
        return Ok(());
    }
    errors.sort();
    let n = errors.len();
    errors.truncate(5);
    if n > 5 {
        errors.push(format!("and {} more", n - 5));
    }
    Err(errors)
}

/// Files of `listing` (taken from the original) that are missing in `dst` or differ in length.
pub fn differences(dst: &Path, listing: &Listing) -> Vec<PathBuf> {
    let mut bad: Vec<PathBuf> = listing
        .files
        .par_iter()
        .filter(|f| !fs::metadata(dst.join(&f.rel)).is_ok_and(|m| m.len() == f.len))
        .map(|f| f.rel.clone())
        .collect();
    bad.sort();
    bad
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_resumes_and_checks() {
        let root = std::env::temp_dir().join(format!("cache-mover-copy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (a, b) = (root.join("a"), root.join("b"));
        fs::create_dir_all(a.join(r"x\y")).unwrap();
        fs::create_dir_all(a.join("empty")).unwrap();
        fs::write(a.join("one.bin"), vec![1u8; 5000]).unwrap();
        fs::write(a.join(r"x\y\two.bin"), vec![2u8; 300]).unwrap();
        let l = list(&a);
        assert_eq!(l.files.len(), 2);
        assert_eq!(l.bytes(), 5300);
        sync(&a, &b, &l).unwrap();
        assert!(differences(&b, &l).is_empty());
        assert!(b.join("empty").is_dir(), "empty folders come along");
        // A changed file is copied again; an unchanged one is left alone.
        fs::write(a.join("one.bin"), vec![3u8; 6000]).unwrap();
        let l2 = list(&a);
        assert_eq!(differences(&b, &l2), vec![PathBuf::from("one.bin")]);
        sync(&a, &b, &l2).unwrap();
        assert_eq!(fs::read(b.join("one.bin")).unwrap(), vec![3u8; 6000]);
        let _ = fs::remove_dir_all(&root);
    }
}
