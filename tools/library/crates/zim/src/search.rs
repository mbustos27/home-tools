//! Title prefix search by binary search over a sorted pointer list.

use crate::dirent::{RawDirent, RawKind};
use crate::error::{Result, ZimError};
use crate::zim::{EntryKind, SearchHit, TitleIndex, Zim};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Most hits returned, whatever the caller asks for.
pub(crate) const MAX_LIMIT: usize = 1000;

/// The spellings tried, in order, without repeats.
pub(crate) fn spellings(q: &str) -> Vec<String> {
    fn upper_first(s: &str, lower_rest: bool) -> String {
        let mut cs = s.chars();
        match cs.next() {
            Some(f) if lower_rest => f.to_uppercase().chain(cs.flat_map(char::to_lowercase)).collect(),
            Some(f) => f.to_uppercase().chain(cs).collect(),
            None => String::new(),
        }
    }
    let words: Vec<String> = q.split(' ').map(|w| upper_first(w, true)).collect();
    let all = [q.to_string(), upper_first(q, false), words.join(" "), q.to_lowercase()];
    let mut out: Vec<String> = Vec::new();
    for s in all {
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// Most list positions kept between searches, and their bytes.
const PROBE_ENTRIES: usize = 8192;
const PROBE_BYTES: usize = 4 * 1024 * 1024;

/// List positions read by earlier searches. Every binary search starts
/// with the same midpoints, so keeping the first few thousand saves a dozen
/// random reads per search on a slow disk. Only values read successfully
/// from the (unchanging) file are kept; it stops growing at its limits.
#[derive(Debug, Default)]
pub(crate) struct ProbeCache {
    items: HashMap<u32, (u32, Arc<RawDirent>)>,
    bytes: usize,
}

impl ProbeCache {
    fn get(&self, pos: u32) -> Option<(u32, Arc<RawDirent>)> {
        self.items.get(&pos).map(|(u, d)| (*u, Arc::clone(d)))
    }
    fn put(&mut self, pos: u32, url: u32, d: &Arc<RawDirent>) {
        let size = d.path.len() + d.title.len() + 64;
        if self.items.len() < PROBE_ENTRIES && self.bytes + size <= PROBE_BYTES {
            self.bytes += size;
            self.items.insert(pos, (url, Arc::clone(d)));
        }
    }
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }
}

/// Dirents read during one search, so the binary searches for the four
/// spellings share their first steps.
struct Memo<'a> {
    zim: &'a Zim,
    seen: HashMap<u32, Arc<RawDirent>>,
}

impl Memo<'_> {
    fn get(&mut self, index: u32) -> Result<Arc<RawDirent>> {
        if let Some(d) = self.seen.get(&index) {
            return Ok(Arc::clone(d));
        }
        let d = Arc::new(self.zim.raw_at(index)?);
        self.seen.insert(index, Arc::clone(&d));
        Ok(d)
    }
}

struct List {
    index: TitleIndex,
    count: u32,
}

impl List {
    /// (URL index, dirent) at position `i`. `keep`: remember it between
    /// searches (binary-search probes only, not the forward scan).
    fn at(&self, memo: &mut Memo<'_>, i: u32, keep: bool) -> Result<(u32, Arc<RawDirent>)> {
        if let Some(hit) = memo.zim.probe_cache(|c| c.get(i)) {
            return Ok(hit);
        }
        let url = match self.index {
            TitleIndex::List { pos, .. } => memo.zim.title_ptr(pos, i)?,
            // Scan never builds a List; URL order is the fallback.
            TitleIndex::Paths | TitleIndex::Scan => i,
        };
        let d = memo.get(url)?;
        if keep {
            memo.zim.probe_cache(|c| c.put(i, url, &d));
        }
        Ok((url, d))
    }

    fn key<'d>(&self, d: &'d RawDirent) -> &'d [u8] {
        match self.index {
            TitleIndex::List { .. } => d.sort_title(),
            TitleIndex::Paths | TitleIndex::Scan => &d.path,
        }
    }

    fn lower_bound(&self, memo: &mut Memo<'_>, ns: u8, key: &[u8]) -> Result<u32> {
        let (mut lo, mut hi) = (0u32, self.count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let (_, d) = self.at(memo, mid, true)?;
            if (d.namespace, self.key(&d)) < (ns, key) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        Ok(lo)
    }
}

/// An archive this small whose front-article list is tiny is searched by
/// reading every content entry (see `TitleIndexKind::Scan`).
pub(crate) const SCAN_MAX_ENTRIES: u32 = 20_000;

/// A candidate: URL index and its dirent.
type Cand = (u32, Arc<RawDirent>);

pub(crate) fn search(zim: &Zim, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
    let query = query.trim();
    let limit = limit.min(MAX_LIMIT);
    if query.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let index = zim.title_index()?;
    let ns = zim.header().content_namespace() as u8;
    let cands = match index {
        TitleIndex::Scan => scan_all(zim, ns, query)?,
        TitleIndex::List { .. } | TitleIndex::Paths => prefix_candidates(zim, index, ns, query, limit)?,
    };
    rank(zim, query, cands, limit)
}

/// Most titles one spelling looks at past its first match.
pub(crate) const MAX_LOOK: usize = 4096;

/// Entries whose title starts with one of the spellings. Errors here (the
/// list itself cannot be read) fail the search.
///
/// The spellings are visited in byte order. Their prefix ranges do not
/// overlap and sort in that same order, so the content entries collected
/// so far always come first in title order. Each spelling is read until
/// `limit` content entries are in hand (redirects in between are kept for
/// when content is scarce), at most `MAX_LOOK` titles. Once `limit`
/// content entries are in hand, a later spelling can only add an exact
/// title, which is the first entry of its range.
fn prefix_candidates(zim: &Zim, index: TitleIndex, ns: u8, query: &str, limit: usize) -> Result<Vec<Cand>> {
    let count = match index {
        TitleIndex::List { count, .. } => count,
        TitleIndex::Paths | TitleIndex::Scan => zim.entry_count(),
    };
    let list = List { index, count };
    let mut memo = Memo { zim, seen: HashMap::new() };
    let mut seen_entries: HashSet<u32> = HashSet::new();
    let mut out = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    for spelling in spellings(query) {
        // Paths: Wikipedia writes spaces as '_', other archives keep them.
        if index == TitleIndex::Paths && spelling.contains(' ') {
            keys.push(spelling.replace(' ', "_"));
        }
        keys.push(spelling);
    }
    keys.sort();
    keys.dedup();
    let mut content = 0usize;
    for key in &keys {
        let key = key.as_bytes();
        let mut i = list.lower_bound(&mut memo, ns, key)?;
        let full_before = content >= limit;
        let mut looked = 0usize;
        while i < count && looked < MAX_LOOK {
            let (url, d) = list.at(&mut memo, i, false)?;
            i += 1;
            looked += 1;
            if d.namespace != ns || !list.key(&d).starts_with(key) {
                break;
            }
            if full_before && list.key(&d) != key {
                break; // only an exact title could still rank in
            }
            if seen_entries.insert(url) {
                if matches!(d.kind, RawKind::Content { .. }) {
                    content += 1;
                }
                out.push((url, d));
            }
            if full_before || content >= limit {
                break;
            }
        }
    }
    Ok(out)
}
/// The file name: the path after its last '/'.
fn file_name(path: &[u8]) -> &[u8] {
    path.rsplit(|&b| b == b'/').next().unwrap_or(path)
}

/// Read every content entry (at most `SCAN_MAX_ENTRIES`) and keep those
/// whose title or file name starts with the query, ignoring case.
fn scan_all(zim: &Zim, ns: u8, query: &str) -> Result<Vec<Cand>> {
    let q = fold(query);
    let n = zim.entry_count();
    let mut i = zim.url_lower_bound(ns, b"")?;
    let end = i.saturating_add(SCAN_MAX_ENTRIES).min(n);
    let mut out = Vec::new();
    while i < end {
        let d = zim.raw_at(i)?;
        if d.namespace != ns {
            break;
        }
        let title = fold(&String::from_utf8_lossy(d.sort_title()));
        let name = fold(&String::from_utf8_lossy(file_name(&d.path)));
        if title.starts_with(&q) || name.starts_with(&q) {
            out.push((i, Arc::new(d)));
        }
        i += 1;
    }
    Ok(out)
}

/// One hit's error that only drops that hit. A read error from the
/// operating system (an unplugged drive) still fails the search.
fn drops_only_this_hit(e: &ZimError) -> bool {
    !matches!(e, ZimError::Io { .. })
}

const EXACT: u8 = 0;
const CONTENT: u8 = 1;
const REDIRECT: u8 = 2;

/// Rank before cutting at the limit:
/// 1. titles equal to the query (ignoring case and `_`), whether the entry
///    is the page or a redirect to it;
/// 2. content entries, in title order;
/// 3. redirects to pages not listed yet, in title order;
/// 4. last, redirects whose title differs from their page's only by case
///    ("United states Army" -> "United States Army").
///
/// Each page appears once. A redirect that cannot be followed is left out.
fn rank(zim: &Zim, query: &str, mut cands: Vec<Cand>, limit: usize) -> Result<Vec<SearchHit>> {
    let q = fold(query);
    let is_exact = |d: &RawDirent| fold(&String::from_utf8_lossy(d.sort_title())) == q;
    cands.sort_by(|a, b| a.1.sort_title().cmp(b.1.sort_title()).then(a.0.cmp(&b.0)));

    let mut hits: Vec<(u8, SearchHit)> = Vec::new();
    // Page (URL index of the content entry) -> position in `hits`.
    let mut page_at: HashMap<u32, usize> = HashMap::new();
    for (url, d) in cands.iter().filter(|(_, d)| matches!(d.kind, RawKind::Content { .. })) {
        if page_at.contains_key(url) {
            continue;
        }
        let entry = match zim.to_entry(*url, d) {
            Ok(e) => e,
            Err(e) if drops_only_this_hit(&e) => continue,
            Err(e) => return Err(e),
        };
        page_at.insert(*url, hits.len());
        hits.push((if is_exact(d) { EXACT } else { CONTENT }, SearchHit { entry, target: None }));
    }

    // Redirects: exact titles first, then the rest in title order, each
    // followed only while the list is not yet full.
    let (exact_redirects, other_redirects): (Vec<&Cand>, Vec<&Cand>) =
        cands.iter().filter(|(_, d)| matches!(d.kind, RawKind::Redirect { .. })).partition(|(_, d)| is_exact(d));
    let mut case_only: Vec<SearchHit> = Vec::new();
    for (url, d) in exact_redirects.into_iter().chain(other_redirects) {
        let exact = is_exact(d);
        if !exact && hits.len() >= limit {
            break;
        }
        let entry = match zim.to_entry(*url, d) {
            Ok(e) => e,
            Err(e) if drops_only_this_hit(&e) => continue,
            Err(e) => return Err(e),
        };
        let target = match zim.resolve(&entry) {
            Ok(t) if matches!(t.kind, EntryKind::Content { .. }) => t,
            Ok(_) => continue,
            Err(e) if drops_only_this_hit(&e) => continue,
            Err(e) => return Err(e),
        };
        if let Some(&at) = page_at.get(&target.index) {
            if exact {
                hits[at].0 = EXACT; // the page itself is listed: it moves up
            }
            continue;
        }
        let same_but_case = fold(&entry.title) == fold(&target.title);
        let hit = SearchHit { entry, target: Some(target) };
        if !exact && same_but_case {
            case_only.push(hit);
            continue;
        }
        page_at.insert(hit.page().index, hits.len());
        hits.push((if exact { EXACT } else { REDIRECT }, hit));
    }
    // Stable: title order is kept within each rank.
    hits.sort_by_key(|(rank, _)| *rank);
    let mut out: Vec<SearchHit> = hits.into_iter().map(|(_, h)| h).collect();
    for h in case_only {
        if out.len() >= limit {
            break;
        }
        if page_at.insert(h.page().index, usize::MAX).is_none() {
            out.push(h);
        }
    }
    out.truncate(limit);
    Ok(out)
}

fn fold(s: &str) -> String {
    s.replace('_', " ").to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dirent::RawKind;

    #[test]
    fn probe_cache_stops_growing_at_its_limits() {
        let small = Arc::new(RawDirent { offset: 0, mime: 0, namespace: b'C', kind: RawKind::Deleted, path: b"p".to_vec(), title: Vec::new() });
        let mut c = ProbeCache::default();
        for i in 0..(PROBE_ENTRIES as u32 + 10) {
            c.put(i, i, &small);
        }
        assert_eq!(c.len(), PROBE_ENTRIES);
        assert_eq!(c.get(3).map(|(u, _)| u), Some(3));
        let big = Arc::new(RawDirent { path: vec![b'x'; PROBE_BYTES], ..(*small).clone() });
        let mut c = ProbeCache::default();
        c.put(1, 1, &big);
        assert_eq!(c.len(), 0);
    }

    #[test]
    fn four_spellings_without_repeats() {
        assert_eq!(spellings("albert einstein"), ["albert einstein", "Albert einstein", "Albert Einstein"]);
        assert_eq!(spellings("ALBERT EINSTEIN"), ["ALBERT EINSTEIN", "Albert Einstein", "albert einstein"]);
        assert_eq!(spellings("Water"), ["Water", "water"]);
        assert_eq!(spellings("école"), ["école", "École"]);
    }
}
