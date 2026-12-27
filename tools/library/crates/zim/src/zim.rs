//! The reader itself.

use crate::cache::{CacheStats, ClusterCache};
use crate::cluster::{self, Compression, DecodeError, Info};
use crate::dirent::{self, RawDirent, RawKind};
use crate::error::{Result, ZimError, corrupt};
use crate::header::{self, HEADER_LEN, Header};
use crate::search;
use crate::source::{FileSource, Span};
use crate::xz;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// Most redirects followed before giving up.
pub const MAX_REDIRECTS: u32 = 10;
/// Most metadata keys listed by [`Zim::metadata_keys`].
const MAX_METADATA_KEYS: usize = 4096;

/// Memory limits. The defaults suit any real ZIM file; lower them to test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZimOptions {
    /// Most decompressed clusters kept (default 8).
    pub cache_clusters: usize,
    /// Most decompressed bytes kept in the cache (default 64 MiB).
    pub cache_bytes: usize,
    /// Largest decompressed cluster accepted (default 128 MiB; libzim
    /// writes clusters of about 2 MiB). xz decoding can hold about three
    /// times this while it runs.
    pub max_cluster_bytes: usize,
    /// Largest single blob returned by [`Zim::read`] (default 512 MiB).
    /// Larger blobs (the Xapian full-text index is several GB) give
    /// [`ZimError::TooLarge`].
    pub max_blob_bytes: u64,
}

impl Default for ZimOptions {
    fn default() -> Self {
        ZimOptions { cache_clusters: 8, cache_bytes: 64 * 1024 * 1024, max_cluster_bytes: 128 * 1024 * 1024, max_blob_bytes: 512 * 1024 * 1024 }
    }
}

/// What an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntryKind {
    /// Content stored in blob `blob` of cluster `cluster`.
    Content {
        /// Cluster number.
        cluster: u32,
        /// Blob number within the cluster.
        blob: u32,
    },
    /// A redirect to the entry with URL index `target`.
    Redirect {
        /// URL index of the target.
        target: u32,
    },
    /// A link target (old format; no content).
    LinkTarget,
    /// A deleted entry (old format; no content).
    Deleted,
}

/// One directory entry.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Entry {
    /// Position in the URL-ordered list.
    pub index: u32,
    /// Namespace: 'C' content, 'M' metadata, 'W' well-known, 'X' indexes
    /// (new scheme); 'A' articles, 'I' images, '-' other (old scheme).
    pub namespace: char,
    /// Path within the namespace (invalid UTF-8 is replaced).
    pub path: String,
    /// Title; the path when the file stores no title.
    pub title: String,
    /// MIME type, for content entries.
    pub mime: Option<String>,
    /// Content, redirect, link target or deleted.
    pub kind: EntryKind,
}

impl Entry {
    /// True for a redirect.
    pub fn is_redirect(&self) -> bool {
        matches!(self.kind, EntryKind::Redirect { .. })
    }
}

/// One title-search result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    /// The entry whose title matched (a content entry or a redirect).
    pub entry: Entry,
    /// For a redirect: the content entry it leads to. `None` for a content
    /// entry. Redirects that cannot be followed are left out of the results.
    pub target: Option<Entry>,
}

impl SearchHit {
    /// The page to open: the redirect's target, or the entry itself.
    pub fn page(&self) -> &Entry {
        self.target.as_ref().unwrap_or(&self.entry)
    }
}

/// Where title search looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleIndexKind {
    /// `X/listing/titleOrdered/v1`: front articles only (and redirects to
    /// them), as kiwix uses for suggestions. ZIM 6.1+.
    FrontArticles,
    /// The header's title pointer list or `X/listing/titleOrdered/v0`: all
    /// entries, filtered to the content namespace while searching.
    AllEntries,
    /// No usable title list: the URL list is searched by path, with spaces
    /// in the query turned into underscores.
    Paths,
    /// A small archive (at most 20,000 entries) whose front-article list
    /// is tiny (the zimgit libraries list only "home"): every content entry
    /// is read and matched, ignoring case, on its title or on its file name
    /// (the path after the last '/'), so "water" finds "files/Water (1).pdf".
    Scan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TitleIndex {
    List { pos: u64, count: u32, kind: TitleIndexKind },
    Paths,
    Scan,
}

/// A front-article list is "tiny", and not used, when it holds fewer than
/// this many entries and under 1 % of all entries.
pub(crate) const TINY_FRONT_LIST: u32 = 1000;

/// An open ZIM file. Cheap to open (reads the header and the MIME list
/// only), `Send + Sync`, and read-only.
#[derive(Debug)]
pub struct Zim {
    src: FileSource,
    path: PathBuf,
    header: Header,
    mimes: Vec<String>,
    options: ZimOptions,
    area_end: u64,
    cache: Mutex<ClusterCache>,
    titles: Mutex<Option<TitleIndex>>,
    probe: Mutex<search::ProbeCache>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic elsewhere cannot leave these in a broken state: the cache only
    // holds whole clusters and the title index is a plain value.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Zim {
    /// Open with the default limits.
    pub fn open(path: impl AsRef<Path>) -> Result<Zim> {
        Self::open_with(path, ZimOptions::default())
    }

    /// Open with chosen limits. Reads the header and the MIME list only.
    pub fn open_with(path: impl AsRef<Path>, options: ZimOptions) -> Result<Zim> {
        let path = path.as_ref();
        let src = FileSource::open(path)?;
        let len = src.len();
        if len >= 4 {
            let magic = src.read_u32(0, "magic number")?;
            if magic != header::MAGIC {
                return Err(ZimError::NotZim { found: magic });
            }
        }
        if len < HEADER_LEN {
            return Err(corrupt(format!("the file is {len} bytes, shorter than the 80-byte header"), 0));
        }
        let mut hb = [0u8; 80];
        src.read_at(0, &mut hb, "header")?;
        let header = Header::parse(&hb)?;
        header.check_against(len)?;
        let mimes = header::read_mime_list(&src, header.mime_list_pos)?;
        let area_end = header.area_end(len);
        Ok(Zim {
            src,
            path: path.to_path_buf(),
            header,
            mimes,
            options,
            area_end,
            cache: Mutex::new(ClusterCache::new(options.cache_clusters, options.cache_bytes)),
            titles: Mutex::new(None),
            probe: Mutex::new(search::ProbeCache::default()),
        })
    }

    /// The file this reader has open.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The file size in bytes, as seen when it was opened.
    pub fn file_size(&self) -> u64 {
        self.src.len()
    }

    /// The header.
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// The UUID from the header.
    pub fn uuid(&self) -> [u8; 16] {
        self.header.uuid
    }

    /// The number of directory entries.
    pub fn entry_count(&self) -> u32 {
        self.header.entry_count
    }

    /// The MIME type list.
    pub fn mime_types(&self) -> &[String] {
        &self.mimes
    }

    /// The limits in force.
    pub fn options(&self) -> ZimOptions {
        self.options
    }

    /// Cluster cache counters.
    pub fn cache_stats(&self) -> CacheStats {
        lock(&self.cache).stats()
    }

    // ----- entries -------------------------------------------------------

    fn url_ptr(&self, index: u32) -> Result<u64> {
        let count = self.header.entry_count;
        if index >= count {
            return Err(ZimError::EntryOutOfRange { index, count });
        }
        let at = self.header.url_ptr_pos + 8 * u64::from(index);
        let off = self.src.read_u64(at, "URL pointer")?;
        if off < HEADER_LEN || off >= self.src.len() {
            return Err(corrupt(format!("URL pointer {index} points to offset {off}, outside the file ({} bytes)", self.src.len()), at));
        }
        Ok(off)
    }

    pub(crate) fn raw_at(&self, index: u32) -> Result<RawDirent> {
        let off = self.url_ptr(index)?;
        dirent::read(&self.src, off)
    }

    pub(crate) fn to_entry(&self, index: u32, raw: &RawDirent) -> Result<Entry> {
        let kind = match raw.kind {
            RawKind::Content { cluster, blob } => EntryKind::Content { cluster, blob },
            RawKind::Redirect { target } => EntryKind::Redirect { target },
            RawKind::LinkTarget => EntryKind::LinkTarget,
            RawKind::Deleted => EntryKind::Deleted,
        };
        let mime = match kind {
            EntryKind::Content { .. } => {
                let m = self
                    .mimes
                    .get(usize::from(raw.mime))
                    .ok_or_else(|| corrupt(format!("entry {index} has MIME index {} but the list has {} types", raw.mime, self.mimes.len()), raw.offset))?;
                Some(m.clone())
            }
            _ => None,
        };
        let path = String::from_utf8_lossy(&raw.path).into_owned();
        let title = String::from_utf8_lossy(raw.sort_title()).into_owned();
        Ok(Entry { index, namespace: char::from(raw.namespace), path, title, mime, kind })
    }

    /// The entry at a position in the URL-ordered list.
    pub fn entry_at(&self, index: u32) -> Result<Entry> {
        let raw = self.raw_at(index)?;
        self.to_entry(index, &raw)
    }

    /// First URL index whose (namespace, path) is not below the key.
    pub(crate) fn url_lower_bound(&self, ns: u8, key: &[u8]) -> Result<u32> {
        let (mut lo, mut hi) = (0u32, self.header.entry_count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let raw = self.raw_at(mid)?;
            if (raw.namespace, raw.path.as_slice()) < (ns, key) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        Ok(lo)
    }

    fn find_path(&self, ns: u8, path: &[u8]) -> Result<Option<(u32, RawDirent)>> {
        let i = self.url_lower_bound(ns, path)?;
        if i >= self.header.entry_count {
            return Ok(None);
        }
        let raw = self.raw_at(i)?;
        if raw.namespace == ns && raw.path == path { Ok(Some((i, raw))) } else { Ok(None) }
    }

    /// The entry at `namespace`/`path`, by binary search of the URL list.
    pub fn entry_by_path(&self, namespace: char, path: &str) -> Result<Option<Entry>> {
        let Ok(ns) = u8::try_from(namespace) else {
            return Ok(None);
        };
        match self.find_path(ns, path.as_bytes())? {
            Some((i, raw)) => Ok(Some(self.to_entry(i, &raw)?)),
            None => Ok(None),
        }
    }

    /// The entry at `path` in the content namespace: 'C', then 'A'.
    pub fn content_by_path(&self, path: &str) -> Result<Option<Entry>> {
        if let Some(e) = self.entry_by_path('C', path)? {
            return Ok(Some(e));
        }
        self.entry_by_path('A', path)
    }

    /// Follow redirects (at most [`MAX_REDIRECTS`]) to a non-redirect entry.
    pub fn resolve(&self, entry: &Entry) -> Result<Entry> {
        let mut cur = entry.clone();
        for _ in 0..MAX_REDIRECTS {
            let EntryKind::Redirect { target } = cur.kind else {
                return Ok(cur);
            };
            let count = self.header.entry_count;
            if target >= count {
                return Err(ZimError::DanglingRedirect { from: cur.index, target, count });
            }
            cur = self.entry_at(target)?;
        }
        if cur.is_redirect() {
            return Err(ZimError::RedirectLoop { start: entry.index, hops: MAX_REDIRECTS });
        }
        Ok(cur)
    }

    /// The content of an entry, redirects followed.
    pub fn read(&self, entry: &Entry) -> Result<Vec<u8>> {
        let target = self.resolve(entry)?;
        match target.kind {
            EntryKind::Content { cluster, blob } => self.blob(cluster, blob),
            EntryKind::LinkTarget => Err(ZimError::NotContent { index: target.index, path: target.path, kind: "link target" }),
            EntryKind::Deleted => Err(ZimError::NotContent { index: target.index, path: target.path, kind: "deleted entry" }),
            EntryKind::Redirect { .. } => Err(ZimError::RedirectLoop { start: entry.index, hops: MAX_REDIRECTS }),
        }
    }

    /// The main page, redirects followed: the header's main page if set,
    /// else `W/mainPage`, else `None`.
    pub fn main_page(&self) -> Result<Option<Entry>> {
        let start = match self.header.main_page {
            Some(i) => self.entry_at(i)?,
            None => match self.entry_by_path('W', "mainPage")? {
                Some(e) => e,
                None => return Ok(None),
            },
        };
        Ok(Some(self.resolve(&start)?))
    }

    // ----- metadata ------------------------------------------------------

    /// Raw bytes of metadata entry `M/<key>` (for binary values such as
    /// `Illustration_48x48@1`).
    pub fn metadata_bytes(&self, key: &str) -> Result<Option<Vec<u8>>> {
        match self.entry_by_path('M', key)? {
            Some(e) => Ok(Some(self.read(&e)?)),
            None => Ok(None),
        }
    }

    /// Text metadata `M/<key>` ("Title", "Language", "License", ...), with
    /// invalid UTF-8 replaced. `Ok(None)` when the key is absent.
    pub fn metadata(&self, key: &str) -> Result<Option<String>> {
        Ok(self.metadata_bytes(key)?.map(|b| String::from_utf8_lossy(&b).into_owned()))
    }

    /// The names of all metadata entries (at most 4096).
    pub fn metadata_keys(&self) -> Result<Vec<String>> {
        let mut i = self.url_lower_bound(b'M', b"")?;
        let mut out = Vec::new();
        while i < self.header.entry_count && out.len() < MAX_METADATA_KEYS {
            let raw = self.raw_at(i)?;
            if raw.namespace != b'M' {
                break;
            }
            out.push(String::from_utf8_lossy(&raw.path).into_owned());
            i += 1;
        }
        Ok(out)
    }

    // ----- clusters ------------------------------------------------------

    fn cluster_range(&self, c: u32) -> Result<(u64, u64)> {
        let count = self.header.cluster_count;
        if c >= count {
            return Err(corrupt(format!("cluster {c} asked for but the file has {count} clusters"), self.header.cluster_ptr_pos));
        }
        let at = self.header.cluster_ptr_pos + 8 * u64::from(c);
        let start = self.src.read_u64(at, "cluster pointer")?;
        let end = if c + 1 < count { self.src.read_u64(at + 8, "cluster pointer")? } else { self.area_end };
        if start < HEADER_LEN || start >= end || end > self.src.len() {
            return Err(corrupt(format!("cluster {c} would span {start}..{end}, which is not a run inside the file ({} bytes)", self.src.len()), at));
        }
        Ok((start, end))
    }

    fn cluster_info(&self, c: u32, start: u64) -> Result<Info> {
        let byte = self.src.read_u8(start, "cluster info byte")?;
        cluster::parse_info(byte).map_err(|kind| ZimError::UnsupportedCompression { cluster: c, offset: start, kind })
    }

    /// Absolute offset and size of a blob in an uncompressed cluster, read
    /// with three small reads (the cluster is never loaded whole).
    fn plain_blob_location(&self, c: u32, start: u64, end: u64, info: Info, blob: u32) -> Result<(u64, u64)> {
        let osz = info.offset_size();
        let data = start + 1;
        let data_len = end - data;
        let read_off =
            |at: u64| -> Result<u64> { if osz == 8 { self.src.read_u64(at, "blob offset") } else { self.src.read_u32(at, "blob offset").map(u64::from) } };
        let bad = |what: String| corrupt(format!("cluster {c}: {what}"), start);
        if data_len < osz {
            return Err(bad(format!("{data_len} bytes, too few for a blob table")));
        }
        let first = read_off(data)?;
        let count = cluster::blob_count(first, osz, data_len).map_err(bad)?;
        if u64::from(blob) >= count {
            return Err(bad(format!("blob {blob} asked for but the cluster has {count} blobs")));
        }
        let at = data + u64::from(blob) * osz;
        let (b0, b1) = (read_off(at)?, read_off(at + osz)?);
        cluster::check_blob(blob, b0, b1, first, data_len).map_err(bad)?;
        Ok((data + b0, b1 - b0))
    }

    fn decompressed(&self, c: u32, start: u64, end: u64, info: Info) -> Result<Arc<Vec<u8>>> {
        if let Some(d) = lock(&self.cache).get(c) {
            return Ok(d);
        }
        let span = Span { file: &self.src, start: start + 1, len: end - start - 1 };
        let max = self.options.max_cluster_bytes;
        let out = match info.compression {
            Compression::Zstd => cluster::zstd(&span, info, max),
            Compression::Xz => xz::decompress(&span, max),
            Compression::None => Err(DecodeError::Bad("not compressed".into())),
        };
        let data = out.map_err(|e| match e {
            DecodeError::Bad(detail) => ZimError::Decompress { cluster: c, offset: start, detail },
            DecodeError::TooLarge(size) => ZimError::TooLarge { what: format!("cluster {c} at offset {start}, decompressed,"), size, limit: max as u64 },
            DecodeError::Read(e) => e,
        })?;
        // Only a cluster that decoded completely is ever cached.
        let data = Arc::new(data);
        lock(&self.cache).insert(c, Arc::clone(&data));
        Ok(data)
    }

    fn check_blob_size(&self, c: u32, blob: u32, size: u64) -> Result<()> {
        if size > self.options.max_blob_bytes {
            return Err(ZimError::TooLarge { what: format!("blob {blob} of cluster {c}"), size, limit: self.options.max_blob_bytes });
        }
        Ok(())
    }

    fn blob(&self, c: u32, blob: u32) -> Result<Vec<u8>> {
        let (start, end) = self.cluster_range(c)?;
        let info = self.cluster_info(c, start)?;
        if info.compression == Compression::None {
            let (at, size) = self.plain_blob_location(c, start, end, info, blob)?;
            self.check_blob_size(c, blob, size)?;
            return self.src.read_vec(at, size, "blob");
        }
        let data = self.decompressed(c, start, end, info)?;
        let bytes = cluster::blob_slice(&data, info, blob).map_err(|what| corrupt(format!("cluster {c}: {what}"), start))?;
        self.check_blob_size(c, blob, bytes.len() as u64)?;
        Ok(bytes.to_vec())
    }

    // ----- title search --------------------------------------------------

    /// A title listing stored as an entry in `X`, usable only when its
    /// cluster is uncompressed (it is then read in place, never loaded).
    fn listing(&self, path: &str, kind: TitleIndexKind) -> Result<Option<TitleIndex>> {
        let Some((_, raw)) = self.find_path(b'X', path.as_bytes())? else {
            return Ok(None);
        };
        let RawKind::Content { cluster, blob } = raw.kind else {
            return Ok(None);
        };
        let (start, end) = self.cluster_range(cluster)?;
        let info = self.cluster_info(cluster, start)?;
        if info.compression != Compression::None {
            return Ok(None);
        }
        let (pos, size) = self.plain_blob_location(cluster, start, end, info, blob)?;
        let count = size / 4;
        if !size.is_multiple_of(4) || count > u64::from(self.header.entry_count) {
            return Err(corrupt(format!("X/{path} is {size} bytes: not a list of at most {} 4-byte entry numbers", self.header.entry_count), pos));
        }
        Ok(Some(TitleIndex::List {
            pos,
            // count <= entry_count, a u32.
            count: u32::try_from(count).unwrap_or(0),
            kind,
        }))
    }

    pub(crate) fn title_index(&self) -> Result<TitleIndex> {
        if let Some(t) = *lock(&self.titles) {
            return Ok(t);
        }
        // Only a successful discovery is remembered; an error is retried.
        let t = self.find_title_index()?;
        *lock(&self.titles) = Some(t);
        Ok(t)
    }

    fn find_title_index(&self) -> Result<TitleIndex> {
        let n = self.header.entry_count;
        if self.header.uses_new_namespaces()
            && let Some(t) = self.listing("listing/titleOrdered/v1", TitleIndexKind::FrontArticles)?
        {
            let TitleIndex::List { count, .. } = t else { return Ok(t) };
            let tiny = count < TINY_FRONT_LIST && u64::from(count) * 100 < u64::from(n);
            if !tiny {
                return Ok(t);
            }
            if n <= search::SCAN_MAX_ENTRIES {
                return Ok(TitleIndex::Scan);
            }
        }
        if self.header.has_title_list() {
            return Ok(TitleIndex::List { pos: self.header.title_ptr_pos, count: self.header.entry_count, kind: TitleIndexKind::AllEntries });
        }
        if let Some(t) = self.listing("listing/titleOrdered/v0", TitleIndexKind::AllEntries)? {
            return Ok(t);
        }
        Ok(TitleIndex::Paths)
    }

    /// Which list title search uses in this file.
    pub fn title_index_kind(&self) -> Result<TitleIndexKind> {
        Ok(match self.title_index()? {
            TitleIndex::List { kind, .. } => kind,
            TitleIndex::Paths => TitleIndexKind::Paths,
            TitleIndex::Scan => TitleIndexKind::Scan,
        })
    }

    pub(crate) fn probe_cache<T>(&self, f: impl FnOnce(&mut search::ProbeCache) -> T) -> T {
        f(&mut lock(&self.probe))
    }

    /// URL index stored at position `i` of a title list.
    pub(crate) fn title_ptr(&self, pos: u64, i: u32) -> Result<u32> {
        let at = pos + 4 * u64::from(i);
        let u = self.src.read_u32(at, "title pointer")?;
        if u >= self.header.entry_count {
            return Err(corrupt(format!("title pointer {i} names entry {u} but the file has {} entries", self.header.entry_count), at));
        }
        Ok(u)
    }

    /// Prefix search of titles in the content namespace.
    ///
    /// Looks up the query (trimmed) as typed, with its first letter
    /// upper-cased, with every word capitalised (rest lower-cased), and all
    /// lower-case. Each spelling is read in title order until `limit`
    /// content entries are found, at most 4096 titles past its first match.
    /// The hits are then ranked, not kept in the order tried:
    /// 1. titles equal to the query, ignoring case and `_` (a page that an
    ///    exact redirect leads to moves up here as itself);
    /// 2. content entries, in title order;
    /// 3. redirects to pages not listed yet, in title order;
    /// 4. last, redirects whose title differs from their page's only by case.
    ///
    /// Each page appears once. A hit that cannot be read (a redirect that
    /// leads nowhere, a corrupt entry) is left out; an operating-system read
    /// error fails the search. At most `limit` hits (capped at 1000).
    /// See [`TitleIndexKind`] for which list is searched. Full-text search is
    /// not supported.
    pub fn search_titles(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        search::search(self, query, limit)
    }
}
