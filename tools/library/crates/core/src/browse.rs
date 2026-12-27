//! How a window narrows and orders the list of rows. The same rules as `crates/ui/assets/logic.js` (`sortRows`, `reconcile`), written once more for the native app; each side has its own tests.
use crate::view::{Facets, Filter, Row, View, facets, select};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    /// The shelf buttons' order, then the shelf list's own order, then by name.
    #[default]
    Shelf,
    Size,
    Name,
    /// Newest first; a row with no date comes last.
    Added,
    /// Rows with something to look at first, larger first within each group.
    Flagged,
}

impl Sort {
    pub const ALL: [Sort; 5] = [Sort::Shelf, Sort::Size, Sort::Name, Sort::Added, Sort::Flagged];

    pub fn label(self) -> &'static str {
        match self {
            Sort::Shelf => "Shelf order",
            Sort::Size => "Largest first",
            Sort::Name => "Name",
            Sort::Added => "Added, newest first",
            Sort::Flagged => "Flagged first",
        }
    }
}

/// What the person has asked to see. An empty text means "any".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Narrow {
    pub query: String,
    pub shelf: String,
    /// A `State::key`.
    pub state: String,
    /// A basis spelling or "none".
    pub basis: String,
}

impl Narrow {
    pub fn is_empty(&self) -> bool {
        self.query.trim().is_empty() && self.shelf.is_empty() && self.state.is_empty() && self.basis.is_empty()
    }

    pub fn clear(&mut self) {
        *self = Narrow::default();
    }
}

fn needs_look(row: &Row) -> bool {
    row.needs_look()
}

/// Indices into `view.rows` for the rows that pass `narrow`, in the order `sort` asks for. `shelf_order` is the shelf buttons' order (a shelf not in it comes last).
pub fn visible(view: &View, narrow: &Narrow, sort: Sort, shelf_order: &[String]) -> Vec<usize> {
    let filter = Filter { query: &narrow.query, shelf: &narrow.shelf, state: &narrow.state, basis: &narrow.basis };
    let mut picked = select(&view.rows, &filter);
    let rows = &view.rows;
    let by_name = |a: &Row, b: &Row| a.name.to_lowercase().cmp(&b.name.to_lowercase());
    let place = |r: &Row| shelf_order.iter().position(|s| *s == r.shelf).unwrap_or(usize::MAX);
    let rank = |r: &Row| r.rank.unwrap_or(usize::MAX);
    picked.sort_by(|&a, &b| {
        let (a, b) = (&rows[a], &rows[b]);
        match sort {
            Sort::Shelf => place(a).cmp(&place(b)).then(rank(a).cmp(&rank(b))).then_with(|| by_name(a, b)),
            Sort::Size => b.bytes.cmp(&a.bytes),
            Sort::Name => by_name(a, b),
            Sort::Added => b.added.cmp(&a.added).then_with(|| by_name(a, b)),
            Sort::Flagged => needs_look(b).cmp(&needs_look(a)).then(b.bytes.cmp(&a.bytes)),
        }
    });
    picked
}

/// The shelf buttons' order for a view.
pub fn shelf_order(view: &View) -> Vec<String> {
    facets(view).shelf.into_iter().map(|f| f.value).collect()
}

/// A filter the library does not offer (a stale choice, or a value whose rows are gone) is dropped, or respelled the way the library spells it, so the controls and the list never disagree.
/// True when something changed.
pub fn reconcile(narrow: &mut Narrow, facets: &Facets) -> bool {
    let mut changed = false;
    for (value, list) in [(&mut narrow.shelf, &facets.shelf), (&mut narrow.state, &facets.state), (&mut narrow.basis, &facets.basis)] {
        if value.is_empty() || list.iter().any(|f| f.value == *value) {
            continue;
        }
        *value = list.iter().find(|f| f.value.eq_ignore_ascii_case(value)).map(|f| f.value.clone()).unwrap_or_default();
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::basis::Basis;
    use crate::date::Date;
    use crate::manifest::{Entry, Manifest};
    use crate::view::build;

    fn entry(path: &str, bytes: u64, basis: Basis, day: &str) -> Entry {
        let d = Date::parse(day).unwrap();
        Entry { path: path.into(), sha256: "0".repeat(64), bytes, source: "s".into(), basis, note: String::new(), checked: d, added: d }
    }

    /// Five rows: Zeta (books, held), alpha (zim, held), Beta (zim, missing, unknown rights), Delta (zim, held, unknown rights) and a stray file nobody listed.
    fn view() -> View {
        let mut m = Manifest::default();
        m.insert(entry("books/zeta.epub", 5, Basis::Cc0, "2026-10-01")).unwrap();
        m.insert(entry("zim/alpha.zim", 50, Basis::CcBySa, "2026-10-03")).unwrap();
        m.insert(entry("zim/beta.zim", 10, Basis::Unknown, "2026-10-02")).unwrap();
        m.insert(entry("zim/delta.zim", 7, Basis::Unknown, "2026-10-03")).unwrap();
        let disk: Vec<(String, u64)> = vec![("books/zeta.epub".into(), 5), ("zim/alpha.zim".into(), 50), ("zim/delta.zim".into(), 7), ("stray.txt".into(), 99)];
        build(&m, &disk, &[], None)
    }

    fn names(v: &View, idx: &[usize]) -> Vec<String> {
        idx.iter().map(|&i| v.rows[i].path.clone()).collect()
    }

    #[test]
    fn rows_are_ordered_by_each_sort() {
        let v = view();
        let order = shelf_order(&v);
        let all = Narrow::default();
        assert_eq!(names(&v, &visible(&v, &all, Sort::Size, &order)), vec!["stray.txt", "zim/alpha.zim", "zim/beta.zim", "zim/delta.zim", "books/zeta.epub"]);
        assert_eq!(names(&v, &visible(&v, &all, Sort::Name, &order)), vec!["zim/alpha.zim", "zim/beta.zim", "zim/delta.zim", "stray.txt", "books/zeta.epub"]);
        // newest first, the unlisted file (no date) last, ties by name
        assert_eq!(names(&v, &visible(&v, &all, Sort::Added, &order)), vec!["zim/alpha.zim", "zim/delta.zim", "zim/beta.zim", "books/zeta.epub", "stray.txt"]);
        // flagged first: missing, unknown rights, unlisted; larger first within the flagged
        assert_eq!(
            names(&v, &visible(&v, &all, Sort::Flagged, &order)),
            vec!["stray.txt", "zim/beta.zim", "zim/delta.zim", "zim/alpha.zim", "books/zeta.epub"]
        );
    }

    #[test]
    fn shelf_order_follows_the_buttons_and_puts_an_unknown_shelf_last() {
        let v = view();
        let all = Narrow::default();
        let order = vec!["zim".to_string(), "books".to_string()];
        let got = names(&v, &visible(&v, &all, Sort::Shelf, &order));
        assert_eq!(got.first().map(String::as_str), Some("zim/alpha.zim"));
        assert_eq!(got.last().map(String::as_str), Some("stray.txt"), "the (top) shelf has no button: last, not first");
        assert_eq!(visible(&v, &all, Sort::Shelf, &order), visible(&v, &all, Sort::Shelf, &order), "stable");
    }

    #[test]
    fn narrowing_combines_the_search_and_each_filter() {
        let v = view();
        let order = shelf_order(&v);
        let n = |q: &str, shelf: &str, state: &str, basis: &str| Narrow { query: q.into(), shelf: shelf.into(), state: state.into(), basis: basis.into() };
        assert_eq!(names(&v, &visible(&v, &n("", "zim", "", ""), Sort::Name, &order)), vec!["zim/alpha.zim", "zim/beta.zim", "zim/delta.zim"]);
        assert_eq!(names(&v, &visible(&v, &n("", "", "missing", ""), Sort::Name, &order)), vec!["zim/beta.zim"]);
        assert_eq!(names(&v, &visible(&v, &n("", "", "", "unknown"), Sort::Name, &order)), vec!["zim/beta.zim", "zim/delta.zim"]);
        assert_eq!(names(&v, &visible(&v, &n("delta", "zim", "held", "unknown"), Sort::Name, &order)), vec!["zim/delta.zim"]);
        assert!(visible(&v, &n("nothing like this", "", "", ""), Sort::Name, &order).is_empty());
        assert!(n("  ", "", "", "").is_empty() && !n("x", "", "", "").is_empty());
    }

    #[test]
    fn a_filter_the_library_does_not_offer_is_dropped_or_respelled() {
        let v = view();
        let f = facets(&v);
        let mut n = Narrow { query: "keep".into(), shelf: "ZIM".into(), state: "Missing".into(), basis: "Bogus".into() };
        assert!(reconcile(&mut n, &f));
        assert_eq!((n.shelf.as_str(), n.state.as_str(), n.basis.as_str(), n.query.as_str()), ("zim", "missing", "", "keep"));
        assert!(!reconcile(&mut n, &f), "nothing more to repair");
        let mut gone = Narrow { shelf: "no-such-shelf".into(), state: "changed".into(), ..Narrow::default() };
        assert!(reconcile(&mut gone, &f));
        assert_eq!((gone.shelf.as_str(), gone.state.as_str()), ("", ""), "a choice whose rows are gone is cleared");
        let mut empty = Narrow::default();
        assert!(!reconcile(&mut empty, &f));
    }

    #[test]
    fn clear_empties_everything() {
        let mut n = Narrow { query: "a".into(), shelf: "b".into(), state: "c".into(), basis: "d".into() };
        n.clear();
        assert!(n.is_empty());
    }

    #[test]
    fn ties_in_the_newest_first_order_are_broken_by_name_whichever_way_the_rows_arrive() {
        // the folders are in the opposite order to the names, so path order cannot stand in for the tie-break
        let paths = ["x/b.txt", "y/a.txt", "z/c.txt", "w/d.txt"];
        let mut m = Manifest::default();
        for p in paths {
            m.insert(entry(p, 1, Basis::Cc0, "2026-10-03")).unwrap();
        }
        let disk: Vec<(String, u64)> = paths.iter().map(|p| (p.to_string(), 1)).collect();
        let v = build(&m, &disk, &[], None);
        assert_eq!(names(&v, &visible(&v, &Narrow::default(), Sort::Added, &[])), vec!["y/a.txt", "x/b.txt", "z/c.txt", "w/d.txt"]);
    }

    #[test]
    fn name_order_ignores_letter_case() {
        let mut m = Manifest::default();
        for p in ["Beta.txt", "alpha.txt", "Gamma.txt", "delta.txt"] {
            m.insert(entry(p, 1, Basis::Cc0, "2026-10-03")).unwrap();
        }
        let disk: Vec<(String, u64)> = ["Beta.txt", "alpha.txt", "Gamma.txt", "delta.txt"].iter().map(|p| (p.to_string(), 1)).collect();
        let v = build(&m, &disk, &[], None);
        assert_eq!(names(&v, &visible(&v, &Narrow::default(), Sort::Name, &[])), vec!["alpha.txt", "Beta.txt", "delta.txt", "Gamma.txt"]);
    }

    #[test]
    fn shelf_order_follows_the_shelf_lists_own_order_within_a_shelf() {
        use crate::shelf::{Item, Method, Shelves};
        let item = |id: &str, dest: &str| Item {
            id: id.into(),
            shelf: "core".into(),
            name: id.to_string(),
            method: Method::Download,
            url: "https://example.org/x".into(),
            bytes: Some(1),
            basis: Basis::Cc0,
            note: String::new(),
            dest: dest.into(),
            sum: String::new(),
        };
        // listed z first, a second: the list's order wins over the alphabet
        let shelves = Shelves { items: vec![item("zed", "zim/z.zim"), item("ay", "zim/a.zim")] };
        let mut m = Manifest::default();
        for p in ["zim/a.zim", "zim/z.zim"] {
            m.insert(entry(p, 1, Basis::Cc0, "2026-10-03")).unwrap();
        }
        let disk: Vec<(String, u64)> = vec![("zim/a.zim".into(), 1), ("zim/z.zim".into(), 1)];
        let v = build(&m, &disk, &[], Some(&shelves));
        assert_eq!(names(&v, &visible(&v, &Narrow::default(), Sort::Shelf, &shelf_order(&v))), vec!["zim/z.zim", "zim/a.zim"]);
    }
}
