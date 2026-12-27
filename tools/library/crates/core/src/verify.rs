//! What `library verify` decides, with the reading done elsewhere: `library_sys` hashes the files and lists the folder, this module turns what it saw into findings.
//! Any finding means "needs attention" (exit 1); no findings means the library is exactly what the manifest says, with every right settled.
use crate::manifest::{Entry, Manifest};
use crate::rel;
use std::collections::HashSet;

/// What was read from disk for one listed file. `sha256` is `None` on a quick run, which compares sizes only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub bytes: u64,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finding {
    /// Listed, not on disk.
    Missing { path: String },
    /// The file is a different size than the manifest says; no need to hash it to know it changed.
    SizeChanged { path: String, expected: u64, found: u64 },
    /// Same size, different hash: the bytes changed (corruption on a cold disk looks like this).
    Changed { path: String },
    /// Listed, but reading it failed.
    Unreadable { path: String, why: String },
    /// On disk, not in the manifest.
    Unlisted { path: String, bytes: u64 },
    /// Listed with basis `unknown`.
    RightsUnsettled { path: String },
}

impl Finding {
    pub fn path(&self) -> &str {
        match self {
            Finding::Missing { path }
            | Finding::SizeChanged { path, .. }
            | Finding::Changed { path }
            | Finding::Unreadable { path, .. }
            | Finding::Unlisted { path, .. }
            | Finding::RightsUnsettled { path } => path,
        }
    }

    /// The word printed first on the line; also the order findings are listed in (the worst first).
    pub fn kind(&self) -> &'static str {
        match self {
            Finding::Changed { .. } => "changed",
            Finding::SizeChanged { .. } => "size-changed",
            Finding::Missing { .. } => "missing",
            Finding::Unreadable { .. } => "unreadable",
            Finding::Unlisted { .. } => "unlisted",
            Finding::RightsUnsettled { .. } => "rights-unsettled",
        }
    }

    fn rank(&self) -> u8 {
        match self {
            Finding::Changed { .. } => 0,
            Finding::SizeChanged { .. } => 1,
            Finding::Missing { .. } => 2,
            Finding::Unreadable { .. } => 3,
            Finding::Unlisted { .. } => 4,
            Finding::RightsUnsettled { .. } => 5,
        }
    }
}

/// Judges one listed file. `None` is a clean pass. The size is checked first, since a different size is already a change and hashing a 49 GB file to say so would waste an hour.
pub fn judge(entry: &Entry, seen: Option<&Seen>) -> Option<Finding> {
    let path = entry.path.clone();
    let Some(seen) = seen else { return Some(Finding::Missing { path }) };
    if seen.bytes != entry.bytes {
        return Some(Finding::SizeChanged { path, expected: entry.bytes, found: seen.bytes });
    }
    match &seen.sha256 {
        Some(hash) if *hash != entry.sha256 => Some(Finding::Changed { path }),
        _ => None,
    }
}

/// Files found on disk that no row covers. `ignore` holds paths that belong to the tool itself (the manifest); the tool's working files (`rel::is_own_artifact`) are skipped by suffix.
pub fn unlisted(manifest: &Manifest, on_disk: &[(String, u64)], ignore: &[String]) -> Vec<Finding> {
    let listed: HashSet<String> = manifest.entries.iter().map(|e| rel::key(&e.path)).collect();
    let ignored: HashSet<String> = ignore.iter().map(|p| rel::key(p)).collect();
    on_disk
        .iter()
        .filter(|(path, _)| !listed.contains(&rel::key(path)) && !ignored.contains(&rel::key(path)) && !rel::is_own_artifact(path))
        .map(|(path, bytes)| Finding::Unlisted { path: path.clone(), bytes: *bytes })
        .collect()
}

/// Rows whose rights have not been settled.
pub fn rights(manifest: &Manifest) -> Vec<Finding> {
    manifest.entries.iter().filter(|e| !e.basis.is_settled()).map(|e| Finding::RightsUnsettled { path: e.path.clone() }).collect()
}

/// Worst first, then by path, so two runs over the same library print the same lines.
pub fn order(findings: &mut [Finding]) {
    findings.sort_by(|a, b| a.rank().cmp(&b.rank()).then_with(|| a.path().cmp(b.path())));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::basis::Basis;
    use crate::date::Date;

    fn entry(path: &str, bytes: u64, hash: &str, basis: Basis) -> Entry {
        let day = Date::parse("2026-10-30").unwrap();
        Entry { path: path.into(), sha256: hash.into(), bytes, source: "local".into(), basis, note: String::new(), checked: day, added: day }
    }

    fn seen(bytes: u64, hash: Option<&str>) -> Seen {
        Seen { bytes, sha256: hash.map(String::from) }
    }

    #[test]
    fn a_file_that_matches_passes() {
        let e = entry("a", 5, "h1", Basis::Cc0);
        assert_eq!(judge(&e, Some(&seen(5, Some("h1")))), None);
    }

    #[test]
    fn a_missing_file_is_missing() {
        assert_eq!(judge(&entry("a", 5, "h1", Basis::Cc0), None), Some(Finding::Missing { path: "a".into() }));
    }

    #[test]
    fn a_different_size_is_reported_as_size_even_if_a_hash_was_read() {
        let e = entry("a", 5, "h1", Basis::Cc0);
        assert_eq!(judge(&e, Some(&seen(6, Some("h2")))), Some(Finding::SizeChanged { path: "a".into(), expected: 5, found: 6 }));
    }

    #[test]
    fn the_same_size_with_another_hash_is_changed() {
        let e = entry("a", 5, "h1", Basis::Cc0);
        assert_eq!(judge(&e, Some(&seen(5, Some("h2")))), Some(Finding::Changed { path: "a".into() }));
    }

    #[test]
    fn a_quick_run_cannot_see_a_same_size_change() {
        let e = entry("a", 5, "h1", Basis::Cc0);
        assert_eq!(judge(&e, Some(&seen(5, None))), None);
    }

    #[test]
    fn unlisted_ignores_the_tools_own_files_and_letter_case() {
        let mut m = Manifest::default();
        m.insert(entry("Books/A.epub", 1, "h", Basis::Cc0)).unwrap();
        let disk = vec![("books/a.epub".to_string(), 1), ("manifest.csv".to_string(), 99), ("extra.pdf".to_string(), 7)];
        assert_eq!(unlisted(&m, &disk, &["Manifest.csv".to_string()]), vec![Finding::Unlisted { path: "extra.pdf".into(), bytes: 7 }]);
    }

    #[test]
    fn working_files_are_not_unlisted_but_a_bad_download_is() {
        let m = Manifest::default();
        let disk = vec![("zim/a.zim.library-part".to_string(), 5), ("zim/a.zim.library-bad".to_string(), 9), ("manifest.csv.library-lock".to_string(), 1)];
        assert_eq!(unlisted(&m, &disk, &[]), vec![Finding::Unlisted { path: "zim/a.zim.library-bad".into(), bytes: 9 }]);
    }

    #[test]
    fn only_unknown_rights_are_unsettled() {
        let mut m = Manifest::default();
        m.insert(entry("a", 1, "h", Basis::Unknown)).unwrap();
        m.insert(entry("b", 1, "h", Basis::PublicDomain)).unwrap();
        assert_eq!(rights(&m), vec![Finding::RightsUnsettled { path: "a".into() }]);
    }

    #[test]
    fn findings_come_worst_first_then_by_path() {
        let mut f = vec![
            Finding::RightsUnsettled { path: "a".into() },
            Finding::Missing { path: "z".into() },
            Finding::Changed { path: "m".into() },
            Finding::Missing { path: "b".into() },
            Finding::Unlisted { path: "c".into(), bytes: 1 },
        ];
        order(&mut f);
        let kinds: Vec<_> = f.iter().map(|x| (x.kind(), x.path())).collect();
        assert_eq!(kinds, vec![("changed", "m"), ("missing", "b"), ("missing", "z"), ("unlisted", "c"), ("rights-unsettled", "a")]);
    }
}
