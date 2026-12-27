//! Title search: the four spellings, merging, limits, redirects, and every
//! title-list source.

mod common;

use common::{Builder, Titles};
use library_zim::{SearchHit, TitleIndexKind, Zim};

fn open(b: &Builder) -> (tempfile::TempDir, Zim) {
    let dir = tempfile::tempdir().unwrap();
    let path = b.build().write(dir.path(), "t.zim");
    let zim = Zim::open(&path).unwrap();
    (dir, zim)
}

fn titles(hits: &[SearchHit]) -> Vec<&str> {
    hits.iter().map(|h| h.entry.title.as_str()).collect()
}

#[test]
fn spelling_as_typed() {
    let (_d, zim) = open(&common::standard());
    let hits = zim.search_titles("Albert Einstein", 10).unwrap();
    assert_eq!(titles(&hits), ["Albert Einstein", "Albert Einstein's brain"]);
    assert!(hits.iter().all(|h| h.target.is_none()));
}

#[test]
fn spelling_first_letter_upper_cased() {
    // "einstein family" -> "Einstein family" (word-capitalised would be
    // "Einstein Family", which matches nothing).
    let (_d, zim) = open(&common::standard());
    assert_eq!(titles(&zim.search_titles("einstein family", 10).unwrap()), ["Einstein family"]);
}

#[test]
fn spelling_every_word_capitalised() {
    // "albert einstein" -> "Albert Einstein" (first-letter-only would be
    // "Albert einstein", which matches nothing).
    let (_d, zim) = open(&common::standard());
    let hits = zim.search_titles("albert einstein", 10).unwrap();
    assert_eq!(titles(&hits), ["Albert Einstein", "Albert Einstein's brain"]);
    let hits = zim.search_titles("ALBERT EINSTEIN'S", 10).unwrap();
    assert_eq!(titles(&hits), ["Albert Einstein's brain"]);
}

#[test]
fn spelling_all_lower_case() {
    let (_d, zim) = open(&common::standard());
    assert_eq!(titles(&zim.search_titles("Water polo", 10).unwrap()), ["water polo"]);
}

#[test]
fn spellings_are_merged_by_rank_and_title_not_by_the_order_tried() {
    let (_d, zim) = open(&common::standard());
    // "water": as typed finds "water polo", tried first; "Water" finds the
    // rest. The exact title comes first, then all content in title order.
    let hits = zim.search_titles("water", 10).unwrap();
    assert_eq!(titles(&hits), ["Water", "Water (molecule)", "Water cycle", "water polo"]);
    // "Albert E." and "Albert Einstein" lead to the same page: it is listed once,
    // as the content entry.
    let hits = zim.search_titles("albert", 10).unwrap();
    let pages: Vec<&str> = hits.iter().map(|h| h.page().path.as_str()).collect();
    assert_eq!(pages, ["Albert_Einstein", "Albert_Einstein's_brain"]);
    assert!(hits.iter().all(|h| h.target.is_none()));
    let mut seen = std::collections::HashSet::new();
    for h in zim.search_titles("e", 1000).unwrap() {
        assert!(seen.insert(h.page().index), "duplicate page {}", h.page().path);
    }
}

#[test]
fn a_redirect_hit_carries_its_target() {
    let (_d, zim) = open(&common::standard());
    let hits = zim.search_titles("einstein", 10).unwrap();
    assert_eq!(titles(&hits), ["Einstein", "Einstein (crater)", "Einstein family"]);
    let first = &hits[0];
    assert!(first.entry.is_redirect());
    let target = first.target.as_ref().unwrap();
    assert_eq!(target.path, "Albert_Einstein");
    assert_eq!(first.page(), target);
    assert_eq!(zim.read(first.page()).unwrap(), b"<html>Albert Einstein, physicist</html>");
}

#[test]
fn content_comes_before_redirects_and_exact_titles_before_both() {
    let (_d, zim) = open(&common::standard());
    // Two content hits ("Einstein (crater)", "Einstein family") and one
    // redirect ("Einstein", not an exact match for "Einst").
    assert_eq!(titles(&zim.search_titles("Einst", 2).unwrap()), ["Einstein (crater)", "Einstein family"]);
    assert_eq!(titles(&zim.search_titles("Einst", 3).unwrap()), ["Einstein (crater)", "Einstein family", "Einstein"]);
    // An exact title is kept even when content fills the limit.
    assert_eq!(titles(&zim.search_titles("Einstein", 2).unwrap()), ["Einstein", "Einstein (crater)"]);
}

#[test]
fn redirects_that_lead_nowhere_are_not_offered() {
    let (_d, zim) = open(&common::standard());
    assert!(zim.search_titles("Loop", 10).unwrap().is_empty());
    let chain = zim.search_titles("Chain_0", 20).unwrap();
    // Chain_01 needs 11 hops and is left out; Chain_02..Chain_09 resolve and
    // all lead to one page, so one hit remains.
    assert_eq!(titles(&chain), ["Chain_02"]);
}

#[test]
fn nothing_matches_and_empty_queries() {
    let (_d, zim) = open(&common::standard());
    assert!(zim.search_titles("Zzyzx", 10).unwrap().is_empty());
    assert!(zim.search_titles("", 10).unwrap().is_empty());
    assert!(zim.search_titles("   ", 10).unwrap().is_empty());
    assert!(zim.search_titles("Water", 0).unwrap().is_empty());
}

#[test]
fn limit_and_title_order() {
    let (_d, zim) = open(&common::standard());
    let hits = zim.search_titles("Topic", 5).unwrap();
    assert_eq!(titles(&hits), ["Topic 000", "Topic 001", "Topic 002", "Topic 003", "Topic 004"]);
    let all = zim.search_titles("topic", 1000).unwrap();
    assert_eq!(all.len(), 300);
    assert!(all.windows(2).all(|w| w[0].entry.title < w[1].entry.title));
    let one = zim.search_titles("Topic 1", 1).unwrap();
    assert_eq!(titles(&one), ["Topic 100"]);
    let mid = zim.search_titles("Topic 25", 100).unwrap();
    assert_eq!(mid.len(), 10);
    assert_eq!(mid[0].entry.title, "Topic 250");
}

#[test]
fn front_article_list_skips_non_html_but_full_lists_do_not() {
    let (_d, v1) = open(&common::standard());
    assert!(v1.search_titles("style", 10).unwrap().is_empty());
    let mut b = common::standard();
    b.minor = 2;
    b.titles = Titles::Header;
    let (_d, header) = open(&b);
    assert_eq!(titles(&header.search_titles("style", 10).unwrap()), ["style.css"]);
    b.titles = Titles::V0Entry;
    b.minor = 3;
    let (_d, v0) = open(&b);
    assert_eq!(titles(&v0.search_titles("style", 10).unwrap()), ["style.css"]);
    // The full lists also include M, W and X entries; only 'C' is searched.
    assert!(v0.search_titles("Title", 10).unwrap().is_empty());
    assert!(v0.search_titles("mainPage", 10).unwrap().is_empty());
}

#[test]
fn every_title_source_gives_the_same_article_hits() {
    let mut b = common::standard();
    let mut results = Vec::new();
    for (minor, t) in [(3, Titles::V1), (2, Titles::Header), (3, Titles::V0Entry), (3, Titles::None)] {
        b.minor = minor;
        b.titles = t;
        let (_d, zim) = open(&b);
        let hits = zim.search_titles("albert einstein", 10).unwrap();
        let pages: Vec<String> = hits.iter().map(|h| h.page().path.clone()).collect();
        results.push((t, pages));
    }
    for (t, pages) in &results {
        assert_eq!(pages, &["Albert_Einstein", "Albert_Einstein's_brain"], "{t:?}");
    }
}

#[test]
fn old_scheme_search_uses_namespace_a() {
    let (_d, zim) = open(&common::old_scheme());
    assert_eq!(titles(&zim.search_titles("water", 10).unwrap()), ["Water"]);
    // "h2" -> "H2" finds the redirect "H2O". (None of the four spellings of
    // "h2o" is "H2O": mixed-case titles need the case typed.)
    let h2o = zim.search_titles("h2", 10).unwrap();
    assert_eq!(titles(&h2o), ["H2O"]);
    assert_eq!(h2o[0].page().path, "Water");
    assert_eq!(zim.search_titles("Topic", 100).unwrap().len(), 40);
    // 'I' and '-' entries are not searched.
    assert!(zim.search_titles("logo", 10).unwrap().is_empty());
}

#[test]
fn repeated_searches_give_the_same_answer() {
    // The probe cache kept between searches must not change results.
    let (_d, zim) = open(&common::standard());
    let queries = ["Topic 2", "albert", "Water", "einstein", "Topic 29", "Topic 1"];
    let first: Vec<_> = queries.iter().map(|q| zim.search_titles(q, 7).unwrap()).collect();
    for _ in 0..3 {
        let again: Vec<_> = queries.iter().map(|q| zim.search_titles(q, 7).unwrap()).collect();
        assert_eq!(first, again);
    }
}

/// Modelled on English Wikipedia's "united states": the miscapitalised
/// spelling "United states" (tried before "United States") matches dozens
/// of "R from miscapitalisation" redirects that used to fill the limit.
fn united_states() -> Builder {
    let mut b = Builder::new(6, 3);
    b.titles = Titles::V1;
    let c0 = b.cluster(common::Comp::Zstd, false);
    let c1 = b.cluster(common::Comp::None, false);
    b.content('C', "United_States", "United States", common::HTML, b"<html>US</html>", c0);
    for i in 0..30 {
        let path = format!("United_States_X{i:02}");
        b.content('C', &path, &format!("United States X{i:02}"), common::HTML, b"<html>x</html>", if i % 2 == 0 { c0 } else { c1 });
        // A case-only redirect to every page.
        b.redirect('C', &format!("United_states_X{i:02}"), &format!("United states X{i:02}"), 'C', &path);
    }
    // More redirects under the miscapitalised spelling, all to one page.
    for i in 0..50 {
        b.redirect('C', &format!("United_states_Z{i:02}"), &format!("United states Z{i:02}"), 'C', "United_States_X00");
    }
    // A content page with the miscapitalised title (real Wikipedia has some).
    b.content('C', "United_states_cities", "United states cities", common::HTML, b"<html>junk</html>", c1);
    // A case-only redirect to a page no spelling reaches: kept, but last.
    b.content('C', "UNITED_STATES_Q", "UNITED STATES Q", common::HTML, b"<html>q</html>", c1);
    b.redirect('C', "United_states_Q", "United states Q", 'C', "UNITED_STATES_Q");
    // A redirect that differs from its page by more than case.
    b.redirect('C', "United_states_of_Z", "United states of Z", 'C', "United_States_X05");
    // An exact-title redirect to a page that the same query also finds.
    b.redirect('C', "United_States_X0", "United States X0", 'C', "United_States_X05");
    b.content('C', "UNITED_STATES_R", "UNITED STATES R", common::HTML, b"<html>r</html>", c1);
    b.redirect('C', "United_states_Y", "United states Y", 'C', "UNITED_STATES_R");
    b
}

#[test]
fn miscapitalised_redirects_do_not_push_out_real_pages() {
    let (_d, zim) = open(&united_states());
    let hits = zim.search_titles("united states", 20).unwrap();
    let mut want = vec!["United States".to_string()];
    want.extend((0..19).map(|i| format!("United States X{i:02}")));
    assert_eq!(titles(&hits), want);
    assert!(hits.iter().all(|h| h.target.is_none()));

    // At 60: the exact title, the 30 real pages, the miscapitalised content
    // page, then redirects to pages not yet listed ("United states Y"),
    // and last a case-only redirect whose page no spelling reached.
    let hits = zim.search_titles("united states", 60).unwrap();
    let t = titles(&hits);
    assert_eq!(t.len(), 34, "{t:?}");
    assert_eq!(t[0], "United States");
    assert_eq!(t[30], "United States X29");
    assert_eq!(&t[31..], ["United states cities", "United states Y", "United states Q"]);
    assert_eq!(hits[32].page().path, "UNITED_STATES_R");
    assert_eq!(hits[33].page().path, "UNITED_STATES_Q");
    let pages: std::collections::HashSet<u32> = hits.iter().map(|h| h.page().index).collect();
    assert_eq!(pages.len(), hits.len(), "no page twice");
}

#[test]
fn an_exact_redirect_lifts_its_page_to_the_top() {
    // "United States X0" is a redirect to X05; X05 is also a prefix hit. The
    // page moves to the top and is listed once, as itself.
    let (_d, zim) = open(&united_states());
    let hits = zim.search_titles("united states x0", 10).unwrap();
    let want = ["United States X05", "United States X00", "United States X01", "United States X02", "United States X03"];
    assert_eq!(titles(&hits)[..5], want);
    assert_eq!(hits.len(), 10);
    // At limit 5 the scan stops after X00-X04: X05 is not otherwise found,
    // so the exact redirect is listed itself, first.
    let hits = zim.search_titles("united states x0", 5).unwrap();
    assert_eq!(titles(&hits), ["United States X0", "United States X00", "United States X01", "United States X02", "United States X03"]);
    assert_eq!(hits[0].page().path, "United_States_X05");
    // An exact redirect whose page is not otherwise found is listed as the
    // redirect, first. (No spelling of "united states z07" is "United
    // states Z07": a title's own mixed case must be typed.)
    let hits = zim.search_titles("United states Z07", 5).unwrap();
    assert_eq!(titles(&hits), ["United states Z07"]);
    assert_eq!(hits[0].page().path, "United_States_X00");
}

#[test]
fn one_unreadable_redirect_target_drops_that_hit_not_the_search() {
    let mut built = common::standard().build();
    // Give C/Albert_Einstein a MIME index far past the list.
    let i = built.idx('C', "Albert_Einstein") as usize;
    let at = built.dirent_offsets[i] as usize;
    built.bytes[at..at + 2].copy_from_slice(&0x7000u16.to_le_bytes());
    let dir = tempfile::tempdir().unwrap();
    let zim = Zim::open(built.write(dir.path(), "t.zim")).unwrap();
    let hits = zim.search_titles("Einstein", 10).unwrap();
    assert_eq!(titles(&hits), ["Einstein (crater)", "Einstein family"]);
    // The bad content entry itself is dropped too, and its error is still
    // reported when it is opened directly.
    let hits = zim.search_titles("Albert Ein", 10).unwrap();
    assert_eq!(titles(&hits), ["Albert Einstein's brain"]);
    assert!(zim.content_by_path("Albert_Einstein").is_err());
}

/// Like the zimgit libraries: one front article ("home") and many files.
fn zimgit_like(files: usize) -> Builder {
    let mut b = Builder::new(6, 2);
    b.titles = Titles::V1;
    let c = b.cluster(common::Comp::None, false);
    let z = b.cluster(common::Comp::Zstd, false);
    b.content('C', "home", "", common::HTML, b"<html>home</html>", z);
    b.content('C', "styles.css", "", "text/css", b"p{}", z);
    for i in 0..files {
        b.content('C', &format!("files/Water ({i}).pdf"), "", "application/pdf", b"%PDF", c);
    }
    b.content('C', "files/Well_drilling.pdf", "", "application/pdf", b"%PDF", c);
    b.content('M', "Title", "", "text/plain", b"Water", z);
    b
}

#[test]
fn a_tiny_front_list_falls_back_to_reading_every_name_in_a_small_archive() {
    let (_d, zim) = open(&zimgit_like(150));
    assert_eq!(zim.title_index_kind().unwrap(), TitleIndexKind::Scan);
    let hits = zim.search_titles("water (1", 100).unwrap();
    let paths: Vec<&str> = hits.iter().map(|h| h.entry.path.as_str()).collect();
    assert_eq!(paths.len(), 61, "1, 10-19, 100-149: {paths:?}");
    assert_eq!(paths[0], "files/Water (1).pdf");
    assert_eq!(titles(&zim.search_titles("well drilling", 10).unwrap()), ["files/Well_drilling.pdf"]);
    assert_eq!(titles(&zim.search_titles("HOME", 10).unwrap()), ["home"]);
    assert_eq!(titles(&zim.search_titles("files/well", 10).unwrap()), ["files/Well_drilling.pdf"]);
    assert!(zim.search_titles("Title", 10).unwrap().is_empty(), "metadata is not searched");
    assert!(zim.search_titles("ater", 10).unwrap().is_empty(), "prefixes only");
}

#[test]
fn a_front_list_that_is_not_tiny_is_used() {
    // 100 html pages of 150 entries: the list is used as it is.
    let mut b = zimgit_like(40);
    let c = b.cluster(common::Comp::None, false);
    for i in 0..100 {
        b.content('C', &format!("page_{i:03}"), &format!("Page {i:03}"), common::HTML, b"<html>p</html>", c);
    }
    let (_d, zim) = open(&b);
    assert_eq!(zim.title_index_kind().unwrap(), TitleIndexKind::FrontArticles);
    assert!(zim.search_titles("water", 10).unwrap().is_empty(), "files are not front articles");
    assert_eq!(zim.search_titles("page", 1000).unwrap().len(), 100);
}

#[test]
fn a_tiny_front_list_in_a_large_archive_falls_back_to_the_full_lists() {
    // 20,001 files: too many to read one by one, so the path list is used
    // (this file has no header list and no v0).
    let (_d, zim) = open(&zimgit_like(20_001));
    assert_eq!(zim.title_index_kind().unwrap(), TitleIndexKind::Paths);
    let hits = zim.search_titles("files/Water (2000", 10).unwrap();
    assert_eq!(titles(&hits), ["files/Water (2000).pdf", "files/Water (20000).pdf"]);
    let mut b = zimgit_like(20_001);
    b.titles = Titles::Header;
    b.minor = 2;
    // A header list plus a tiny v1 is not possible with this writer (one
    // listing at a time), so check the header list alone is all-entries.
    let (_d, zim) = open(&b);
    assert_eq!(zim.title_index_kind().unwrap(), TitleIndexKind::AllEntries);
}

#[test]
fn zim_6_1_uses_the_new_namespaces_and_6_0_the_old() {
    let mut b = common::standard();
    b.minor = 1;
    let (_d, zim) = open(&b);
    assert_eq!(zim.header().content_namespace(), 'C');
    assert_eq!(zim.title_index_kind().unwrap(), TitleIndexKind::FrontArticles);
    assert_eq!(titles(&zim.search_titles("albert einstein", 10).unwrap()), ["Albert Einstein", "Albert Einstein's brain"]);
    let mut old = common::old_scheme();
    old.major = 6;
    old.minor = 0;
    let (_d, zim) = open(&old);
    assert_eq!(zim.header().content_namespace(), 'A');
    assert_eq!(titles(&zim.search_titles("water", 10).unwrap()), ["Water"]);
}

#[test]
fn a_title_list_in_a_compressed_cluster_is_not_used() {
    let mut b = common::standard();
    b.listing_comp = common::Comp::Zstd;
    let (_d, zim) = open(&b);
    assert_eq!(zim.title_index_kind().unwrap(), TitleIndexKind::Paths);
    let hits = zim.search_titles("albert einstein", 10).unwrap();
    let pages: Vec<&str> = hits.iter().map(|h| h.page().path.as_str()).collect();
    assert_eq!(pages, ["Albert_Einstein", "Albert_Einstein's_brain"]);
}

#[test]
fn underscores_count_as_spaces_when_matching_an_exact_title() {
    // Path search (no title list): "ab_c" is the exact title for "ab c" and
    // comes before "Ab_c_a", although 'A' sorts before 'a'.
    let mut b = Builder::new(6, 3);
    b.titles = Titles::None;
    let c = b.cluster(common::Comp::None, false);
    b.content('C', "Ab_c_a", "", common::HTML, b"1", c).content('C', "ab_c", "", common::HTML, b"2", c);
    let (_d, zim) = open(&b);
    assert_eq!(titles(&zim.search_titles("ab c", 10).unwrap()), ["ab_c", "Ab_c_a"]);
}

#[test]
fn at_most_1000_hits_whatever_the_limit() {
    let (_d, zim) = open(&zimgit_like(1100));
    assert_eq!(zim.title_index_kind().unwrap(), TitleIndexKind::Scan);
    assert_eq!(zim.search_titles("water", usize::MAX).unwrap().len(), 1000);
    assert_eq!(zim.search_titles("water", 1001).unwrap().len(), 1000);
    assert_eq!(zim.search_titles("water", 999).unwrap().len(), 999);
}

/// "United States" followed by `n` redirects ("United States 1000" ...,
/// like Wikipedia's "United States 2000 election") before the real pages.
fn redirects_before_pages(n: usize) -> Builder {
    let mut b = Builder::new(6, 3);
    b.titles = Titles::V1;
    let c = b.cluster(common::Comp::None, false);
    b.content('C', "United_States", "United States", common::HTML, b"us", c);
    b.content('C', "Elsewhere", "Elsewhere", common::HTML, b"e", c);
    for i in 0..n {
        b.redirect('C', &format!("United_States_{}", 1000 + i), &format!("United States {}", 1000 + i), 'C', "Elsewhere");
    }
    b.content('C', "United_States_Army", "United States Army", common::HTML, b"army", c);
    b.content('C', "United_States_Navy", "United States Navy", common::HTML, b"navy", c);
    b
}

#[test]
fn real_pages_behind_hundreds_of_redirects_are_still_found() {
    let (_d, zim) = open(&redirects_before_pages(300));
    let hits = zim.search_titles("united states", 10).unwrap();
    assert_eq!(titles(&hits), ["United States", "United States Army", "United States Navy", "United States 1000"]);
    assert_eq!(hits[3].page().path, "Elsewhere");
}

#[test]
fn each_spelling_looks_at_most_4096_titles() {
    let (_d, zim) = open(&redirects_before_pages(4100));
    let hits = zim.search_titles("United States", 10).unwrap();
    assert_eq!(titles(&hits), ["United States", "United States 1000"]);
}
