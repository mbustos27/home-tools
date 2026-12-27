//! `library serve`: which ZIM files are safe to hand to `kiwix-serve`, and the command line that does it. The launcher only starts a local web server over files the manifest vouches for;
//! it never reads the content itself. A ZIM that is missing, a different size than recorded (a half-finished or changed file) or that is not in the manifest is not served.
use crate::manifest::Manifest;
use crate::rel;
use crate::summary::human_bytes;
use std::collections::HashMap;

/// Not 8080: other local servers often use that one.
pub const DEFAULT_PORT: u16 = 8776;
pub const ADDRESS: &str = "127.0.0.1";
/// Windows refuses a command line longer than 32,767 characters; stop well before it.
pub const MAX_COMMAND_CHARS: usize = 30_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Skip {
    NotOnDisk,
    SizeChanged { expected: u64, found: u64 },
}

impl Skip {
    pub fn describe(&self) -> String {
        match self {
            Skip::NotOnDisk => "listed in the manifest but not on disk".to_string(),
            Skip::SizeChanged { expected, found } => format!(
                "size is {} but the manifest says {}; it may be unfinished or changed (run `library verify`)",
                human_bytes(*found),
                human_bytes(*expected)
            ),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    /// Manifest paths to serve, in path order, with their sizes.
    pub serve: Vec<(String, u64)>,
    pub skipped: Vec<(String, Skip)>,
}

pub fn is_zim(path: &str) -> bool {
    path.to_lowercase().ends_with(".zim")
}

/// The ZIM rows of the manifest that are on disk at the recorded size. `on_disk` maps a case-folded manifest path to its size on disk; `only` keeps rows whose path contains one of the given
/// words (letter case ignored), or all when empty.
pub fn select(manifest: &Manifest, on_disk: &HashMap<String, u64>, only: &[String]) -> Selection {
    let mut selection = Selection::default();
    let words: Vec<String> = only.iter().map(|w| w.to_lowercase()).collect();
    let mut entries: Vec<_> = manifest.entries.iter().filter(|e| is_zim(&e.path)).collect();
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    for entry in entries {
        if !words.is_empty() && !words.iter().any(|w| rel::key(&entry.path).contains(w)) {
            continue;
        }
        match on_disk.get(&rel::key(&entry.path)) {
            None => selection.skipped.push((entry.path.clone(), Skip::NotOnDisk)),
            Some(found) if *found != entry.bytes => selection.skipped.push((entry.path.clone(), Skip::SizeChanged { expected: entry.bytes, found: *found })),
            Some(_) => selection.serve.push((entry.path.clone(), entry.bytes)),
        }
    }
    selection
}

/// The arguments for `kiwix-serve`: listen on this machine only, on `port`, then every ZIM path. `zim_paths` are full paths as the machine will read them.
/// The option spellings are the ones in kiwix-tools' own `docs/kiwix-serve.rst`: `--address=ADDR`, `--port=PORT`, then `PATH ...`.
pub fn args(port: u16, zim_paths: &[String]) -> Result<Vec<String>, String> {
    if port < 1024 {
        return Err(format!("port {port} is a privileged port; use 1024 or higher"));
    }
    if zim_paths.is_empty() {
        return Err("there is no ZIM file to serve".to_string());
    }
    let mut args = vec![format!("--address={ADDRESS}"), format!("--port={port}")];
    args.extend(zim_paths.iter().cloned());
    let chars: usize = args.iter().map(|a| a.len() + 3).sum();
    if chars > MAX_COMMAND_CHARS {
        return Err(format!("the command line would be {chars} characters, too long for Windows; serve fewer ZIMs with --only"));
    }
    Ok(args)
}

pub fn url(port: u16) -> String {
    format!("http://{ADDRESS}:{port}/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::basis::Basis;
    use crate::date::Date;
    use crate::manifest::Entry;

    fn entry(path: &str, bytes: u64) -> Entry {
        let day = Date::parse("2026-10-30").unwrap();
        Entry { path: path.into(), sha256: "0".repeat(64), bytes, source: "x".into(), basis: Basis::CcBySa, note: String::new(), checked: day, added: day }
    }

    fn manifest() -> Manifest {
        let mut m = Manifest::default();
        for (p, b) in [("zim/b.zim", 20), ("zim/a.zim", 10), ("zim/Gone.ZIM", 5), ("zim/grown.zim", 7), ("tools/kiwix.zip", 3), ("books/x.epub", 1)] {
            m.insert(entry(p, b)).unwrap();
        }
        m
    }

    fn disk() -> HashMap<String, u64> {
        [("zim/a.zim", 10), ("zim/b.zim", 20), ("zim/grown.zim", 9), ("tools/kiwix.zip", 3)].into_iter().map(|(p, b)| (p.to_string(), b)).collect()
    }

    #[test]
    fn only_zim_rows_at_their_recorded_size_are_served_in_path_order() {
        let s = select(&manifest(), &disk(), &[]);
        assert_eq!(s.serve, vec![("zim/a.zim".to_string(), 10), ("zim/b.zim".to_string(), 20)]);
    }

    #[test]
    fn a_missing_or_resized_zim_is_skipped_with_the_reason_and_non_zim_rows_are_ignored() {
        let s = select(&manifest(), &disk(), &[]);
        assert_eq!(s.skipped, vec![("zim/Gone.ZIM".to_string(), Skip::NotOnDisk), ("zim/grown.zim".to_string(), Skip::SizeChanged { expected: 7, found: 9 })]);
        assert!(s.skipped[1].1.describe().contains("library verify"));
    }

    #[test]
    fn a_file_on_disk_that_the_manifest_does_not_list_is_never_served() {
        let mut on_disk = disk();
        on_disk.insert("zim/unlisted.zim".to_string(), 99);
        assert!(select(&manifest(), &on_disk, &[]).serve.iter().all(|(p, _)| p != "zim/unlisted.zim"));
    }

    #[test]
    fn only_filters_by_a_word_in_the_path_ignoring_case() {
        let s = select(&manifest(), &disk(), &["B.ZIM".to_string()]);
        assert_eq!(s.serve, vec![("zim/b.zim".to_string(), 20)]);
        assert!(s.skipped.is_empty());
    }

    #[test]
    fn the_arguments_listen_on_this_machine_only_then_list_the_zims() {
        let a = args(8776, &["C:\\library\\zim\\a.zim".to_string(), "C:\\library\\zim\\b.zim".to_string()]).unwrap();
        assert_eq!(a, vec!["--address=127.0.0.1", "--port=8776", "C:\\library\\zim\\a.zim", "C:\\library\\zim\\b.zim"]);
    }

    #[test]
    fn a_privileged_port_nothing_to_serve_and_a_too_long_command_are_refused() {
        assert!(args(80, &["a".to_string()]).unwrap_err().contains("privileged"));
        assert!(args(8776, &[]).unwrap_err().contains("no ZIM"));
        let many: Vec<String> = (0..400).map(|i| format!("C:\\library\\zim\\{}-{i}.zim", "x".repeat(60))).collect();
        assert!(args(8776, &many).unwrap_err().contains("too long"));
    }

    #[test]
    fn the_address_is_never_a_public_one() {
        assert_eq!(ADDRESS, "127.0.0.1");
        assert_eq!(url(8776), "http://127.0.0.1:8776/");
    }

    #[test]
    fn is_zim_ignores_case_and_requires_the_extension() {
        assert!(is_zim("a/B.ZIM"));
        assert!(!is_zim("a/b.zim.library-part"));
        assert!(!is_zim("a/zim"));
    }
}
