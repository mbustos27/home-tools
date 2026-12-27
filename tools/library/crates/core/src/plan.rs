//! `library plan`: the shelf list laid against the manifest. It says what is already held, what is still to fetch, how big that is, and whether it fits. It describes; it never fetches.
use crate::manifest::Manifest;
use crate::rel;
use crate::shelf::{Item, Method, Shelves};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The destination file is already in the manifest.
    Have,
    /// Still to fetch.
    Todo,
    /// Cannot be planned yet; the reason is a short phrase.
    NeedsLook(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line<'a> {
    pub item: &'a Item,
    pub status: Status,
    /// For a folder item still to fetch: how many files under its destination the manifest already lists (a partly fetched mirror).
    pub listed_under: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan<'a> {
    pub lines: Vec<Line<'a>>,
    /// Estimated bytes still to fetch, counting only items whose size is known.
    pub todo_bytes: u64,
    pub todo: usize,
    /// Items still to fetch with no size estimate: not in `todo_bytes`, so the real total is larger.
    pub unknown_size: usize,
    pub have: usize,
    pub needs_look: usize,
}

/// Plans the items on the chosen shelves (all of them when `only` is empty), grouped by shelf in the order the list first names them.
pub fn plan<'a>(shelves: &'a Shelves, manifest: &Manifest, only: &[String]) -> Plan<'a> {
    let mut plan = Plan { lines: Vec::new(), todo_bytes: 0, todo: 0, unknown_size: 0, have: 0, needs_look: 0 };
    for item in shelves.items.iter().filter(|i| only.is_empty() || only.contains(&i.shelf)) {
        let mut listed_under = 0;
        let status = if item.method == Method::Manual || item.url.is_empty() {
            Status::NeedsLook(if item.url.is_empty() { "no address yet" } else { "terms or access to confirm" })
        } else if item.method == Method::Download && manifest.find(&item.dest).is_some() {
            Status::Have
        } else {
            if item.method != Method::Download {
                let prefix = format!("{}/", rel::key(&item.dest));
                listed_under = manifest.entries.iter().filter(|e| rel::key(&e.path).starts_with(&prefix)).count();
            }
            Status::Todo
        };
        match status {
            Status::Have => plan.have += 1,
            Status::NeedsLook(_) => plan.needs_look += 1,
            Status::Todo => {
                plan.todo += 1;
                match item.bytes {
                    Some(b) => plan.todo_bytes += b,
                    None => plan.unknown_size += 1,
                }
            }
        }
        plan.lines.push(Line { item, status, listed_under });
    }
    // Group by shelf, shelves in the order they first appear, items keeping the list's order within each.
    let mut order: Vec<&str> = Vec::new();
    for line in &plan.lines {
        if !order.contains(&line.item.shelf.as_str()) {
            order.push(&line.item.shelf);
        }
    }
    plan.lines.sort_by_key(|l| order.iter().position(|s| *s == l.item.shelf));
    plan
}

/// Whether the estimated fetch fits in the free space while leaving `keep_free` bytes untouched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Fits { spare: u64 },
    Short { missing: u64 },
}

pub fn fit(todo_bytes: u64, free: u64, keep_free: u64) -> Fit {
    let needed = todo_bytes.saturating_add(keep_free);
    if free >= needed { Fit::Fits { spare: free - needed } } else { Fit::Short { missing: needed - free } }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::basis::Basis;
    use crate::date::Date;
    use crate::manifest::Entry;

    fn item(id: &str, shelf: &str, method: Method, url: &str, bytes: Option<u64>, dest: &str) -> Item {
        Item {
            id: id.into(),
            shelf: shelf.into(),
            name: id.into(),
            method,
            url: url.into(),
            bytes,
            basis: Basis::CcBySa,
            note: String::new(),
            dest: dest.into(),
            sum: String::new(),
        }
    }

    fn held(path: &str) -> Entry {
        let day = Date::parse("2026-10-30").unwrap();
        Entry { path: path.into(), sha256: "0".repeat(64), bytes: 1, source: "x".into(), basis: Basis::CcBySa, note: String::new(), checked: day, added: day }
    }

    fn shelves() -> Shelves {
        Shelves {
            items: vec![
                item("have", "core", Method::Download, "https://x.org/a", Some(100), "zim/a.zim"),
                item("todo", "core", Method::Download, "https://x.org/b", Some(50), "zim/b.zim"),
                item("nosize", "core", Method::Download, "https://x.org/c", None, "zim/c.zim"),
                item("mirror", "novels", Method::Mirror, "https://x.org/m", None, "novels/m"),
                item("look", "novels", Method::Manual, "", None, "novels/l"),
                item("terms", "novels", Method::Manual, "https://x.org/t", Some(9), "novels/t"),
            ],
        }
    }

    fn manifest() -> Manifest {
        let mut m = Manifest::default();
        m.insert(held("Zim/A.zim")).unwrap();
        m.insert(held("novels/m/one.html")).unwrap();
        m.insert(held("novels/m/sub/two.html")).unwrap();
        m.insert(held("novels/mx/other.html")).unwrap();
        m
    }

    #[test]
    fn items_are_sorted_into_have_todo_and_needs_a_look() {
        let s = shelves();
        let p = plan(&s, &manifest(), &[]);
        let status: Vec<_> = p.lines.iter().map(|l| l.status).collect();
        assert_eq!(
            status,
            vec![Status::Have, Status::Todo, Status::Todo, Status::Todo, Status::NeedsLook("no address yet"), Status::NeedsLook("terms or access to confirm")]
        );
        assert_eq!((p.have, p.todo, p.needs_look, p.unknown_size), (1, 3, 2, 2));
    }

    #[test]
    fn only_items_still_to_fetch_with_a_known_size_are_counted() {
        let s = shelves();
        assert_eq!(plan(&s, &manifest(), &[]).todo_bytes, 50);
    }

    #[test]
    fn a_partly_fetched_mirror_counts_the_files_under_its_folder_and_not_a_sibling() {
        let s = shelves();
        let p = plan(&s, &manifest(), &[]);
        assert_eq!(p.lines[3].listed_under, 2);
    }

    #[test]
    fn a_shelf_filter_keeps_only_those_shelves_in_order() {
        let s = shelves();
        let p = plan(&s, &manifest(), &["novels".to_string()]);
        let ids: Vec<_> = p.lines.iter().map(|l| l.item.id.as_str()).collect();
        assert_eq!(ids, vec!["mirror", "look", "terms"]);
        assert!(plan(&s, &manifest(), &["nope".to_string()]).lines.is_empty());
    }

    #[test]
    fn lines_are_grouped_by_shelf_even_when_the_list_interleaves_them() {
        let s = Shelves {
            items: vec![
                item("c1", "core", Method::Download, "https://x.org/1", Some(1), "zim/1"),
                item("l1", "novels", Method::Download, "https://x.org/2", Some(1), "zim/2"),
                item("c2", "core", Method::Download, "https://x.org/3", Some(1), "zim/3"),
                item("l2", "novels", Method::Download, "https://x.org/4", Some(1), "zim/4"),
            ],
        };
        let ids: Vec<_> = plan(&s, &Manifest::default(), &[]).lines.iter().map(|l| l.item.id.as_str()).collect();
        assert_eq!(ids, vec!["c1", "c2", "l1", "l2"]);
    }

    #[test]
    fn a_have_is_judged_by_destination_ignoring_letter_case() {
        let s = shelves();
        assert_eq!(plan(&s, &manifest(), &[]).lines[0].status, Status::Have);
        assert_eq!(plan(&s, &Manifest::default(), &[]).lines[0].status, Status::Todo);
    }

    #[test]
    fn fit_keeps_the_reserve_and_never_overflows() {
        assert_eq!(fit(100, 300, 100), Fit::Fits { spare: 100 });
        assert_eq!(fit(100, 200, 100), Fit::Fits { spare: 0 });
        assert_eq!(fit(100, 199, 100), Fit::Short { missing: 1 });
        assert_eq!(fit(u64::MAX, 10, 10), Fit::Short { missing: u64::MAX - 10 });
    }
}
