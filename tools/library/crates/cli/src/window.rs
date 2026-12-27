//! `library ui`: the snapshot the window shows. It is built from the manifest and the sizes on disk (re-read at most every few seconds, so typing in the search box does not walk the drive on every
//! keystroke); no file's bytes are read and nothing is written. A drive that cannot be read is an error answer, never an empty or green picture.
use library_core::basis::Basis;
use library_core::serve;
use library_core::shelf::Shelves;
use library_core::titles::Titles;
use library_core::view::{self, Facet, Filter, Row, State};
use library_sys as sys;
use library_ui::Query;
use serde_json::json;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Clear of `library serve` (8776).
pub const DEFAULT_PORT: u16 = 8777;

/// How long one read of the drive answers the requests that follow it. A request with `fresh=1` (the Refresh button and the page's own polling) always reads again.
const CACHE_FOR: Duration = Duration::from_secs(3);

pub struct Source {
    pub root: PathBuf,
    pub manifest: PathBuf,
    pub shelves: Option<Shelves>,
    /// Reader-facing shelf names, when a titles file was given.
    pub titles: Titles,
    /// Where `library serve` puts kiwix-serve, so the window can say whether something is answering there.
    pub kiwix_port: u16,
    cache_for: Duration,
    cache: Mutex<Option<(Instant, Arc<Reading>)>>,
}

impl Source {
    pub fn new(root: PathBuf, manifest: PathBuf, shelves: Option<Shelves>, kiwix_port: u16) -> Source {
        Source { root, manifest, shelves, titles: Titles::default(), kiwix_port, cache_for: CACHE_FOR, cache: Mutex::new(None) }
    }

    pub fn with_titles(mut self, titles: Titles) -> Source {
        self.titles = titles;
        self
    }

    /// For tests: how long a reading answers later requests.
    #[cfg(test)]
    fn with_cache_for(mut self, cache_for: Duration) -> Source {
        self.cache_for = cache_for;
        self
    }
}

use library_sys::reading::Reading;

fn date_json(date: Option<library_core::date::Date>) -> Option<String> {
    date.map(|d| d.to_string())
}

fn row_json(row: &Row) -> serde_json::Value {
    let found = match row.state {
        State::SizeChanged { found } => Some(found),
        _ => None,
    };
    json!({
        "path": row.path,
        "name": row.name,
        "shelf": row.shelf,
        "shelfTitle": row.shelf_title,
        "rank": row.rank,
        "bytes": row.bytes,
        "basis": row.basis.map(Basis::as_str),
        "rightsLabel": view::rights_label(row),
        "source": row.source,
        "note": row.note,
        "state": row.state.key(),
        "found": found,
        "zim": row.zim,
        "checked": date_json(row.checked),
        "added": date_json(row.added),
        "sha256": row.sha256,
    })
}

fn facet_json(list: &[Facet]) -> Vec<serde_json::Value> {
    list.iter().map(|f| json!({ "value": f.value, "count": f.count })).collect()
}

/// A rights facet carries the label the page shows, so the page keeps no list of its own.
fn basis_facet_json(list: &[Facet]) -> Vec<serde_json::Value> {
    list.iter().map(|f| json!({ "value": f.value, "count": f.count, "label": Basis::parse(&f.value).map_or(view::NO_RIGHTS_LABEL, Basis::label) })).collect()
}

fn read_now(src: &Source) -> Result<Reading, String> {
    sys::reading::read_library(&src.root, &src.manifest, src.shelves.as_ref(), &src.titles)
}

fn read(src: &Source, fresh: bool) -> Result<Arc<Reading>, String> {
    let mut cache = src.cache.lock().unwrap_or_else(|e| e.into_inner());
    if let (false, Some((at, reading))) = (fresh, cache.as_ref())
        && at.elapsed() < src.cache_for
    {
        return Ok(reading.clone());
    }
    // a failed read ends the old reading too: the drive may be gone, and a request a moment later must not be answered from a picture of the drive as it was
    let reading = match read_now(src) {
        Ok(reading) => Arc::new(reading),
        Err(e) => {
            *cache = None;
            return Err(e);
        }
    };
    *cache = Some((Instant::now(), reading.clone()));
    Ok(reading)
}

pub fn snapshot(src: &Source, query: &Query) -> Result<String, String> {
    let reading = read(src, query.fresh)?;
    Ok(picture(src, &reading, query))
}

/// The answer for one request: the reading narrowed by the filter. Whatever the walk could not read is carried into the answer, so an incomplete picture is never shown as complete.
fn picture(src: &Source, reading: &Reading, query: &Query) -> String {
    let view = &reading.view;
    let filter = Filter { query: &query.q, shelf: &query.shelf, state: &query.state, basis: &query.basis };
    let shown: Vec<serde_json::Value> = view::select(&view.rows, &filter).into_iter().map(|i| row_json(&view.rows[i])).collect();
    let facets = view::facets(view);
    let listening = !sys::port_is_free(src.kiwix_port);
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "root": src.root.display().to_string(),
        "generatedAtEpoch": reading.epoch,
        "free": reading.free,
        "totals": {
            "items": reading.items,
            "heldBytes": view.held_bytes,
            "unsettled": view.unsettled,
            "missing": view.missing,
            "changed": view.changed,
            "unchecked": view.unchecked,
            "unlisted": view.unlisted,
            "zims": view.rows.iter().filter(|r| r.zim && r.state == State::Held).count(),
        },
        "unreadable": reading.unreadable.iter().map(|(path, why)| json!({ "path": path, "why": why })).collect::<Vec<_>>(),
        "partials": reading.partials.iter().map(|(path, bytes)| json!({ "path": path, "bytes": bytes })).collect::<Vec<_>>(),
        "shelfInfo": src.titles.shelves.iter().map(|t| json!({ "shelf": t.id, "title": t.title, "about": t.about })).collect::<Vec<_>>(),
        "shelves": view.shelves.iter().map(|s| json!({ "shelf": s.shelf, "items": s.items, "bytes": s.bytes })).collect::<Vec<_>>(),
        "facets": { "shelf": facet_json(&facets.shelf), "state": facet_json(&facets.state), "basis": basis_facet_json(&facets.basis) },
        "total": view.rows.len(),
        "matched": shown.len(),
        "rows": shown,
        "todo": view.todo.iter().map(|t| json!({ "id": t.id, "shelf": t.shelf, "name": t.name, "method": t.method.as_str(), "bytes": t.bytes, "why": t.why })).collect::<Vec<_>>(),
        "todoBytes": view.todo_bytes,
        "todoUnknown": view.todo_unknown_size,
        "kiwix": {
            "port": src.kiwix_port,
            "listening": listening,
            "url": serve::url(src.kiwix_port),
            "programFound": reading.program_found,
            "command": format!("library serve --root \"{}\" --run", src.root.display()),
        },
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use library_core::view::View;

    fn source() -> Source {
        Source::new(PathBuf::from(r"Z:\no-such-library"), PathBuf::from(r"Z:\no-such-library\manifest.csv"), None, 1)
    }

    fn reading(unreadable: Vec<(String, String)>) -> Reading {
        Reading { view: View::default(), unreadable, partials: Vec::new(), items: 0, free: None, program_found: false, epoch: 1 }
    }

    fn answer(r: &Reading) -> serde_json::Value {
        serde_json::from_str(&picture(&source(), r, &Query::default())).unwrap()
    }

    #[test]
    fn what_the_walk_could_not_read_is_carried_into_the_answer() {
        let v = answer(&reading(vec![("zim/locked".to_string(), "access denied".to_string())]));
        assert_eq!(v["unreadable"][0]["path"], "zim/locked");
        assert_eq!(v["unreadable"][0]["why"], "access denied");
    }

    #[test]
    fn a_walk_that_read_everything_reports_nothing_unreadable() {
        let v = answer(&reading(Vec::new()));
        assert_eq!(v["unreadable"].as_array().unwrap().len(), 0);
        assert_eq!(v["total"], 0);
    }

    #[test]
    fn the_answer_carries_the_read_time_of_the_reading_not_of_the_request() {
        assert_eq!(answer(&reading(Vec::new()))["generatedAtEpoch"], 1);
    }

    fn library_with_manifest() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("manifest.csv");
        std::fs::write(
            &manifest,
            "path,sha256,bytes,source,basis,note,checked,added
",
        )
        .unwrap();
        (dir, manifest)
    }

    #[test]
    fn a_reading_is_reused_inside_its_time_and_a_fresh_request_reads_again() {
        let (dir, manifest) = library_with_manifest();
        let src = Source::new(dir.path().to_path_buf(), manifest, None, 1).with_cache_for(Duration::from_secs(3600));
        let first = read(&src, false).unwrap();
        std::fs::write(dir.path().join("new.txt"), b"x").unwrap();
        assert!(Arc::ptr_eq(&first, &read(&src, false).unwrap()), "inside the time the same reading answers");
        let fresh = read(&src, true).unwrap();
        assert!(!Arc::ptr_eq(&first, &fresh));
        assert_eq!(fresh.view.unlisted, 1, "a fresh read sees the new file");
        assert!(Arc::ptr_eq(&fresh, &read(&src, false).unwrap()), "and its reading answers the next ones");
    }

    #[test]
    fn a_reading_that_has_expired_is_not_reused() {
        let (dir, manifest) = library_with_manifest();
        let src = Source::new(dir.path().to_path_buf(), manifest, None, 1).with_cache_for(Duration::ZERO);
        let first = read(&src, false).unwrap();
        assert!(!Arc::ptr_eq(&first, &read(&src, false).unwrap()));
    }

    #[test]
    fn a_failed_read_after_a_good_one_is_never_answered_from_the_old_picture() {
        let (dir, manifest) = library_with_manifest();
        let src = Source::new(dir.path().to_path_buf(), manifest.clone(), None, 1).with_cache_for(Duration::from_secs(3600));
        assert!(read(&src, true).is_ok());
        std::fs::remove_file(&manifest).unwrap();
        assert!(read(&src, true).is_err(), "the fresh read fails");
        assert!(src.cache.lock().unwrap().is_none(), "and the picture of the drive as it was is dropped");
        assert!(read(&src, false).is_err(), "a request a moment later is an error too, not the old picture");
        std::fs::write(
            &manifest,
            "path,sha256,bytes,source,basis,note,checked,added
",
        )
        .unwrap();
        assert!(read(&src, false).is_ok(), "and the drive coming back is picked up at once");
    }

    #[test]
    fn an_unfinished_download_is_reported_apart_and_is_not_a_row() {
        let (dir, manifest) = library_with_manifest();
        std::fs::create_dir(dir.path().join("zim")).unwrap();
        std::fs::write(dir.path().join("zim/a.zim.library-part"), b"half").unwrap();
        std::fs::write(dir.path().join("zim/a.zim.library-meta"), b"\"v1\"").unwrap();
        let src = Source::new(dir.path().to_path_buf(), manifest, None, 1);
        let reading = read(&src, true).unwrap();
        assert_eq!(reading.partials, vec![("zim/a.zim.library-part".to_string(), 4)]);
        let v = answer(&reading);
        assert_eq!(v["partials"][0]["path"], "zim/a.zim.library-part");
        assert_eq!(v["partials"][0]["bytes"], 4);
        assert_eq!(v["total"], 0, "neither the part file nor the note beside it is an item");
    }

    #[test]
    fn a_failed_read_is_not_cached() {
        let src = source();
        assert!(read(&src, false).is_err());
        assert!(src.cache.lock().unwrap().is_none());
    }

    #[test]
    fn a_listed_file_under_a_folder_that_could_not_be_read_is_unchecked_in_the_answer_and_counted_apart_from_missing() {
        use library_core::basis::Basis as B;
        use library_core::date::Date;
        use library_core::manifest::{Entry, Manifest};
        let day = Date::parse("2026-10-30").unwrap();
        let mut m = Manifest::default();
        m.insert(Entry {
            path: "locked/x.zim".into(),
            sha256: "0".repeat(64),
            bytes: 5,
            source: "s".into(),
            basis: B::CcBySa,
            note: String::new(),
            checked: day,
            added: day,
        })
        .unwrap();
        let r = Reading {
            view: view::build(&m, &[], &["locked".to_string()], None),
            unreadable: vec![("locked".to_string(), "access denied".to_string())],
            partials: Vec::new(),
            items: 1,
            free: None,
            program_found: false,
            epoch: 1,
        };
        let v = answer(&r);
        assert_eq!(v["rows"][0]["state"], "unchecked");
        assert_eq!((v["totals"]["missing"].as_u64(), v["totals"]["unchecked"].as_u64()), (Some(0), Some(1)));
    }

    #[test]
    fn rows_and_rights_facets_carry_the_label_the_page_shows() {
        use library_core::basis::Basis as B;
        use library_core::date::Date;
        use library_core::manifest::{Entry, Manifest};
        let day = Date::parse("2026-10-30").unwrap();
        let mut m = Manifest::default();
        m.insert(Entry {
            path: "a.zim".into(),
            sha256: "0".repeat(64),
            bytes: 5,
            source: "s".into(),
            basis: B::Unknown,
            note: String::new(),
            checked: day,
            added: day,
        })
        .unwrap();
        let r = Reading {
            view: view::build(&m, &[("a.zim".to_string(), 5), ("stray.txt".to_string(), 1)], &[], None),
            unreadable: Vec::new(),
            partials: Vec::new(),
            items: 1,
            free: None,
            program_found: false,
            epoch: 1,
        };
        let v = answer(&r);
        let row = |path: &str| v["rows"].as_array().unwrap().iter().find(|x| x["path"] == path).unwrap().clone();
        assert_eq!(row("a.zim")["rightsLabel"], "Rights not confirmed");
        assert_eq!(row("stray.txt")["rightsLabel"], "No rights recorded");
        let labels: Vec<(String, String)> = v["facets"]["basis"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (f["value"].as_str().unwrap().to_string(), f["label"].as_str().unwrap().to_string()))
            .collect();
        assert_eq!(labels, vec![("unknown".to_string(), "Rights not confirmed".to_string()), ("none".to_string(), "No rights recorded".to_string())]);
    }
}
