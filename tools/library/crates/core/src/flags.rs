//! What a window tells a person about the library before anything else: the flags (trouble first) and the drive tiles. The same rules and the same words as `crates/ui/assets/logic.js`
//! (`flagsFor`, `tilesFor`), so the native app and the browser page agree; each side has tests for the same cases. Pure: it reads a `View` and the walk's leftovers.
use crate::view::{State, View};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// Something is wrong or could not be checked.
    Bad,
    /// Something is open: a question, an unfinished job, a file the manifest does not list.
    Warn,
}

/// What a flag's Show button narrows the list to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Show {
    State(&'static str),
    Basis(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flag {
    pub severity: Severity,
    pub tag: &'static str,
    pub text: String,
    /// `None` when there is nothing to show (the problem is not a set of rows).
    pub show: Option<Show>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Warn,
    Bad,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tile {
    pub value: String,
    pub label: String,
    pub kind: Kind,
}

/// A count with thousands separators ("1,834").
pub fn num(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A size the way the browser page writes it (`logic.js` `human`): binary steps, one decimal above bytes ("473.6 GB", "1.0 KB", "512 B"). `crates/core/tests/data/human.txt` holds cases
/// generated from the JavaScript; this and the Node tests check every line. (`summary::human_bytes` is the command line's spelling and drops the decimal from 100 up.)
pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        return format!("{bytes} B");
    }
    // tenths, rounded half up, the way a JavaScript number prints with one decimal
    let tenths = (value * 10.0).round() as u64;
    format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
}

/// "1 item" / "2 items", with the count formatted.
pub fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", num(n), if n == 1 { one } else { many })
}

/// The flags in the order they are shown: what could not be read, then what is wrong, then what is open.
pub fn flags(view: &View, unreadable: &[(String, String)], partials: &[(String, u64)]) -> Vec<Flag> {
    let mut out = Vec::new();
    let mut add = |severity, tag, text: String, show| out.push(Flag { severity, tag, text, show });
    if let Some((path, why)) = unreadable.first() {
        add(
            Severity::Bad,
            "Unreadable",
            format!(
                "{} could not be read, so this picture is incomplete: {path} ({why}){}",
                plural(unreadable.len() as u64, "folder or file", "folders or files"),
                if unreadable.len() > 1 { " and more." } else { "." }
            ),
            None,
        );
    }
    if view.unchecked > 0 {
        add(
            Severity::Bad,
            "Could not be checked",
            format!(
                "{} under folders that could not be read, so {} could not be checked.",
                plural(view.unchecked as u64, "listed file lies", "listed files lie"),
                if view.unchecked == 1 { "it" } else { "they" }
            ),
            Some(Show::State("unchecked")),
        );
    }
    if view.missing > 0 {
        add(
            Severity::Bad,
            "Missing",
            format!("{} not on the drive.", plural(view.missing as u64, "listed file is", "listed files are")),
            Some(Show::State("missing")),
        );
    }
    if view.changed > 0 {
        add(
            Severity::Bad,
            "Size changed",
            format!("{} a different size than recorded (unfinished or changed).", plural(view.changed as u64, "file is", "files are")),
            Some(Show::State("changed")),
        );
    }
    if let Some((path, _)) = partials.first() {
        let so_far: u64 = partials.iter().map(|(_, b)| *b).sum();
        add(
            Severity::Warn,
            "Unfinished",
            format!(
                "{} not finished ({} so far); fetch continues them: {path}{}",
                plural(partials.len() as u64, "download has", "downloads have"),
                human(so_far),
                if partials.len() > 1 { " and more." } else { "." }
            ),
            None,
        );
    }
    if view.unlisted > 0 {
        add(
            Severity::Warn,
            "Not listed",
            format!(
                "{} on the drive but not in the manifest.{}",
                plural(view.unlisted as u64, "file is", "files are"),
                if unreadable.is_empty() { "" } else { " Files in folders that could not be read are not counted." }
            ),
            Some(Show::State("unlisted")),
        );
    }
    if view.unsettled > 0 {
        add(
            Severity::Warn,
            "Rights not confirmed",
            format!("{} no settled rights basis.", plural(view.unsettled as u64, "item has", "items have")),
            Some(Show::Basis("unknown")),
        );
    }
    out
}

/// The drive tiles. A read that was incomplete says so in the labels and never shows the trouble tile as calm.
pub fn tiles(view: &View, items: usize, free: Option<u64>, unreadable: &[(String, String)]) -> Vec<Tile> {
    let partial = !unreadable.is_empty();
    let trouble = view.missing + view.changed + view.unchecked;
    let zims = view.rows.iter().filter(|r| r.zim && r.state == State::Held).count();
    let tile = |value: String, label: &str, kind| Tile { value, label: label.to_string(), kind };
    vec![
        tile(num(items as u64), "listed in the manifest", Kind::Plain),
        tile(human(view.held_bytes), if partial { "held, in the part that was read" } else { "held at the recorded size" }, Kind::Plain),
        tile(free.map_or("unknown".to_string(), human), "free on the drive", Kind::Plain),
        tile(num(zims as u64), "ZIM files held", Kind::Plain),
        tile(num(view.unsettled as u64), "rights not confirmed", if view.unsettled > 0 { Kind::Warn } else { Kind::Plain }),
        tile(
            num(trouble as u64),
            if partial { "missing, changed or not checkable, in the part that was read" } else { "missing, changed or not checkable" },
            if trouble > 0 || partial { Kind::Bad } else { Kind::Plain },
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> View {
        View::default()
    }

    #[test]
    fn sizes_are_written_exactly_as_the_browser_page_writes_them() {
        let mut checked = 0;
        for line in include_str!("../tests/data/human.txt").lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
            let (bytes, expected) = line.split_once('\t').expect("a line is bytes, a tab, the text");
            assert_eq!(human(bytes.parse().unwrap()), expected, "{bytes} bytes");
            checked += 1;
        }
        assert!(checked >= 20, "the shared cases were read: {checked}");
        assert_eq!(human(u64::MAX), "16777216.0 TB", "the biggest size does not overflow");
    }

    #[test]
    fn counts_have_thousands_separators_and_the_word_agrees() {
        assert_eq!(num(0), "0");
        assert_eq!(num(999), "999");
        assert_eq!(num(1_000), "1,000");
        assert_eq!(num(1_834), "1,834");
        assert_eq!(num(1_234_567), "1,234,567");
        assert_eq!(plural(1, "item", "items"), "1 item");
        assert_eq!(plural(0, "item", "items"), "0 items");
        assert_eq!(plural(1_834, "item", "items"), "1,834 items");
    }

    #[test]
    fn a_healthy_library_has_no_flags_and_calm_tiles() {
        assert!(flags(&view(), &[], &[]).is_empty());
        let t = tiles(&view(), 17, Some(5 << 30), &[]);
        assert!(t.iter().all(|x| x.kind == Kind::Plain));
        assert_eq!(t[5].value, "0");
        assert_eq!(t[1].label, "held at the recorded size");
    }

    #[test]
    fn every_trouble_becomes_a_flag_with_its_filter_in_a_fixed_order() {
        let v = View { missing: 1, changed: 2, unchecked: 3, unlisted: 4, unsettled: 7, ..View::default() };
        let unreadable = vec![("zim/locked".to_string(), "access denied".to_string()), ("x".to_string(), "y".to_string())];
        let partials = vec![("zim/a.zim.library-part".to_string(), 1024), ("zim/b.zim.library-part".to_string(), 1024)];
        let f = flags(&v, &unreadable, &partials);
        let tags: Vec<&str> = f.iter().map(|x| x.tag).collect();
        assert_eq!(tags, vec!["Unreadable", "Could not be checked", "Missing", "Size changed", "Unfinished", "Not listed", "Rights not confirmed"]);
        let sev: Vec<Severity> = f.iter().map(|x| x.severity).collect();
        assert_eq!(sev, vec![Severity::Bad, Severity::Bad, Severity::Bad, Severity::Bad, Severity::Warn, Severity::Warn, Severity::Warn]);
        let show: Vec<Option<Show>> = f.iter().map(|x| x.show).collect();
        assert_eq!(
            show,
            vec![
                None,
                Some(Show::State("unchecked")),
                Some(Show::State("missing")),
                Some(Show::State("changed")),
                None,
                Some(Show::State("unlisted")),
                Some(Show::Basis("unknown"))
            ]
        );
        assert!(f[0].text.contains("zim/locked") && f[0].text.contains("access denied") && f[0].text.ends_with("and more."), "{}", f[0].text);
        assert!(f[4].text.starts_with("2 downloads have not finished (2.0 KB so far)"), "{}", f[4].text);
        assert!(f[5].text.contains("not counted"), "an incomplete read says the unlisted count is incomplete");
    }

    #[test]
    fn flag_wording_agrees_in_number() {
        let one = flags(&View { missing: 1, unchecked: 1, changed: 1, unlisted: 1, unsettled: 1, ..View::default() }, &[], &[]);
        let text = |tag: &str| one.iter().find(|x| x.tag == tag).unwrap().text.clone();
        assert!(text("Missing").starts_with("1 listed file is"));
        assert!(text("Could not be checked").contains("so it could not"));
        assert!(text("Size changed").starts_with("1 file is"));
        assert!(text("Rights not confirmed").starts_with("1 item has"));
        let many = flags(&View { missing: 2, unchecked: 2, ..View::default() }, &[], &[]);
        assert!(many.iter().find(|x| x.tag == "Missing").unwrap().text.starts_with("2 listed files are"));
        assert!(many.iter().find(|x| x.tag == "Could not be checked").unwrap().text.contains("so they could not"));
    }

    #[test]
    fn an_incomplete_read_never_leaves_the_trouble_tile_calm() {
        let t = tiles(&view(), 17, None, &[("zim/locked".to_string(), "denied".to_string())]);
        assert_eq!(t[5].kind, Kind::Bad, "0 missing in the part that was read is still not fine");
        assert!(t[5].label.contains("in the part that was read") && t[1].label.contains("in the part that was read"));
        assert_eq!(t[2].value, "unknown", "free space that could not be read is said, not shown as zero");
    }

    #[test]
    fn the_trouble_tile_counts_missing_changed_and_unchecked_together() {
        let t = tiles(&View { missing: 1, changed: 2, unchecked: 4, unsettled: 3, ..View::default() }, 9, Some(0), &[]);
        assert_eq!((t[5].value.as_str(), t[5].kind), ("7", Kind::Bad));
        assert_eq!(t[4].kind, Kind::Warn);
        assert_eq!(t[2].value, "0 B");
    }

    #[test]
    fn and_more_is_said_only_when_there_is_more_than_one() {
        let one = flags(&view(), &[("zim/locked".to_string(), "denied".to_string())], &[("zim/a.zim.library-part".to_string(), 5)]);
        let text = |tag: &str| one.iter().find(|x| x.tag == tag).unwrap().text.clone();
        assert!(text("Unreadable").ends_with("(denied)."), "{}", text("Unreadable"));
        assert!(text("Unfinished").ends_with("zim/a.zim.library-part."), "{}", text("Unfinished"));
        assert!(!text("Unreadable").contains("and more") && !text("Unfinished").contains("and more"));
    }

    #[test]
    fn the_unlisted_flag_mentions_unread_folders_only_when_there_were_some() {
        let v = View { unlisted: 2, ..View::default() };
        let plain = flags(&v, &[], &[]);
        assert!(!plain[0].text.contains("not counted"), "{}", plain[0].text);
        let partial = flags(&v, &[("zim/locked".to_string(), "denied".to_string())], &[]);
        let unlisted = partial.iter().find(|x| x.tag == "Not listed").unwrap();
        assert!(unlisted.text.ends_with("Files in folders that could not be read are not counted."), "{}", unlisted.text);
    }

    #[test]
    fn the_zim_tile_counts_only_zims_that_are_held() {
        use crate::basis::Basis;
        use crate::date::Date;
        use crate::manifest::{Entry, Manifest};
        let day = Date::parse("2026-10-30").unwrap();
        let mut m = Manifest::default();
        for (path, bytes) in [("zim/held.zim", 10), ("zim/gone.zim", 5), ("zim/grown.zim", 7), ("books/b.epub", 3)] {
            m.insert(Entry {
                path: path.into(),
                sha256: "0".repeat(64),
                bytes,
                source: "s".into(),
                basis: Basis::Cc0,
                note: String::new(),
                checked: day,
                added: day,
            })
            .unwrap();
        }
        let disk = vec![("zim/held.zim".to_string(), 10), ("zim/grown.zim".to_string(), 9), ("books/b.epub".to_string(), 3), ("zim/stray.zim".to_string(), 1)];
        let v = crate::view::build(&m, &disk, &[], None);
        let t = tiles(&v, 4, None, &[]);
        assert_eq!(t[3].value, "1", "one ZIM is held: not the missing one, not the one of another size, not the unlisted one, not the epub");
        assert_eq!(t[5].value, "2", "missing and changed");
    }
}
