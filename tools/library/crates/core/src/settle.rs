//! `library settle`: giving a row whose rights were left `unknown` its real basis, with the reason. Only the basis, the note and the checked date of a row change; the path, hash, size and source never do.
//! A row that already has a basis is left alone unless the caller says it means to change it, so one settled decision cannot be quietly overwritten by the next.
use crate::basis::Basis;
use crate::date::Date;
use crate::manifest::Manifest;
use crate::rel;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Indices into `Manifest::entries` that will change.
    pub change: Vec<usize>,
    /// Matched, but already settled and not asked to change: the path and its current basis.
    pub skipped: Vec<(String, Basis)>,
    /// Targets that matched no row at all. Any of these means nothing should be applied.
    pub unmatched: Vec<String>,
}

/// A target as the manifest spells it: `/`-separated, no trailing slash, case folded. `.` (or an empty target) is the whole library.
pub fn target_key(target: &str) -> Result<String, &'static str> {
    let t = target.replace('\\', "/");
    let t = t.trim_end_matches('/');
    if t.is_empty() || t == "." {
        return Ok(String::new());
    }
    rel::normalize(t).map(|p| rel::key(&p))
}

/// Which rows a list of targets reaches. A target is a file path or a folder: a folder reaches every row below it.
pub fn plan(manifest: &Manifest, targets: &[String], change_settled: bool) -> Result<Plan, String> {
    let mut plan = Plan::default();
    let mut reached = vec![false; manifest.entries.len()];
    for target in targets {
        let key = target_key(target).map_err(|why| format!("{target}: {why}"))?;
        let prefix = format!("{key}/");
        let mut matched = false;
        for (i, entry) in manifest.entries.iter().enumerate() {
            let entry_key = rel::key(&entry.path);
            if key.is_empty() || entry_key == key || entry_key.starts_with(&prefix) {
                matched = true;
                reached[i] = true;
            }
        }
        if !matched {
            plan.unmatched.push(target.clone());
        }
    }
    for (i, entry) in manifest.entries.iter().enumerate() {
        if !reached[i] {
            continue;
        }
        if entry.basis.is_settled() && !change_settled {
            plan.skipped.push((entry.path.clone(), entry.basis));
        } else {
            plan.change.push(i);
        }
    }
    Ok(plan)
}

/// Writes the decision onto the planned rows. The reason is appended to the row's note, dated, so what the shelf list said about the item stays beside what was decided about its rights.
pub fn apply(manifest: &mut Manifest, plan: &Plan, basis: Basis, reason: &str, today: Date) {
    for &i in &plan.change {
        let entry = &mut manifest.entries[i];
        let line = format!("settled {today} as {basis}: {}", reason.trim());
        entry.note = if entry.note.trim().is_empty() { line } else { format!("{}; {line}", entry.note.trim()) };
        entry.basis = basis;
        entry.checked = today;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Entry;

    fn entry(path: &str, basis: Basis, note: &str) -> Entry {
        let old = Date::parse("2026-01-01").unwrap();
        Entry { path: path.into(), sha256: "0".repeat(64), bytes: 7, source: "https://x.org/a".into(), basis, note: note.into(), checked: old, added: old }
    }

    fn manifest() -> Manifest {
        let mut m = Manifest::default();
        m.insert(entry("tools/kiwix.zip", Basis::Unknown, "software, GPL")).unwrap();
        m.insert(entry("zim/a.zim", Basis::Unknown, "")).unwrap();
        m.insert(entry("zim/b.zim", Basis::CcBySa, "wiki")).unwrap();
        m.insert(entry("zim2/c.zim", Basis::Unknown, "")).unwrap();
        m
    }

    fn t(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_file_target_reaches_that_row_only() {
        let m = manifest();
        let p = plan(&m, &t(&["tools/kiwix.zip"]), false).unwrap();
        assert_eq!((p.change, p.skipped.len(), p.unmatched.len()), (vec![0], 0, 0));
    }

    #[test]
    fn a_folder_target_reaches_the_rows_below_it_and_not_a_sibling_with_the_same_prefix() {
        let m = manifest();
        let p = plan(&m, &t(&["zim"]), false).unwrap();
        assert_eq!(p.change, vec![1], "zim/a.zim is unknown; zim/b.zim is already settled; zim2/c.zim is not under zim");
        assert_eq!(p.skipped, vec![("zim/b.zim".to_string(), Basis::CcBySa)]);
    }

    #[test]
    fn dot_and_a_trailing_slash_and_backslashes_and_letter_case_all_work() {
        let m = manifest();
        assert_eq!(plan(&m, &t(&["."]), false).unwrap().change, vec![0, 1, 3]);
        assert_eq!(plan(&m, &t(&["zim/"]), false).unwrap().change, vec![1]);
        assert_eq!(plan(&m, &t(&[r"ZIM\A.zim"]), false).unwrap().change, vec![1]);
    }

    #[test]
    fn a_target_that_matches_nothing_is_reported() {
        let m = manifest();
        let p = plan(&m, &t(&["zim/a.zim", "nope"]), false).unwrap();
        assert_eq!(p.unmatched, vec!["nope".to_string()]);
    }

    #[test]
    fn a_target_that_could_escape_the_root_is_an_error() {
        let m = manifest();
        assert!(plan(&m, &t(&["../x"]), false).is_err());
        assert!(plan(&m, &t(&["C:/x"]), false).is_err());
    }

    #[test]
    fn settled_rows_are_skipped_unless_the_caller_means_to_change_them() {
        let m = manifest();
        assert!(plan(&m, &t(&["zim/b.zim"]), false).unwrap().change.is_empty());
        assert_eq!(plan(&m, &t(&["zim/b.zim"]), true).unwrap().change, vec![2]);
    }

    #[test]
    fn a_row_reached_by_two_targets_changes_once() {
        let m = manifest();
        assert_eq!(plan(&m, &t(&["zim", "zim/a.zim", "."]), false).unwrap().change, vec![0, 1, 3]);
    }

    #[test]
    fn applying_changes_only_basis_note_and_checked() {
        let mut m = manifest();
        let before = m.entries.clone();
        let p = plan(&m, &t(&["tools/kiwix.zip", "zim/a.zim"]), false).unwrap();
        let today = Date::parse("2026-10-30").unwrap();
        apply(&mut m, &p, Basis::Software, "GPLv3+ per the Kiwix site", today);
        for i in [0, 1] {
            let (b, a) = (&before[i], &m.entries[i]);
            assert_eq!((&a.path, &a.sha256, a.bytes, &a.source, a.added), (&b.path, &b.sha256, b.bytes, &b.source, b.added));
            assert_eq!((a.basis, a.checked), (Basis::Software, today));
        }
        assert_eq!(m.entries[0].note, "software, GPL; settled 2026-10-30 as software: GPLv3+ per the Kiwix site");
        assert_eq!(m.entries[1].note, "settled 2026-10-30 as software: GPLv3+ per the Kiwix site");
        assert_eq!(m.entries[2], before[2]);
        assert_eq!(m.entries[3], before[3]);
    }
}
