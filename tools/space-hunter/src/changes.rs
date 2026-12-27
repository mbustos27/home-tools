//! What grew or shrank since the last saved read of the same drive or folder.

use crate::fmt::{gb, gb2};
use crate::scan::{visit, Node};
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write;
use std::path::Path;

/// Folder depth the saved history keeps (FileGraph's `history` table).
pub const DEPTH: u32 = 3;
/// How deep the comparison opens folders, counted from the scanned root.
pub const COMPARE_DEPTH: u32 = 8;
/// Most rows shown for growth, and again for shrinkage.
const SHOWN: usize = 10;

/// The last saved read: when it started (Unix seconds) and the size of each folder under the root
/// (FileGraph's `dirs` table: the latest saved size of each folder).
pub struct Previous {
    pub started: f64,
    pub bytes: HashMap<String, u64>,
}

impl Previous {
    /// Takes skipped folders out of the old read, and their size out of every folder above
    /// them, so a folder the config leaves out is never reported as gone or shrunk.
    pub fn leave_out(&mut self, skip: &[std::path::PathBuf]) {
        for s in skip {
            let tops: Vec<String> = self
                .bytes
                .keys()
                .filter(|k| crate::scan::key(Path::new(k.as_str())) == crate::scan::key(s))
                .cloned()
                .collect();
            for top in tops {
                let size = self.bytes.get(&top).copied().unwrap_or(0);
                self.bytes
                    .retain(|k, _| !crate::scan::is_skipped(Path::new(k.as_str()), std::slice::from_ref(s)));
                for a in Path::new(&top).ancestors().skip(1) {
                    if let Some(b) = self.bytes.get_mut(&a.display().to_string()) {
                        *b = b.saturating_sub(size);
                    }
                }
            }
        }
    }
}

pub struct Change {
    pub path: String,
    pub before: u64,
    pub after: u64,
    /// "new", "gone" or empty.
    pub note: &'static str,
}

impl Change {
    pub fn delta(&self) -> i64 {
        self.after as i64 - self.before as i64
    }
}

pub struct ChangeSet {
    pub since: u64,
    pub then_total: u64,
    pub now_total: u64,
    pub min_bytes: u64,
    /// Growth first (biggest first), then shrinkage (biggest first).
    pub rows: Vec<Change>,
}

/// Compares the current tree with the previous read, down to `COMPARE_DEPTH` folders below the
/// root. A folder is opened when its subfolders that changed by `min_bytes` or more carry 80% of
/// its change, so each row names the folder where the change happened and rows never overlap.
pub fn compare(root: &Node, prev: &Previous, min_bytes: u64) -> ChangeSet {
    let mut now: HashMap<String, u64> = HashMap::new();
    visit(root, &mut |d: &Node| {
        if d.depth <= COMPARE_DEPTH {
            now.insert(d.path.display().to_string(), d.total_bytes);
        }
    });
    let root_key = root.path.display().to_string();
    let root_parts = root.path.components().count();
    let in_reach = |k: &str| {
        let n = Path::new(k).components().count();
        n > root_parts && n - root_parts <= COMPARE_DEPTH as usize
    };
    let mut kids: HashMap<String, BTreeSet<String>> = HashMap::new();
    for k in now.keys().chain(prev.bytes.keys()).filter(|k| in_reach(k)) {
        if let Some(p) = Path::new(k).parent() {
            kids.entry(p.display().to_string()).or_default().insert(k.clone());
        }
    }
    let delta = |k: &str| now.get(k).copied().unwrap_or(0) as i64 - prev.bytes.get(k).copied().unwrap_or(0) as i64;
    let min = min_bytes.max(1) as i64;
    let mut rows = Vec::new();
    let mut stack: Vec<String> = kids.get(&root_key).map(|s| s.iter().cloned().collect()).unwrap_or_default();
    while let Some(k) = stack.pop() {
        let d = delta(&k);
        if d.abs() < min {
            continue;
        }
        let (before, after) = (prev.bytes.get(&k), now.get(&k));
        let note = match (before, after) {
            (None, _) => "new",
            (_, None) => "gone",
            _ => "",
        };
        // A folder that is new or gone as a whole is the row itself.
        if note.is_empty() {
            let big: Vec<(&String, i64)> = kids
                .get(&k)
                .map(|s| s.iter().map(|c| (c, delta(c))).filter(|(_, cd)| cd.abs() >= min).collect())
                .unwrap_or_default();
            let carried: i64 = big.iter().filter(|(_, cd)| cd.signum() == d.signum()).map(|(_, cd)| *cd).sum();
            if carried.abs() * 5 >= d.abs() * 4 {
                stack.extend(big.into_iter().map(|(c, _)| c.clone()));
                continue;
            }
        }
        rows.push(Change {
            before: before.copied().unwrap_or(0),
            after: after.copied().unwrap_or(0),
            note,
            path: k,
        });
    }
    let (mut grew, mut shrank): (Vec<Change>, Vec<Change>) = rows.into_iter().partition(|c| c.delta() > 0);
    grew.sort_by(|a, b| b.delta().cmp(&a.delta()).then_with(|| a.path.cmp(&b.path)));
    shrank.sort_by(|a, b| a.delta().cmp(&b.delta()).then_with(|| a.path.cmp(&b.path)));
    grew.truncate(SHOWN);
    shrank.truncate(SHOWN);
    grew.extend(shrank);
    ChangeSet {
        since: prev.started as u64,
        then_total: prev.bytes.get(&root_key).copied().unwrap_or(0),
        now_total: root.total_bytes,
        min_bytes,
        rows: grew,
    }
}

/// "+12.30" / "-4.00": signed GB, two decimals.
pub fn signed_gb(delta: i64) -> String {
    let s = gb2(delta.unsigned_abs());
    if delta < 0 {
        format!("-{s}")
    } else {
        format!("+{s}")
    }
}

/// "1 GB" or "250 MB": the smallest change listed.
pub fn min_label(min_bytes: u64) -> String {
    if min_bytes >= 1_073_741_824 && min_bytes.is_multiple_of(1_073_741_824) {
        format!("{} GB", min_bytes / 1_073_741_824)
    } else {
        format!("{} MB", min_bytes / 1_048_576)
    }
}

fn ago(since: u64, now: u64) -> String {
    match now.saturating_sub(since) / 86_400 {
        0 => "today".into(),
        1 => "1 day ago".into(),
        d => format!("{d} days ago"),
    }
}

/// The heading sentence: when the last read was and how the total moved.
pub fn summary(cs: &ChangeSet, now: u64) -> String {
    let d = cs.now_total as i64 - cs.then_total as i64;
    let amount = gb(d.unsigned_abs());
    let moved = match d.signum() {
        _ if amount == "0.0" => "under 0.1 GB of change".into(),
        1 => format!("{amount} GB more"),
        _ => format!("{amount} GB less"),
    };
    format!(
        "Since the last read on {} ({}): {} GB then, {} GB now, {moved}.",
        crate::fmt::local_stamp_at(cs.since),
        ago(cs.since, now),
        gb(cs.then_total),
        gb(cs.now_total)
    )
}

pub fn text(cs: &ChangeSet, now: u64) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "{}", summary(cs, now));
    if cs.rows.is_empty() {
        let _ = writeln!(o, "No folder grew or shrank by {} or more.", min_label(cs.min_bytes));
        return o;
    }
    let _ = writeln!(o, "{:>9}  {:>8}  {:>8}  Folder", "Change GB", "Then", "Now");
    for c in &cs.rows {
        let note = if c.note.is_empty() {
            String::new()
        } else {
            format!("  ({})", c.note)
        };
        let _ = writeln!(
            o,
            "{:>9}  {:>8}  {:>8}  {}{note}",
            signed_gb(c.delta()),
            gb2(c.before),
            gb2(c.after),
            c.path
        );
    }
    let _ = writeln!(o, "Folders that changed by {} or more.", min_label(cs.min_bytes));
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const G: u64 = 1_073_741_824;

    fn node(path: &str, depth: u32, total: u64, children: Vec<Node>) -> Node {
        Node {
            path: PathBuf::from(path),
            name: Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            depth,
            total_bytes: total,
            children,
            ..Node::default()
        }
    }

    fn prev(rows: &[(&str, u64)]) -> Previous {
        Previous {
            started: 0.0,
            bytes: rows.iter().map(|(p, b)| (p.to_string(), *b)).collect(),
        }
    }

    #[test]
    fn names_the_folder_that_changed_not_its_parents() {
        // X:\a grew 10 GB, all of it in X:\a\b\c. X:\old was removed. X:\same did not change.
        let root = node(
            r"X:\",
            0,
            30 * G,
            vec![
                node(
                    r"X:\a",
                    1,
                    25 * G,
                    vec![node(r"X:\a\b", 2, 20 * G, vec![node(r"X:\a\b\c", 3, 12 * G, vec![])])],
                ),
                node(r"X:\same", 1, 5 * G, vec![]),
            ],
        );
        let p = prev(&[
            (r"X:\", 28 * G),
            (r"X:\a", 15 * G),
            (r"X:\a\b", 10 * G),
            (r"X:\a\b\c", 2 * G),
            (r"X:\same", 5 * G),
            (r"X:\old", 8 * G),
        ]);
        let cs = compare(&root, &p, G);
        let got: Vec<(&str, i64)> = cs.rows.iter().map(|c| (c.path.as_str(), c.delta() / G as i64)).collect();
        assert_eq!(got, vec![(r"X:\a\b\c", 10), (r"X:\old", -8)]);
        assert_eq!((cs.then_total, cs.now_total), (28 * G, 30 * G));
        let t = text(&cs, 0);
        assert!(t.contains("+10.00") && t.contains(r"X:\old  (gone)"), "{t}");
    }

    #[test]
    fn change_spread_over_big_subfolders_opens_and_small_ones_stay_on_the_parent() {
        // X:\p grew in two 5 GB subfolders: both are rows. X:\q grew 3 GB in its own files and
        // a 0.5 GB subfolder: X:\q is the row. A 0.5 GB change on its own is under the bar.
        let root = node(
            r"X:\",
            0,
            0,
            vec![
                node(
                    r"X:\p",
                    1,
                    10 * G,
                    vec![node(r"X:\p\x", 2, 5 * G, vec![]), node(r"X:\p\y", 2, 5 * G, vec![])],
                ),
                node(r"X:\q", 1, 3 * G, vec![node(r"X:\q\z", 2, G / 2, vec![])]),
                node(r"X:\tiny", 1, G / 2, vec![]),
            ],
        );
        let empty = [(r"X:\p", 0), (r"X:\p\x", 0), (r"X:\p\y", 0), (r"X:\q", 0)];
        let cs = compare(&root, &prev(&empty), G);
        let got: Vec<&str> = cs.rows.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(got, vec![r"X:\p\x", r"X:\p\y", r"X:\q"]);
        // A folder that did not exist before is one row, however its space is spread inside.
        let cs = compare(&root, &prev(&[]), G);
        let got: Vec<&str> = cs.rows.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(got, vec![r"X:\p", r"X:\q"]);
        assert!(text(&cs, 0).contains(r"X:\p  (new)"));
    }

    #[test]
    fn folders_past_the_depth_limit_are_not_counted_as_gone() {
        // A chain 9 folders deep shrank from 4 GB to 2 GB, all in the 9th. The comparison stops at
        // the 8th, so the 8th is the row, not a 4 GB "gone" for the 9th.
        let paths: Vec<String> = (1..=9)
            .map(|n| format!(r"X:\{}", (1..=n).map(|i| i.to_string()).collect::<Vec<_>>().join(r"\")))
            .collect();
        let mut chain = node(&paths[8], 9, 2 * G, vec![]);
        for (i, p) in paths.iter().enumerate().take(8).rev() {
            chain = node(p, i as u32 + 1, 2 * G, vec![chain]);
        }
        let root = node(r"X:\", 0, 2 * G, vec![chain]);
        let before: Vec<(&str, u64)> = paths.iter().map(|p| (p.as_str(), 4 * G)).collect();
        let cs = compare(&root, &prev(&before), G);
        let got: Vec<(&str, i64)> = cs.rows.iter().map(|c| (c.path.as_str(), c.delta() / G as i64)).collect();
        assert_eq!(got, vec![(paths[7].as_str(), -2)]);
    }

    #[test]
    fn a_skipped_folder_leaves_the_old_read_and_its_parents_shrink() {
        let mut prev = Previous {
            started: 0.0,
            bytes: [
                (r"X:\", 30),
                (r"X:\games", 25),
                (r"X:\games\Big", 20),
                (r"X:\games\Big\data", 19),
                (r"X:\games\Bigger", 5),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v * G))
            .collect(),
        };
        prev.leave_out(&[PathBuf::from(r"x:\GAMES\big")]);
        let mut left: Vec<(&str, u64)> = prev.bytes.iter().map(|(k, v)| (k.as_str(), v / G)).collect();
        left.sort();
        assert_eq!(left, vec![(r"X:\", 10), (r"X:\games", 5), (r"X:\games\Bigger", 5)]);
    }

    #[test]
    fn no_rows_says_so() {
        let root = node(r"X:\", 0, G, vec![node(r"X:\a", 1, G, vec![])]);
        let cs = compare(&root, &prev(&[(r"X:\", G), (r"X:\a", G)]), G);
        let t = text(&cs, 3 * 86_400);
        assert!(t.contains("3 days ago") && t.contains("under 0.1 GB of change"), "{t}");
        assert!(t.contains("No folder grew or shrank by 1 GB or more."), "{t}");
    }
}
