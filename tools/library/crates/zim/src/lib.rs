//! A read-only reader for ZIM files, the format of offline Wikipedia and
//! other Kiwix wikis. Pure Rust: no GUI, no network, no other program
//! (kiwix-serve is not needed). Nothing in this crate writes to any file.
//!
//! # API
//!
//! ```no_run
//! use library_zim::Zim;
//! # fn main() -> library_zim::Result<()> {
//! let zim = Zim::open("wikipedia_en_all_nopic.zim")?; // header + MIME list only
//! println!("{:?}", zim.metadata("Title")?);           // Some("Wikipedia")
//! if let Some(page) = zim.main_page()? {               // redirects followed
//!     let html = zim.read(&page)?;
//! }
//! for hit in zim.search_titles("einstein", 10)? {      // title prefix search
//!     println!("{} -> {}", hit.entry.title, hit.page().path);
//! }
//! let e = zim.content_by_path("Albert_Einstein")?;     // 'C', then 'A'
//! # Ok(()) }
//! ```
//!
//! - [`Zim::open`] / [`Zim::open_with`] ([`ZimOptions`] sets the limits)
//! - [`Zim::header`], [`Zim::uuid`], [`Zim::entry_count`], [`Zim::mime_types`]
//! - [`Zim::metadata`], [`Zim::metadata_bytes`], [`Zim::metadata_keys`]
//! - [`Zim::main_page`]
//! - [`Zim::entry_at`], [`Zim::entry_by_path`], [`Zim::content_by_path`]
//! - [`Zim::resolve`] (at most [`MAX_REDIRECTS`] hops), [`Zim::read`]
//! - [`Zim::search_titles`] returning [`SearchHit`]s,
//!   [`Zim::title_index_kind`]
//! - [`Zim::cache_stats`]
//!
//! [`Zim`] is `Send + Sync`: reads are positional, the cluster cache sits
//! behind a mutex, and decompression happens outside the lock.
//!
//! # Format notes (checked against real 2024-2026 Kiwix files)
//!
//! - Major 5 and 6. From 6.1 content is in namespace 'C' and metadata in
//!   'M'; before that articles are 'A', images 'I', metadata 'M'.
//! - The header's main page is usually the `W/mainPage` redirect, so
//!   [`Zim::main_page`] follows redirects.
//! - ZIM 6.3 files have no title pointer list in the header
//!   (`titlePtrPos = u64::MAX`); title order lives in the entry
//!   `X/listing/titleOrdered/v1` (front articles only) in an uncompressed
//!   cluster (77 MB for English Wikipedia; read in place). ZIM 6.2 files
//!   have both: the header list is the `X/listing/titleOrdered/v0` blob.
//!   Search uses v1, else the header list, else v0, else the URL list by
//!   path. The zimgit libraries list a single front article ("home") in
//!   v1; a list that small (under 1000 entries and under 1 % of all) is
//!   not used, and an archive of at most 20,000 entries is then searched by
//!   reading every content entry's title and file name.
//! - The last cluster does not end at the checksum: the title listing and
//!   the directory entries follow the clusters. Cluster ends are therefore
//!   only upper bounds; zstd decoding stops at the end of the frame and xz
//!   decoding at the end of the xz stream.
//!
//! # Limits (the file is untrusted)
//!
//! Every offset and length is checked against the file size and a corrupt
//! file gives a [`ZimError`] saying what and where; nothing panics, loops
//! forever or allocates without bound:
//! - opening reads 80 bytes plus a MIME list of at most 64 KiB;
//! - pointer lists are never loaded: lookups binary-search with small reads
//!   (a 49 GB Wikipedia has about 20 million entries);
//! - a path or title is at most 64 KiB;
//! - a decompressed cluster is at most [`ZimOptions::max_cluster_bytes`]
//!   (128 MiB); an xz stream is walked first (through a 64 KiB window) and
//!   refused before decoding if its chunks announce more, or if it has more
//!   than one LZMA2 chunk per 4 KiB of that limit;
//! - memory while decoding is not covered by the cache limits: one zstd
//!   read holds up to about 2 x max_cluster_bytes (window and output),
//!   one xz read about 3 x (dictionary, block and output), and each thread
//!   reading at the same time holds its own;
//! - a blob returned by [`Zim::read`] is at most
//!   [`ZimOptions::max_blob_bytes`] (512 MiB); uncompressed clusters are
//!   read in place, never whole;
//! - the cache holds at most 8 clusters and 64 MiB by default, and only
//!   clusters that decoded completely; title search also keeps the entries
//!   its binary searches visit (at most 8192 entries and 4 MiB), so later
//!   searches skip the first dozen random reads;
//! - at most 10 redirect hops; a loop is [`ZimError::RedirectLoop`];
//! - decoder panics on malformed data are caught and reported as errors.
//!
//! # Not supported
//!
//! - Full-text search (it needs the Xapian index `X/fulltext/xapian`).
//!   [`Zim::search_titles`] matches title prefixes only.
//! - The MD5 checksum is not verified (the library's `verify` covers file
//!   integrity).
//! - zlib (2) and bzip2 (3) clusters, deprecated long ago, give
//!   [`ZimError::UnsupportedCompression`]; xz with filters other than plain
//!   LZMA2; zstd dictionaries or skippable frames.
//! - Title listings stored in a compressed cluster (search falls back to
//!   the next source).
//! - Extra dirent parameters (skipped), and writing anything.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod cache;
mod cluster;
mod dirent;
mod error;
mod header;
mod search;
mod source;
mod xz;
mod zim;

pub use cache::CacheStats;
pub use error::{Result, ZimError};
pub use header::{HEADER_LEN, Header, MAGIC};
pub use zim::{Entry, EntryKind, MAX_REDIRECTS, SearchHit, TitleIndexKind, Zim, ZimOptions};

#[cfg(test)]
mod send_sync {
    fn assert_send_sync<T: Send + Sync>() {}
    #[test]
    fn zim_is_send_and_sync() {
        assert_send_sync::<super::Zim>();
    }
}
