//! The one error type. Every variant says what went wrong and where.

use std::io;

/// Everything that can go wrong while reading a ZIM file.
///
/// A ZIM file is untrusted input: a damaged or hostile file gives one of
/// these errors, never a panic, a hang or an unbounded allocation.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ZimError {
    /// The operating system could not read the file.
    #[error("could not read {what}: {source}")]
    Io {
        /// What was being read, and where.
        what: String,
        /// The underlying error.
        #[source]
        source: io::Error,
    },
    /// The first four bytes are not the ZIM magic number.
    #[error("not a ZIM file: magic number {found:#010x} at offset 0 (a ZIM file starts with 0x044d495a)")]
    NotZim {
        /// The four bytes found, read little-endian.
        found: u32,
    },
    /// A major version this reader does not handle.
    #[error("unsupported ZIM version {major}.{minor} (this reader handles major versions 5 and 6)")]
    UnsupportedVersion {
        /// Major version from the header.
        major: u16,
        /// Minor version from the header.
        minor: u16,
    },
    /// The file contradicts itself or the format.
    #[error("corrupt ZIM file at offset {offset}: {what}")]
    Corrupt {
        /// What is wrong.
        what: String,
        /// The file offset where the problem was found.
        offset: u64,
    },
    /// Something is larger than this reader is willing to hold in memory.
    #[error("{what} is {size} bytes, over the limit of {limit} bytes")]
    TooLarge {
        /// What was too large, and where.
        what: String,
        /// Its size (or at least this much, when decoding stopped early).
        size: u64,
        /// The limit in force (see `ZimOptions`).
        limit: u64,
    },
    /// A cluster uses a compression this reader does not decode
    /// (zlib = 2 and bzip2 = 3 are deprecated and not supported).
    #[error("cluster {cluster} at offset {offset}: unsupported compression type {kind}")]
    UnsupportedCompression {
        /// Cluster number.
        cluster: u32,
        /// File offset of the cluster.
        offset: u64,
        /// The compression nibble found.
        kind: u8,
    },
    /// The compressed data of a cluster could not be decoded.
    #[error("cluster {cluster} at offset {offset}: {detail}")]
    Decompress {
        /// Cluster number.
        cluster: u32,
        /// File offset of the cluster.
        offset: u64,
        /// What the decoder reported.
        detail: String,
    },
    /// An entry index past the end of the URL pointer list.
    #[error("entry {index} does not exist (the file has {count} entries)")]
    EntryOutOfRange {
        /// The index asked for.
        index: u32,
        /// The number of entries in the file.
        count: u32,
    },
    /// A redirect points at an entry that does not exist.
    #[error("entry {from} redirects to entry {target}, which does not exist (the file has {count} entries)")]
    DanglingRedirect {
        /// The redirect entry.
        from: u32,
        /// The index it points to.
        target: u32,
        /// The number of entries in the file.
        count: u32,
    },
    /// Following redirects did not reach content within the hop limit.
    #[error("redirects starting at entry {start} did not reach content within {hops} steps (a loop or a chain too long)")]
    RedirectLoop {
        /// The entry the chain started at.
        start: u32,
        /// The hop limit.
        hops: u32,
    },
    /// The entry has no content to read (a link target or a deleted entry).
    #[error("entry {index} ({path}) is a {kind} and has no content")]
    NotContent {
        /// The entry index.
        index: u32,
        /// Its path.
        path: String,
        /// "link target" or "deleted entry".
        kind: &'static str,
    },
}

/// Result with [`ZimError`].
pub type Result<T> = std::result::Result<T, ZimError>;

pub(crate) fn corrupt(what: impl Into<String>, offset: u64) -> ZimError {
    ZimError::Corrupt { what: what.into(), offset }
}
