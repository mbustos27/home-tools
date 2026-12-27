//! The window's picture of the library: every row of the manifest with its state on disk, grouped by shelf, plus what the shelf list still lacks. Pure: the caller hands in what the disk shows.
//! A size check only. The window never re-reads a file's bytes (that is `library verify`), so a row it calls held means "listed, present, same size", not "proved intact".
use crate::basis::Basis;
use crate::date::Date;
use crate::manifest::Manifest;
use crate::plan::{self, Status};
use crate::rel;
use crate::shelf::{Method, Shelves};
use crate::titles::Titles;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Listed, on disk, same size as recorded.
    Held,
    /// Listed but not on disk.
    Missing,
    /// Listed and on disk at another size: unfinished or changed.
    SizeChanged { found: u64 },
    /// Listed, but it lies under a folder the walk could not read: nothing can be said about it, so it is neither held nor missing.
    Unchecked,
    /// On disk but not in the manifest.
    Unlisted,
}

impl State {
    /// The words a person types to find rows in this state.
    pub fn label(self) -> &'static str {
        match self {
            State::Held => "held",
            State::Missing => "missing",
            State::SizeChanged { .. } => "size changed",
            State::Unchecked => "could not be checked",
            State::Unlisted => "not listed",
        }
    }

    /// The one-word spelling the window's answers and filters use.
    pub fn key(self) -> &'static str {
        match self {
            State::Held => "held",
            State::Missing => "missing",
            State::SizeChanged { .. } => "changed",
            State::Unchecked => "unchecked",
            State::Unlisted => "unlisted",
        }
    }

    /// Every state's key, in the order the window lists them.
    pub const KEYS: [&'static str; 5] = ["held", "missing", "changed", "unchecked", "unlisted"];
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub path: String,
    pub name: String,
    pub shelf: String,
    /// The shelf's reader-facing title when a titles file names it, else empty (the search matches it too).
    pub shelf_title: String,
    /// Where the shelf list names this item (0 is first); `None` when the list does not name it.
    pub rank: Option<usize>,
    /// The recorded size; for an unlisted file, its size on disk.
    pub bytes: u64,
    /// `None` for an unlisted file: nothing has been asserted about it.
    pub basis: Option<Basis>,
    pub source: String,
    pub note: String,
    pub state: State,
    pub zim: bool,
    /// What the manifest recorded; `None` for an unlisted file.
    pub checked: Option<Date>,
    pub added: Option<Date>,
    pub sha256: Option<String>,
}

impl Row {
    /// Something about this row a person should look at.
    pub fn needs_look(&self) -> bool {
        self.state != State::Held || self.basis.is_none_or(|b| !b.is_settled())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShelfTotal {
    pub shelf: String,
    pub items: usize,
    pub bytes: u64,
}

/// One shelf-list item the library does not hold yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Todo {
    pub id: String,
    pub shelf: String,
    pub name: String,
    pub method: Method,
    pub bytes: Option<u64>,
    /// Set when the item cannot be fetched without a person looking first.
    pub why: Option<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    pub rows: Vec<Row>,
    pub shelves: Vec<ShelfTotal>,
    pub todo: Vec<Todo>,
    pub todo_bytes: u64,
    /// Items still to fetch with no size estimate, so `todo_bytes` is a floor.
    pub todo_unknown_size: usize,
    pub held_bytes: u64,
    pub unsettled: usize,
    pub missing: usize,
    pub changed: usize,
    /// Listed rows under folders that could not be read.
    pub unchecked: usize,
    pub unlisted: usize,
}

impl View {
    /// Gives every row the reader-facing title of its shelf, where the titles file has one.
    pub fn apply_titles(&mut self, titles: &Titles) {
        for row in &mut self.rows {
            row.shelf_title = titles.get(&row.shelf).map(|t| t.title.clone()).unwrap_or_default();
        }
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Whether `path` is `folder` or lies under it (case ignored).
fn under(path: &str, folder: &str) -> bool {
    let (path, folder) = (rel::key(path), rel::key(folder));
    path == folder || path.starts_with(&format!("{folder}/"))
}

/// `on_disk` is every file the disk shows, as manifest-style paths with sizes; it must not contain the tool's own working files. `unreadable` are the folders (or files) the walk could not read: a
/// listed row under one of them is `Unchecked`, never `Missing`, because "not there" was not established. Rows are in path order; shelves in the shelf list's order (then any other, alphabetically),
/// or by top folder when there is no shelf list. A shelf's count and size cover every row it shows: held and changed rows by their recorded size, unlisted files by their size on disk.
pub fn build(manifest: &Manifest, on_disk: &[(String, u64)], unreadable: &[String], shelves: Option<&Shelves>) -> View {
    let mut view = View::default();
    let sizes: HashMap<String, u64> = on_disk.iter().map(|(p, b)| (rel::key(p), *b)).collect();
    let items = shelves.map(|s| s.items.as_slice()).unwrap_or(&[]);
    // which shelf-list item a path belongs to (its place in the list): the file itself, or a folder item above it
    // an item naming exactly this file wins; otherwise the folder item that is nearest (longest destination), not whichever comes first in the list
    let owner = |path: &str| {
        let key = rel::key(path);
        items.iter().position(|i| rel::key(&i.dest) == key).or_else(|| {
            items
                .iter()
                .enumerate()
                .filter(|(_, i)| i.method != Method::Download && key.starts_with(&format!("{}/", rel::key(&i.dest))))
                .max_by_key(|(_, i)| i.dest.len())
                .map(|(n, _)| n)
        })
    };
    let place = |path: &str| -> (String, String, Option<usize>) {
        match (owner(path), shelves.is_some()) {
            (Some(n), _) => (items[n].name.clone(), items[n].shelf.clone(), Some(n)),
            (None, true) => (file_name(path).to_string(), "other".to_string(), None),
            (None, false) => (file_name(path).to_string(), path.split_once('/').map_or("(top)", |(top, _)| top).to_string(), None),
        }
    };
    for entry in &manifest.entries {
        let (name, shelf, rank) = place(&entry.path);
        let state = match sizes.get(&rel::key(&entry.path)) {
            None if unreadable.iter().any(|f| under(&entry.path, f)) => State::Unchecked,
            None => State::Missing,
            Some(found) if *found != entry.bytes => State::SizeChanged { found: *found },
            Some(_) => State::Held,
        };
        view.rows.push(Row {
            path: entry.path.clone(),
            name,
            shelf,
            shelf_title: String::new(),
            rank,
            bytes: entry.bytes,
            basis: Some(entry.basis),
            source: entry.source.clone(),
            note: entry.note.clone(),
            state,
            zim: crate::serve::is_zim(&entry.path),
            checked: Some(entry.checked),
            added: Some(entry.added),
            sha256: Some(entry.sha256.clone()),
        });
    }
    let listed: std::collections::HashSet<String> = manifest.entries.iter().map(|e| rel::key(&e.path)).collect();
    for (path, size) in on_disk.iter().filter(|(p, _)| !listed.contains(&rel::key(p))) {
        let (name, shelf, rank) = place(path);
        view.rows.push(Row {
            path: path.clone(),
            name,
            shelf,
            shelf_title: String::new(),
            rank,
            bytes: *size,
            basis: None,
            source: String::new(),
            note: String::new(),
            state: State::Unlisted,
            zim: crate::serve::is_zim(path),
            checked: None,
            added: None,
            sha256: None,
        });
    }
    view.rows.sort_by_key(|r| rel::key(&r.path));
    for row in &view.rows {
        match row.state {
            State::Held => view.held_bytes += row.bytes,
            State::Missing => view.missing += 1,
            State::SizeChanged { .. } => view.changed += 1,
            State::Unchecked => view.unchecked += 1,
            State::Unlisted => view.unlisted += 1,
        }
        if row.basis == Some(Basis::Unknown) {
            view.unsettled += 1;
        }
        match view.shelves.iter_mut().find(|s| s.shelf == row.shelf) {
            Some(total) => {
                total.items += 1;
                total.bytes += row.bytes;
            }
            None => view.shelves.push(ShelfTotal { shelf: row.shelf.clone(), items: 1, bytes: row.bytes }),
        }
    }
    let order: Vec<&str> = items.iter().map(|i| i.shelf.as_str()).collect();
    view.shelves.sort_by(|a, b| {
        let pos = |s: &ShelfTotal| order.iter().position(|o| *o == s.shelf).unwrap_or(usize::MAX);
        pos(a).cmp(&pos(b)).then_with(|| a.shelf.cmp(&b.shelf))
    });
    if let Some(shelves) = shelves {
        let plan = plan::plan(shelves, manifest, &[]);
        view.todo_bytes = plan.todo_bytes;
        view.todo_unknown_size = plan.unknown_size;
        for line in plan.lines {
            let why = match line.status {
                Status::Have => continue,
                Status::Todo => None,
                Status::NeedsLook(why) => Some(why),
            };
            let i = line.item;
            view.todo.push(Todo { id: i.id.clone(), shelf: i.shelf.clone(), name: i.name.clone(), method: i.method, bytes: i.bytes, why });
        }
    }
    view
}

/// What a row says about its rights when the manifest has nothing for it (an unlisted file).
pub const NO_RIGHTS_LABEL: &str = "No rights recorded";

/// The rights a reader sees on a row, in words.
pub fn rights_label(row: &Row) -> &'static str {
    row.basis.map_or(NO_RIGHTS_LABEL, |b| b.label())
}

/// Indices of the rows that match every word of `query` (letter case ignored) somewhere in the path, name, shelf, source, note, rights (the basis spelling and the label the page shows) or state
/// ("held", "missing", "size changed", "could not be checked", "not listed"). An empty query matches every row.
pub fn search(rows: &[Row], query: &str) -> Vec<usize> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    rows.iter()
        .enumerate()
        .filter(|(_, row)| {
            let hay = format!(
                "{} {} {} {} {} {} {} {} {}",
                row.path,
                row.name,
                row.shelf,
                row.shelf_title,
                row.source,
                row.note,
                row.basis.map_or("", |b| b.as_str()),
                rights_label(row),
                row.state.label()
            )
            .to_lowercase();
            words.iter().all(|w| hay.contains(w))
        })
        .map(|(i, _)| i)
        .collect()
}

/// What the window can narrow the rows by. An empty field means "any". `state` is a `State::key`, `basis` is a basis spelling or "none" (an unlisted file has no basis), `shelf` is matched exactly (the window offers only shelves it was told about).
#[derive(Clone, Copy, Debug, Default)]
pub struct Filter<'a> {
    pub query: &'a str,
    pub shelf: &'a str,
    pub state: &'a str,
    pub basis: &'a str,
}

/// The spelling a filter and a facet use for a row's rights basis.
pub fn basis_key(row: &Row) -> &'static str {
    row.basis.map_or("none", |b| b.as_str())
}

/// Indices of the rows that pass every part of the filter, in row order.
pub fn select(rows: &[Row], filter: &Filter) -> Vec<usize> {
    search(rows, filter.query)
        .into_iter()
        .filter(|&i| {
            let row = &rows[i];
            (filter.shelf.is_empty() || row.shelf == filter.shelf)
                && (filter.state.is_empty() || row.state.key() == filter.state)
                && (filter.basis.is_empty() || basis_key(row) == filter.basis)
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facet {
    pub value: String,
    pub count: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facets {
    pub shelf: Vec<Facet>,
    pub state: Vec<Facet>,
    pub basis: Vec<Facet>,
}

/// How many rows each value of each filter would give, counted over every row (not the narrowed ones), so the choices do not shift as a person narrows. Values with no rows are left out.
/// Shelves come in the view's order, states in `State::KEYS` order, rights in `Basis::ALL` order then "none".
pub fn facets(view: &View) -> Facets {
    let count = |hit: &dyn Fn(&Row) -> bool| view.rows.iter().filter(|r| hit(r)).count();
    let keep = |value: String, n: usize| (n > 0).then_some(Facet { value, count: n });
    let mut shelves: Vec<String> = view.shelves.iter().map(|s| s.shelf.clone()).collect();
    let mut rest: Vec<String> = view.rows.iter().map(|r| r.shelf.clone()).filter(|s| !shelves.contains(s)).collect();
    rest.sort();
    rest.dedup();
    shelves.extend(rest);
    Facets {
        shelf: shelves.into_iter().filter_map(|s| keep(s.clone(), count(&|r| r.shelf == s))).collect(),
        state: State::KEYS.iter().filter_map(|k| keep(k.to_string(), count(&|r| r.state.key() == *k))).collect(),
        basis: Basis::ALL.iter().map(|b| b.as_str()).chain(["none"]).filter_map(|k| keep(k.to_string(), count(&|r| basis_key(r) == k))).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::date::Date;
    use crate::manifest::Entry;
    use crate::shelf::Item;

    fn entry(path: &str, bytes: u64, basis: Basis) -> Entry {
        let day = Date::parse("2026-10-30").unwrap();
        Entry {
            path: path.into(),
            sha256: "0".repeat(64),
            bytes,
            source: format!("https://example.org/{path}"),
            basis,
            note: String::new(),
            checked: day,
            added: day,
        }
    }

    fn item(id: &str, shelf: &str, method: Method, bytes: Option<u64>, dest: &str) -> Item {
        let url = if method == Method::Manual { "" } else { "https://example.org/x" };
        Item {
            id: id.into(),
            shelf: shelf.into(),
            name: format!("Name of {id}"),
            method,
            url: url.into(),
            bytes,
            basis: Basis::CcBySa,
            note: String::new(),
            dest: dest.into(),
            sum: String::new(),
        }
    }

    fn manifest() -> Manifest {
        let mut m = Manifest::default();
        for (p, b, basis) in [
            ("zim/a.zim", 10, Basis::CcBySa),
            ("zim/b.zim", 20, Basis::Unknown),
            ("zim/gone.zim", 5, Basis::Cc0),
            ("zim/grown.zim", 7, Basis::Cc0),
            ("novels/x/one.txt", 1, Basis::PublicDomain),
        ] {
            m.insert(entry(p, b, basis)).unwrap();
        }
        m
    }

    fn disk() -> Vec<(String, u64)> {
        [("zim/a.zim", 10), ("zim/B.zim", 20), ("zim/grown.zim", 9), ("novels/x/one.txt", 1), ("zim/Stray.zim", 99)]
            .into_iter()
            .map(|(p, b)| (p.to_string(), b))
            .collect()
    }

    fn shelves() -> Shelves {
        Shelves {
            items: vec![
                item("a", "core", Method::Download, Some(10), "zim/a.zim"),
                item("mirror", "novels", Method::Mirror, Some(50), "novels/x"),
                item("later", "core", Method::Download, None, "zim/later.zim"),
                item("look", "novels", Method::Manual, None, "novels/look"),
            ],
        }
    }

    fn row<'a>(v: &'a View, path: &str) -> &'a Row {
        v.rows.iter().find(|r| r.path == path).unwrap()
    }

    #[test]
    fn every_state_is_told_apart_and_counted() {
        let v = build(&manifest(), &disk(), &[], None);
        assert_eq!(row(&v, "zim/a.zim").state, State::Held);
        assert_eq!(row(&v, "zim/gone.zim").state, State::Missing);
        assert_eq!(row(&v, "zim/grown.zim").state, State::SizeChanged { found: 9 });
        assert_eq!(row(&v, "zim/Stray.zim").state, State::Unlisted);
        assert_eq!((v.missing, v.changed, v.unlisted, v.unsettled), (1, 1, 1, 1));
        assert_eq!(v.held_bytes, 10 + 20 + 1);
    }

    #[test]
    fn an_unlisted_file_has_no_basis_and_always_needs_a_look() {
        let v = build(&manifest(), &disk(), &[], None);
        let stray = row(&v, "zim/Stray.zim");
        assert_eq!((stray.basis, stray.bytes, stray.needs_look()), (None, 99, true));
        assert!(!row(&v, "zim/a.zim").needs_look());
        assert!(row(&v, "zim/b.zim").needs_look(), "unknown rights");
    }

    #[test]
    fn without_a_shelf_list_rows_group_by_top_folder_and_show_the_file_name() {
        let v = build(&manifest(), &disk(), &[], None);
        assert_eq!(row(&v, "zim/a.zim").shelf, "zim");
        assert_eq!(row(&v, "zim/a.zim").name, "a.zim");
        assert_eq!(v.shelves.iter().map(|s| (s.shelf.as_str(), s.items)).collect::<Vec<_>>(), vec![("novels", 1), ("zim", 5)]);
    }

    #[test]
    fn with_a_shelf_list_a_file_or_a_folder_item_names_its_rows_and_the_rest_are_other() {
        let s = shelves();
        let v = build(&manifest(), &disk(), &[], Some(&s));
        assert_eq!((row(&v, "zim/a.zim").shelf.as_str(), row(&v, "zim/a.zim").name.as_str()), ("core", "Name of a"));
        assert_eq!(row(&v, "novels/x/one.txt").shelf, "novels");
        assert_eq!(row(&v, "zim/b.zim").shelf, "other");
        assert_eq!(v.shelves.iter().map(|t| t.shelf.as_str()).collect::<Vec<_>>(), vec!["core", "novels", "other"]);
    }

    #[test]
    fn what_the_shelf_list_still_lacks_is_listed_with_a_floor_for_the_unsized() {
        let s = shelves();
        let v = build(&manifest(), &disk(), &[], Some(&s));
        // `a` is held; the mirror folder already has a row but a mirror is never "held" by plan; `later` has no size; `look` needs a person
        let ids: Vec<&str> = v.todo.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["later", "mirror", "look"], "grouped by shelf, in the list's order");
        assert_eq!(v.todo_bytes, 50);
        assert_eq!(v.todo_unknown_size, 1);
        assert_eq!(v.todo.iter().find(|t| t.id == "look").unwrap().why, Some("no address yet"));
        assert_eq!(v.todo.iter().find(|t| t.id == "later").unwrap().why, None);
    }

    #[test]
    fn zim_rows_are_marked() {
        let v = build(&manifest(), &disk(), &[], None);
        assert!(row(&v, "zim/a.zim").zim && !row(&v, "novels/x/one.txt").zim);
    }

    #[test]
    fn search_needs_every_word_ignores_case_and_looks_in_source_shelf_and_basis() {
        let s = shelves();
        let v = build(&manifest(), &disk(), &[], Some(&s));
        let names = |q: &str| search(&v.rows, q).into_iter().map(|i| v.rows[i].path.as_str()).collect::<Vec<_>>();
        assert_eq!(names(""), v.rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>());
        assert_eq!(names("NAME a.zim"), vec!["zim/a.zim"]);
        assert_eq!(names("example.org/novels"), vec!["novels/x/one.txt"]);
        assert_eq!(names("unknown"), vec!["zim/b.zim"]);
        assert_eq!(names("not listed"), vec!["zim/Stray.zim"]);
        assert_eq!(names("missing"), vec!["zim/gone.zim"]);
        assert_eq!(names("size changed"), vec!["zim/grown.zim"]);
        assert_eq!(names("zim nothing-like-this"), Vec::<&str>::new());
        assert_eq!(names("  \t "), names(""));
    }

    fn picked(v: &View, f: &Filter) -> Vec<String> {
        select(&v.rows, f).into_iter().map(|i| v.rows[i].path.clone()).collect()
    }

    #[test]
    fn filters_narrow_by_shelf_state_and_rights_and_combine_with_the_search() {
        let s = shelves();
        let v = build(&manifest(), &disk(), &[], Some(&s));
        assert_eq!(picked(&v, &Filter { shelf: "core", ..Default::default() }), vec!["zim/a.zim"]);
        assert_eq!(picked(&v, &Filter { shelf: "CORE", ..Default::default() }), Vec::<String>::new(), "a shelf is matched exactly");
        assert_eq!(picked(&v, &Filter { state: "missing", ..Default::default() }), vec!["zim/gone.zim"]);
        assert_eq!(picked(&v, &Filter { state: "changed", ..Default::default() }), vec!["zim/grown.zim"]);
        assert_eq!(picked(&v, &Filter { state: "unlisted", ..Default::default() }), vec!["zim/Stray.zim"]);
        assert_eq!(picked(&v, &Filter { basis: "unknown", ..Default::default() }), vec!["zim/b.zim"]);
        assert_eq!(picked(&v, &Filter { basis: "none", ..Default::default() }), vec!["zim/Stray.zim"]);
        assert_eq!(picked(&v, &Filter { state: "held", basis: "cc0", ..Default::default() }), Vec::<String>::new());
        assert_eq!(picked(&v, &Filter { query: "zim", state: "held", ..Default::default() }), vec!["zim/a.zim", "zim/b.zim"]);
        assert_eq!(picked(&v, &Filter::default()).len(), v.rows.len());
    }

    #[test]
    fn a_state_is_found_by_its_label_and_by_its_key() {
        for state in [State::Held, State::Missing, State::SizeChanged { found: 1 }, State::Unlisted] {
            assert!(State::KEYS.contains(&state.key()));
            assert!(!state.label().is_empty());
        }
        assert_eq!(State::SizeChanged { found: 1 }.key(), "changed");
        assert_eq!(State::SizeChanged { found: 1 }.label(), "size changed");
    }

    #[test]
    fn facets_count_over_every_row_in_a_stable_order_and_leave_out_empty_values() {
        let s = shelves();
        let v = build(&manifest(), &disk(), &[], Some(&s));
        let f = facets(&v);
        let pairs = |list: &[Facet]| list.iter().map(|x| (x.value.clone(), x.count)).collect::<Vec<_>>();
        assert_eq!(pairs(&f.shelf), vec![("core".to_string(), 1), ("novels".to_string(), 1), ("other".to_string(), 4)]);
        assert_eq!(pairs(&f.state), vec![("held".to_string(), 3), ("missing".to_string(), 1), ("changed".to_string(), 1), ("unlisted".to_string(), 1)]);
        assert_eq!(
            pairs(&f.basis),
            vec![("public-domain".to_string(), 1), ("cc0".to_string(), 2), ("cc-by-sa".to_string(), 1), ("unknown".to_string(), 1), ("none".to_string(), 1)]
        );
    }

    #[test]
    fn rows_carry_the_manifests_dates_and_hash_and_an_unlisted_file_carries_none() {
        let v = build(&manifest(), &disk(), &[], None);
        let a = row(&v, "zim/a.zim");
        assert_eq!(
            (a.checked.map(|d| d.to_string()), a.added.map(|d| d.to_string()), a.sha256.as_deref()),
            (Some("2026-10-30".to_string()), Some("2026-10-30".to_string()), Some("0".repeat(64).as_str()))
        );
        let stray = row(&v, "zim/Stray.zim");
        assert_eq!((stray.checked, stray.added, stray.sha256.clone()), (None, None, None));
    }

    #[test]
    fn a_row_knows_its_place_in_the_shelf_list_and_a_row_the_list_does_not_name_has_none() {
        let s = shelves();
        let v = build(&manifest(), &disk(), &[], Some(&s));
        assert_eq!(row(&v, "zim/a.zim").rank, Some(0));
        assert_eq!(row(&v, "novels/x/one.txt").rank, Some(1), "a file under a folder item takes that item's place");
        assert_eq!(row(&v, "zim/b.zim").rank, None);
        assert_eq!(build(&manifest(), &disk(), &[], None).rows.iter().filter(|r| r.rank.is_some()).count(), 0);
    }

    #[test]
    fn a_listed_file_under_a_folder_that_could_not_be_read_is_unchecked_never_missing() {
        let unreadable = vec!["ZIM".to_string()];
        let v = build(&manifest(), &disk(), &unreadable, None);
        // zim/gone.zim is not in the walk; the walk could not read zim/, so nothing is known about it
        assert_eq!(row(&v, "zim/gone.zim").state, State::Unchecked);
        assert_eq!((v.missing, v.unchecked), (0, 1));
        assert!(row(&v, "zim/gone.zim").needs_look());
        // what the walk did see stays what it saw, and a folder with a similar name is not caught
        assert_eq!(row(&v, "zim/a.zim").state, State::Held);
        let v = build(&manifest(), &disk(), &["zi".to_string()], None);
        assert_eq!(row(&v, "zim/gone.zim").state, State::Missing, "a prefix of a name is not the folder");
        let v = build(&manifest(), &disk(), &["zim/gone.zim".to_string()], None);
        assert_eq!(row(&v, "zim/gone.zim").state, State::Unchecked, "an unreadable file itself counts");
    }

    #[test]
    fn search_finds_the_rights_words_the_page_shows_and_the_state_words() {
        let v = build(&manifest(), &disk(), &[], None);
        let names = |q: &str| search(&v.rows, q).into_iter().map(|i| v.rows[i].path.as_str()).collect::<Vec<_>>();
        assert_eq!(names("not confirmed"), vec!["zim/b.zim"]);
        assert_eq!(names("Rights not confirmed"), vec!["zim/b.zim"]);
        assert_eq!(names("credit share alike"), vec!["zim/a.zim"]);
        assert_eq!(names("dedication"), vec!["zim/gone.zim", "zim/grown.zim"]);
        assert_eq!(names("no rights recorded"), vec!["zim/Stray.zim"]);
        assert_eq!(names("held"), vec!["novels/x/one.txt", "zim/a.zim", "zim/b.zim"]);
    }

    #[test]
    fn a_shelfs_count_matches_the_rows_it_shows_including_unlisted_files() {
        let v = build(&manifest(), &disk(), &[], None);
        let f = facets(&v);
        for total in &v.shelves {
            let shown = f.shelf.iter().find(|x| x.value == total.shelf).unwrap().count;
            assert_eq!(total.items, shown, "{}", total.shelf);
        }
        let zim = v.shelves.iter().find(|s| s.shelf == "zim").unwrap();
        assert_eq!(zim.bytes, 10 + 20 + 5 + 7 + 99, "recorded sizes for listed rows, size on disk for the unlisted file");
    }

    #[test]
    fn facets_list_several_unnamed_shelves_in_alphabetical_order_after_the_named_ones() {
        let mut m = Manifest::default();
        for p in ["zeta/a.txt", "alpha/b.txt", "zim/c.zim"] {
            m.insert(entry(p, 1, Basis::Cc0)).unwrap();
        }
        let s = Shelves { items: vec![item("c", "core", Method::Download, Some(1), "zim/c.zim")] };
        let disk: Vec<(String, u64)> = ["zeta/a.txt", "alpha/b.txt", "zim/c.zim"].iter().map(|p| (p.to_string(), 1)).collect();
        let v = build(&m, &disk, &[], Some(&s));
        let order: Vec<String> = facets(&v).shelf.into_iter().map(|f| f.value).collect();
        assert_eq!(order, vec!["core", "other"]);
        let v = build(&m, &disk, &[], None);
        let order: Vec<String> = facets(&v).shelf.into_iter().map(|f| f.value).collect();
        assert_eq!(order, vec!["alpha", "zeta", "zim"]);
    }

    #[test]
    fn a_file_belongs_to_the_item_that_names_it_then_to_the_nearest_folder_item_not_the_first_in_the_list() {
        let s = Shelves {
            items: vec![
                item("web", "web", Method::Mirror, None, "novels/web"),
                item("deep", "deep", Method::Mirror, None, "novels/web/docs"),
                item("dict", "core", Method::Download, Some(1), "novels/web/docs/dict.zim"),
            ],
        };
        let mut m = Manifest::default();
        for p in ["novels/web/page.html", "novels/web/docs/a.txt", "novels/web/docs/dict.zim"] {
            m.insert(entry(p, 1, Basis::Cc0)).unwrap();
        }
        let disk: Vec<(String, u64)> = ["novels/web/page.html", "novels/web/docs/a.txt", "novels/web/docs/dict.zim"].iter().map(|p| (p.to_string(), 1)).collect();
        let v = build(&m, &disk, &[], Some(&s));
        assert_eq!(
            (row(&v, "novels/web/docs/dict.zim").shelf.as_str(), row(&v, "novels/web/docs/dict.zim").name.as_str()),
            ("core", "Name of dict"),
            "the exact item wins over both folders"
        );
        assert_eq!(row(&v, "novels/web/docs/a.txt").shelf, "deep", "the nearest folder wins over the one listed first");
        assert_eq!(row(&v, "novels/web/page.html").shelf, "web");
    }

    #[test]
    fn a_shelfs_title_is_given_to_its_rows_and_found_by_search() {
        let s = shelves();
        let mut v = build(&manifest(), &disk(), &[], Some(&s));
        let titles = crate::titles::parse("shelf,title,about\ncore,Reference and guides,Wikipedia and more\n").unwrap();
        v.apply_titles(&titles);
        assert_eq!(row(&v, "zim/a.zim").shelf_title, "Reference and guides");
        assert_eq!(row(&v, "zim/b.zim").shelf_title, "", "a shelf with no title keeps none");
        let found: Vec<&str> = search(&v.rows, "reference guides").into_iter().map(|i| v.rows[i].path.as_str()).collect();
        assert_eq!(found, vec!["zim/a.zim"]);
        assert!(search(&build(&manifest(), &disk(), &[], Some(&s)).rows, "reference guides").is_empty(), "no titles applied, nothing to find");
    }

    #[test]
    fn an_empty_library_is_an_empty_view() {
        let v = build(&Manifest::default(), &[], &[], None);
        assert_eq!(v, View::default());
    }
}
