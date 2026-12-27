//! Tests against a real ZIM file, read-only. Run with
//! `LIBRARY_ZIM_TEST=<path to .zim> cargo test -p library_zim -- --ignored --nocapture`.

use library_zim::SearchHit;
use library_zim::{EntryKind, Zim};
use std::collections::BTreeMap;
use std::time::Instant;

fn real() -> Option<Zim> {
    let path = std::env::var("LIBRARY_ZIM_TEST").ok()?;
    let t = Instant::now();
    let zim = Zim::open(&path).expect("open");
    let took = t.elapsed();
    // Timings are printed, never asserted: a cold drive spins up first.
    println!("opened {path} in {took:?}");
    Some(zim)
}

fn preview(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(&bytes[..bytes.len().min(300)]).into_owned();
    s.replace(['\n', '\r'], " ")
}

#[test]
#[ignore = "needs LIBRARY_ZIM_TEST=<path to a .zim>"]
fn real_file_report() {
    let Some(zim) = real() else {
        eprintln!("LIBRARY_ZIM_TEST not set; nothing to do");
        return;
    };
    let h = zim.header();
    println!(
        "version {}.{} uuid {} entries {} clusters {} urlPtr {} titlePtr {:#x} clusterPtr {} mime {} main {:?} layout {:?} checksum {} size {}",
        h.major,
        h.minor,
        h.uuid.iter().map(|b| format!("{b:02x}")).collect::<String>(),
        h.entry_count,
        h.cluster_count,
        h.url_ptr_pos,
        h.title_ptr_pos,
        h.cluster_ptr_pos,
        h.mime_list_pos,
        h.main_page,
        h.layout_page,
        h.checksum_pos,
        zim.file_size()
    );
    println!("MIME types: {:?}", zim.mime_types());
    println!("title index: {:?}", zim.title_index_kind().expect("title index"));

    // Namespaces seen at sampled entries, and the cluster info bytes found.
    let n = zim.entry_count();
    let mut namespaces: BTreeMap<char, usize> = BTreeMap::new();
    let mut clusters: BTreeMap<u32, ()> = BTreeMap::new();
    let step = (n / 2000).max(1);
    let mut i = 0;
    while i < n {
        let e = zim.entry_at(i).expect("entry");
        *namespaces.entry(e.namespace).or_default() += 1;
        if let EntryKind::Content { cluster, .. } = e.kind {
            clusters.insert(cluster, ());
        }
        i += step;
    }
    for i in n.saturating_sub(40)..n {
        let e = zim.entry_at(i).expect("entry");
        *namespaces.entry(e.namespace).or_default() += 1;
        if e.namespace != 'C' && e.namespace != 'M' {
            println!("  {}/{} {:?} {:?}", e.namespace, e.path, e.mime, e.kind);
        }
    }
    println!("namespaces (sampled every {step}, plus the last 40): {namespaces:?}");
    let keys = zim.metadata_keys().expect("metadata keys");
    println!("metadata keys: {keys:?}");
    for k in ["Title", "Language", "License", "Creator", "Publisher", "Date", "Name"] {
        println!("  {k}: {:?}", zim.metadata(k).expect("metadata"));
    }
    assert!(zim.metadata("No such key").expect("absent").is_none());

    let t = Instant::now();
    let main = zim.main_page().expect("main page").expect("a main page");
    let body = zim.read(&main).expect("read main page");
    println!(
        "main page: {}/{} title {:?} mime {:?}, {} bytes in {:?}: {}",
        main.namespace,
        main.path,
        main.title,
        main.mime,
        body.len(),
        t.elapsed(),
        preview(&body)
    );

    // Read a sample of content entries, timing a cold read.
    let t = Instant::now();
    let mut read = 0;
    let mut i = 0;
    while i < n && read < 40 {
        let e = zim.entry_at(i).expect("entry");
        if matches!(e.kind, EntryKind::Content { .. }) && e.namespace == 'C' {
            zim.read(&e).expect("read sample");
            read += 1;
        }
        i += step;
    }
    println!("read {read} sampled entries in {:?}; cache {:?}", t.elapsed(), zim.cache_stats());

    for q in ["Albert Einstein", "einstein", "Water", "water"] {
        let t = Instant::now();
        let hits = zim.search_titles(q, 10).expect("search");
        let took = t.elapsed();
        println!("search {q:?}: {} hits in {took:?}", hits.len());
        for h in &hits {
            match &h.target {
                Some(t) => println!("    {:?} -> {}", h.entry.title, t.path),
                None => println!("    {:?} ({})", h.entry.title, h.entry.path),
            }
        }
        let t = Instant::now();
        let again = zim.search_titles(q, 10).expect("search again");
        println!("    (again: {:?})", t.elapsed());
        assert_eq!(again, hits);
    }
}

#[test]
#[ignore = "needs LIBRARY_ZIM_TEST=<path to a .zim>"]
fn real_file_title_listing_is_sorted() {
    let Some(zim) = real() else {
        return;
    };
    // Every search hit for a common prefix comes back in byte order of title.
    let hits = zim.search_titles("A", 200).expect("search");
    let titles: Vec<&str> = hits.iter().filter(|h| h.target.is_none()).map(|h| h.entry.title.as_str()).collect();
    let mut sorted = titles.clone();
    sorted.sort_unstable();
    assert_eq!(titles, sorted);
}

fn fold(s: &str) -> String {
    s.replace('_', " ").to_lowercase()
}

fn show(h: &SearchHit) -> String {
    match &h.target {
        Some(t) => format!("{:?} -> {}", h.entry.title, t.path),
        None => format!("{:?}", h.entry.title),
    }
}

/// The queries the coordinator asked about, at the app's limit of 60.
/// `LIBRARY_ZIM_QUERIES="a|b|c"` replaces the list.
#[test]
#[ignore = "needs LIBRARY_ZIM_TEST=<path to a .zim>"]
fn real_file_queries() {
    let Some(zim) = real() else {
        return;
    };
    println!("title index: {:?}", zim.title_index_kind().expect("title index"));
    let list = std::env::var("LIBRARY_ZIM_QUERIES").unwrap_or_else(|_| "united states|einstein|water|new york|albert".into());
    for q in list.split('|') {
        let t = Instant::now();
        let hits = zim.search_titles(q, 60).expect("search");
        let took = t.elapsed();
        let redirects = hits.iter().filter(|h| h.target.is_some()).count();
        let case_only = hits.iter().filter(|h| h.target.as_ref().is_some_and(|t| fold(&t.title) == fold(&h.entry.title))).count();
        println!("search {q:?} limit 60: {} hits ({redirects} redirects, {case_only} case-only redirects) in {took:?}", hits.len());
        for (i, h) in hits.iter().take(10).enumerate() {
            println!("  {:2}. {}", i + 1, show(h));
        }
        let t = Instant::now();
        let again = zim.search_titles(q, 60).expect("search again");
        println!("  (again: {:?})", t.elapsed());
        assert_eq!(again, hits);
    }
}
