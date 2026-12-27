//! Lookups, redirects, metadata, main page, every cluster kind, the cache
//! and the limits, on files built by the test writer.

mod common;

use common::{Builder, Comp, Kind, Main, Titles};
use library_zim::{EntryKind, TitleIndexKind, Zim, ZimError, ZimOptions};
use std::sync::Arc;

fn open(b: &Builder) -> (tempfile::TempDir, common::Built, Zim) {
    let dir = tempfile::tempdir().unwrap();
    let built = b.build();
    let path = built.write(dir.path(), "t.zim");
    let zim = Zim::open(&path).unwrap();
    (dir, built, zim)
}

#[test]
fn header_and_counts_match_what_was_written() {
    let (_d, built, zim) = open(&common::standard());
    let h = zim.header();
    assert_eq!((h.major, h.minor), (6, 3));
    assert_eq!(h.entry_count as usize, built.entries.len());
    assert_eq!(zim.entry_count(), h.entry_count);
    assert_eq!(h.cluster_count as usize, built.cluster_offsets.len());
    assert_eq!(h.url_ptr_pos, built.url_ptr_pos);
    assert_eq!(h.cluster_ptr_pos, built.cluster_ptr_pos);
    assert_eq!(h.title_ptr_pos, u64::MAX);
    assert!(!h.has_title_list());
    assert_eq!(h.mime_list_pos, built.mime_pos);
    assert_eq!(h.checksum_pos, built.checksum_pos);
    assert_eq!(zim.uuid(), [0x5A; 16]);
    assert_eq!(h.content_namespace(), 'C');
    assert!(zim.mime_types().iter().any(|m| m == "text/html"));
    assert!(zim.mime_types().iter().any(|m| m == "text/css"));
    assert_eq!(zim.file_size(), built.bytes.len() as u64);
}

#[test]
fn the_fixture_really_has_every_cluster_kind() {
    let built = common::standard().build();
    let info: Vec<u8> = built.cluster_offsets.iter().map(|&o| built.bytes[o as usize]).collect();
    // plain, zstd, xz, xz-lzma, plain extended, zstd extended, xz-lzma with\n    // CRC32, listing.
    assert_eq!(info, [1, 5, 4, 4, 0x11, 0x15, 4, 1]);
    let c6 = built.cluster_offsets[6] as usize;
    assert_eq!(built.bytes[c6 + 1 + 7], 1, "cluster 6 has a CRC32 check");
    // The hand-built xz cluster uses LZMA-coded chunks (control >= 0xE0).
    let c3 = built.cluster_offsets[3] as usize;
    let bh = 1 + 12;
    let block_header_len = (usize::from(built.bytes[c3 + bh]) + 1) * 4;
    assert!(built.bytes[c3 + bh + block_header_len] >= 0xE0);
}

#[test]
fn every_entry_is_found_by_path_and_index_and_reads_back() {
    let (_d, built, zim) = open(&common::standard());
    for (i, te) in built.entries.iter().enumerate() {
        let e = zim.entry_by_path(te.ns, &te.path).unwrap().unwrap_or_else(|| panic!("{} not found", te.path));
        assert_eq!(e.index as usize, i, "{}", te.path);
        assert_eq!(zim.entry_at(i as u32).unwrap(), e);
        assert_eq!(e.namespace, te.ns);
        assert_eq!(e.path, te.path);
        let want_title = if te.title.is_empty() { &te.path } else { &te.title };
        assert_eq!(&e.title, want_title);
        match &te.kind {
            Kind::Content { mime, data, .. } => {
                assert_eq!(e.mime.as_deref(), Some(mime.as_str()));
                assert_eq!(&zim.read(&e).unwrap(), data, "{}", te.path);
            }
            Kind::Redirect { ns, path } => {
                assert!(e.is_redirect());
                assert_eq!(e.mime, None);
                assert_eq!(e.kind, EntryKind::Redirect { target: built.idx(*ns, path) });
            }
            _ => {}
        }
    }
    assert!(zim.entry_by_path('C', "No_such_page").unwrap().is_none());
    assert!(zim.entry_by_path('Q', "Water").unwrap().is_none());
    assert!(zim.entry_by_path('é', "Water").unwrap().is_none());
    assert!(matches!(zim.entry_at(zim.entry_count()), Err(ZimError::EntryOutOfRange { .. })));
}

#[test]
fn titles_differ_from_paths_and_empty_titles_fall_back_to_the_path() {
    let (_d, _b, zim) = open(&common::standard());
    let e = zim.content_by_path("Albert_Einstein").unwrap().unwrap();
    assert_eq!((e.path.as_str(), e.title.as_str()), ("Albert_Einstein", "Albert Einstein"));
    let css = zim.content_by_path("style.css").unwrap().unwrap();
    assert_eq!(css.title, "style.css");
    assert_eq!(css.mime.as_deref(), Some("text/css"));
}

#[test]
fn content_by_path_tries_c_then_a() {
    let (_d, _b, new) = open(&common::standard());
    assert_eq!(new.content_by_path("Water").unwrap().unwrap().namespace, 'C');
    let (_d2, _b2, old) = open(&common::old_scheme());
    let w = old.content_by_path("Water").unwrap().unwrap();
    assert_eq!(w.namespace, 'A');
    assert_eq!(old.read(&w).unwrap(), b"<html>old water</html>");
    assert!(old.content_by_path("logo.png").unwrap().is_none());
    assert_eq!(old.read(&old.entry_by_path('I', "logo.png").unwrap().unwrap()).unwrap(), b"\x89PNG");
    assert!(new.content_by_path("Nope").unwrap().is_none());
}

#[test]
fn redirects_resolve_and_bad_ones_are_errors() {
    let (_d, built, zim) = open(&common::standard());
    let ein = zim.content_by_path("Einstein").unwrap().unwrap();
    let t = zim.resolve(&ein).unwrap();
    assert_eq!(t.path, "Albert_Einstein");
    assert_eq!(zim.read(&ein).unwrap(), b"<html>Albert Einstein, physicist</html>");
    // A non-redirect resolves to itself.
    assert_eq!(zim.resolve(&t).unwrap(), t);

    let lp = zim.content_by_path("Loop_A").unwrap().unwrap();
    assert!(matches!(zim.resolve(&lp), Err(ZimError::RedirectLoop { .. })));
    assert!(matches!(zim.read(&lp), Err(ZimError::RedirectLoop { .. })));

    let dang = zim.content_by_path("Dangling").unwrap().unwrap();
    match zim.resolve(&dang) {
        Err(ZimError::DanglingRedirect { from, target, .. }) => {
            assert_eq!(from, built.idx('C', "Dangling"));
            assert_eq!(target, 9_999_999);
        }
        other => panic!("{other:?}"),
    }
    // Ten hops are allowed, eleven are not.
    let c2 = zim.content_by_path("Chain_02").unwrap().unwrap();
    assert_eq!(zim.resolve(&c2).unwrap().path, "Albert_Einstein");
    let c1 = zim.content_by_path("Chain_01").unwrap().unwrap();
    assert!(matches!(zim.resolve(&c1), Err(ZimError::RedirectLoop { hops: 10, .. })));
}

#[test]
fn deleted_and_link_target_entries_have_no_content() {
    let (_d, _b, zim) = open(&common::standard());
    let gone = zim.content_by_path("Gone").unwrap().unwrap();
    assert_eq!(gone.kind, EntryKind::Deleted);
    assert!(matches!(zim.read(&gone), Err(ZimError::NotContent { kind: "deleted entry", .. })));
    let linked = zim.content_by_path("Linked").unwrap().unwrap();
    assert_eq!(linked.kind, EntryKind::LinkTarget);
    assert!(matches!(zim.read(&linked), Err(ZimError::NotContent { kind: "link target", .. })));
}

#[test]
fn zero_length_blobs_in_every_cluster_kind() {
    let (_d, _b, zim) = open(&common::standard());
    for p in ["Empty", "Empty_zstd", "Empty_xz", "Empty_xzl", "Empty_xzc", "Empty_ext"] {
        let e = zim.content_by_path(p).unwrap().unwrap();
        assert_eq!(zim.read(&e).unwrap(), Vec::<u8>::new(), "{p}");
    }
}

#[test]
fn metadata_present_missing_and_listed() {
    let (_d, _b, zim) = open(&common::standard());
    assert_eq!(zim.metadata("Title").unwrap().as_deref(), Some("Test Library"));
    assert_eq!(zim.metadata("Language").unwrap().as_deref(), Some("eng"));
    assert_eq!(zim.metadata("Description").unwrap().as_deref(), Some("Ünïcode description"));
    assert_eq!(zim.metadata("Counter").unwrap().as_deref(), Some("text/html=320"));
    assert_eq!(zim.metadata("License").unwrap(), None);
    assert_eq!(zim.metadata_bytes("Language").unwrap().as_deref(), Some(&b"eng"[..]));
    assert_eq!(zim.metadata_keys().unwrap(), ["Counter", "Description", "Language", "Title"]);
    let (_d2, _b2, old) = open(&common::old_scheme());
    assert_eq!(old.metadata("Title").unwrap().as_deref(), Some("Old Library"));
}

#[test]
fn main_page_via_header_via_w_mainpage_direct_and_none() {
    // Header -> W/mainPage -> C/Main_Page, as in real 6.x files.
    let (_d, _b, zim) = open(&common::standard());
    let m = zim.main_page().unwrap().unwrap();
    assert_eq!((m.namespace, m.path.as_str()), ('C', "Main_Page"));
    assert_eq!(zim.read(&m).unwrap(), b"<html>main page</html>");

    // No header main page: W/mainPage is used.
    let mut b = common::standard();
    b.main = Main::None;
    let (_d, _b2, zim) = open(&b);
    assert_eq!(zim.header().main_page, None);
    assert_eq!(zim.main_page().unwrap().unwrap().path, "Main_Page");

    // Header pointing straight at content (old scheme).
    let (_d, _b3, old) = open(&common::old_scheme());
    let m = old.main_page().unwrap().unwrap();
    assert_eq!((m.namespace, m.path.as_str()), ('A', "Main_Page"));

    // Neither.
    let mut b = common::old_scheme();
    b.main = Main::None;
    let (_d, _b4, none) = open(&b);
    assert_eq!(none.main_page().unwrap(), None);

    // A header main page past the end is an error, not "no main page".
    let mut b = common::old_scheme();
    b.main = Main::HeaderRaw(1_000_000);
    let (_d, _b5, bad) = open(&b);
    assert!(matches!(bad.main_page(), Err(ZimError::EntryOutOfRange { .. })));
}

#[test]
fn title_index_kind_follows_what_the_file_has() {
    let (_d, _b, v1) = open(&common::standard());
    assert_eq!(v1.title_index_kind().unwrap(), TitleIndexKind::FrontArticles);
    let mut b = common::standard();
    b.titles = Titles::Header;
    b.minor = 2;
    let (_d, _b2, h) = open(&b);
    assert_eq!(h.title_index_kind().unwrap(), TitleIndexKind::AllEntries);
    b.titles = Titles::V0Entry;
    let (_d, _b3, v0) = open(&b);
    assert_eq!(v0.title_index_kind().unwrap(), TitleIndexKind::AllEntries);
    b.titles = Titles::None;
    let (_d, _b4, none) = open(&b);
    assert_eq!(none.title_index_kind().unwrap(), TitleIndexKind::Paths);
}

fn cluster_of(zim: &Zim, path: &str) -> u32 {
    match zim.content_by_path(path).unwrap().unwrap().kind {
        EntryKind::Content { cluster, .. } => cluster,
        k => panic!("{k:?}"),
    }
}

#[test]
fn cache_hits_and_evicts_compressed_clusters_only() {
    let dir = tempfile::tempdir().unwrap();
    let built = common::standard().build();
    let path = built.write(dir.path(), "t.zim");
    let opts = ZimOptions { cache_clusters: 2, ..ZimOptions::default() };
    let zim = Zim::open_with(&path, opts).unwrap();
    let read = |p: &str| zim.read(&zim.content_by_path(p).unwrap().unwrap()).unwrap();
    // Main_Page and Albert_Einstein share the zstd cluster 1.
    assert_eq!(cluster_of(&zim, "Main_Page"), cluster_of(&zim, "Albert_Einstein"));
    read("Main_Page");
    let s = zim.cache_stats();
    assert_eq!((s.hits, s.misses, s.clusters), (0, 1, 1));
    read("Albert_Einstein");
    let s = zim.cache_stats();
    assert_eq!((s.hits, s.misses), (1, 1), "second read of the same cluster is a hit");
    // Two more compressed clusters push cluster 1 out.
    read("Water_cycle"); // xz
    read("Einstein_(crater)"); // xz-lzma
    let s = zim.cache_stats();
    assert_eq!((s.misses, s.evictions, s.clusters), (3, 1, 2));
    read("Main_Page");
    assert_eq!(zim.cache_stats().misses, 4, "an evicted cluster is decoded again");
    // Uncompressed clusters never touch the cache.
    let before = zim.cache_stats();
    read("Water"); // plain extended
    read("EBay"); // plain
    assert_eq!(zim.cache_stats(), before);
}

#[test]
fn limits_turn_into_too_large_errors() {
    let dir = tempfile::tempdir().unwrap();
    let built = common::standard().build();
    let path = built.write(dir.path(), "t.zim");
    let small = ZimOptions { max_cluster_bytes: 64, ..ZimOptions::default() };
    let zim = Zim::open_with(&path, small).unwrap();
    for p in ["Main_Page", "Water_cycle", "Einstein_(crater)", "Einstein_family"] {
        let e = zim.content_by_path(p).unwrap().unwrap();
        assert!(matches!(zim.read(&e), Err(ZimError::TooLarge { limit: 64, .. })), "{p}");
    }
    assert_eq!(zim.cache_stats().clusters, 0, "nothing half-decoded is cached");
    let tiny_blob = ZimOptions { max_blob_bytes: 5, ..ZimOptions::default() };
    let zim = Zim::open_with(&path, tiny_blob).unwrap();
    for p in ["Water", "EBay", "Main_Page", "Water_cycle"] {
        let e = zim.content_by_path(p).unwrap().unwrap();
        assert!(matches!(zim.read(&e), Err(ZimError::TooLarge { limit: 5, .. })), "{p}");
    }
    assert_eq!(zim.read(&zim.content_by_path("Empty").unwrap().unwrap()).unwrap(), b"");
}

#[test]
fn a_zstd_cluster_in_two_frames_reads_whole() {
    let mut b = common::standard();
    let c = b.cluster(Comp::ZstdTwoFrames, false);
    let blobs: Vec<Vec<u8>> = (0..6).map(|i| format!("<html>{}</html>", "frame data ".repeat(40 + i)).into_bytes()).collect();
    for (i, data) in blobs.iter().enumerate() {
        b.content('C', &format!("Two_{i}"), "", common::HTML, data, c);
    }
    let (_d, built, zim) = open(&b);
    // The cluster really holds two frames.
    let start = built.cluster_offsets[c] as usize;
    let end = built.cluster_offsets[c + 1] as usize;
    let frames = built.bytes[start..end].windows(4).filter(|w| *w == [0x28, 0xB5, 0x2F, 0xFD]).count();
    assert_eq!(frames, 2);
    for (i, data) in blobs.iter().enumerate() {
        let e = zim.content_by_path(&format!("Two_{i}")).unwrap().unwrap();
        assert_eq!(&zim.read(&e).unwrap(), data, "blob {i}");
    }
}

#[test]
fn a_cluster_error_after_a_success_is_still_an_error() {
    // Read a cluster once (cached), then a broken one: the cache must not
    // make the broken one look fine, and the good one stays good.
    let dir = tempfile::tempdir().unwrap();
    let mut b = common::standard();
    let bad = b.cluster(Comp::Zstd, false);
    b.content('C', "Broken", "Broken", common::HTML, b"<html>will be broken</html>", bad);
    let mut built = b.build();
    let off = built.cluster_offsets[bad] as usize;
    built.bytes[off + 1..off + 5].copy_from_slice(b"JUNK");
    let path = built.write(dir.path(), "t.zim");
    let zim = Zim::open(&path).unwrap();
    let good = zim.content_by_path("Main_Page").unwrap().unwrap();
    assert!(zim.read(&good).is_ok());
    let broken = zim.content_by_path("Broken").unwrap().unwrap();
    assert!(matches!(zim.read(&broken), Err(ZimError::Decompress { .. })));
    assert!(matches!(zim.read(&broken), Err(ZimError::Decompress { .. })));
    assert!(zim.read(&good).is_ok());
}

#[test]
fn many_threads_read_the_same_file() {
    let dir = tempfile::tempdir().unwrap();
    let built = common::standard().build();
    let path = built.write(dir.path(), "t.zim");
    let zim = Arc::new(Zim::open(&path).unwrap());
    let want: Vec<(String, Vec<u8>)> = built
        .entries
        .iter()
        .filter_map(|e| match &e.kind {
            Kind::Content { data, .. } if e.ns == 'C' => Some((e.path.clone(), data.clone())),
            _ => None,
        })
        .collect();
    let want = Arc::new(want);
    let handles: Vec<_> = (0..4)
        .map(|t| {
            let zim = Arc::clone(&zim);
            let want = Arc::clone(&want);
            std::thread::spawn(move || {
                for (i, (p, data)) in want.iter().enumerate() {
                    if i % 4 == t || i % 3 == 0 {
                        let e = zim.content_by_path(p).unwrap().unwrap();
                        assert_eq!(&zim.read(&e).unwrap(), data);
                    }
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
}

#[test]
fn old_scheme_file_reads_and_lists_articles_in_a() {
    let (_d, built, zim) = open(&common::old_scheme());
    assert_eq!(zim.header().major, 5);
    assert_eq!(zim.header().content_namespace(), 'A');
    assert!(zim.header().has_title_list());
    for te in &built.entries {
        let e = zim.entry_by_path(te.ns, &te.path).unwrap().unwrap();
        if let Kind::Content { data, .. } = &te.kind {
            assert_eq!(&zim.read(&e).unwrap(), data);
        }
    }
    let h2o = zim.content_by_path("H2O").unwrap().unwrap();
    assert_eq!(zim.read(&h2o).unwrap(), b"<html>old water</html>");
}

#[test]
fn the_longest_paths_and_titles_read_through_the_file() {
    let mut b = common::standard();
    let path5k = "p".repeat(5000);
    let path64k = "q".repeat(64 * 1024);
    let title64k = "T".repeat(64 * 1024);
    b.content('C', &path5k, "Five thousand", common::HTML, b"5k", 0);
    b.content('C', &path64k, &title64k, common::HTML, b"64k", 1);
    let (_d, _b, zim) = open(&b);
    let e = zim.content_by_path(&path5k).unwrap().unwrap();
    assert_eq!(zim.read(&e).unwrap(), b"5k");
    let e = zim.content_by_path(&path64k).unwrap().unwrap();
    assert_eq!((e.path.len(), e.title.len()), (65_536, 65_536));
    assert_eq!(zim.read(&e).unwrap(), b"64k");
}

#[test]
fn a_path_one_byte_over_the_limit_is_corrupt() {
    let mut b = common::standard();
    b.content('C', &"z".repeat(64 * 1024 + 1), "", common::HTML, b"x", 0);
    let (_d, built, zim) = open(&b);
    let i = built.entries.iter().position(|e| e.path.len() > 65_536).unwrap() as u32;
    match zim.entry_at(i) {
        Err(ZimError::Corrupt { what, .. }) => assert!(what.contains("longer than 65536"), "{what}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn metadata_keys_stop_at_4096() {
    let mut b = common::standard();
    let c = b.cluster(Comp::None, false);
    for i in 0..4100 {
        b.content('M', &format!("Key{i:05}"), "", "text/plain", b"v", c);
    }
    let (_d, _b, zim) = open(&b);
    let keys = zim.metadata_keys().unwrap();
    assert_eq!(keys.len(), 4096);
    assert_eq!(keys[0], "Counter");
}
