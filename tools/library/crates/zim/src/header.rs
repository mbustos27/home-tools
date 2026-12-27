//! The 80-byte header at offset 0, and the MIME type list.

use crate::error::{Result, ZimError, corrupt};
use crate::source::FileSource;

/// The ZIM magic number, little-endian at offset 0.
pub const MAGIC: u32 = 0x044D_495A;

/// Size of the header in bytes.
pub const HEADER_LEN: u64 = 80;

/// Longest MIME type list this reader will scan.
const MAX_MIME_LIST: u64 = 64 * 1024;

/// The fixed header of a ZIM file, as stored (all integers little-endian).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// Major version: 5 (old namespaces) or 6.
    pub major: u16,
    /// Minor version. 6.1 and later use the new namespace scheme ('C' for content).
    pub minor: u16,
    /// The file's UUID.
    pub uuid: [u8; 16],
    /// Number of directory entries (the length of the URL pointer list).
    pub entry_count: u32,
    /// Number of clusters.
    pub cluster_count: u32,
    /// Offset of the URL pointer list (`entry_count` x u64).
    pub url_ptr_pos: u64,
    /// Offset of the title pointer list (`entry_count` x u32), or `u64::MAX`
    /// when the file has none (ZIM 6.3 files keep their title order only
    /// in `X/listing/titleOrdered/v1`).
    pub title_ptr_pos: u64,
    /// Offset of the cluster pointer list (`cluster_count` x u64).
    pub cluster_ptr_pos: u64,
    /// Offset of the MIME type list.
    pub mime_list_pos: u64,
    /// URL index of the main page entry, if any. In real files this is
    /// usually the `W/mainPage` redirect, not the page itself.
    pub main_page: Option<u32>,
    /// URL index of the layout page, if any (unused by modern files).
    pub layout_page: Option<u32>,
    /// Offset of the 16-byte MD5 checksum (not verified by this crate).
    pub checksum_pos: u64,
}

fn le16(b: &[u8; 80], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn le32(b: &[u8; 80], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn le64(b: &[u8; 80], o: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[o..o + 8]);
    u64::from_le_bytes(a)
}

impl Header {
    /// Parse the 80 header bytes. Checks the magic number and the version only.
    pub(crate) fn parse(b: &[u8; 80]) -> Result<Header> {
        let magic = le32(b, 0);
        if magic != MAGIC {
            return Err(ZimError::NotZim { found: magic });
        }
        let major = le16(b, 4);
        let minor = le16(b, 6);
        if major != 5 && major != 6 {
            return Err(ZimError::UnsupportedVersion { major, minor });
        }
        let mut uuid = [0u8; 16];
        uuid.copy_from_slice(&b[8..24]);
        let opt = |v: u32| (v != u32::MAX).then_some(v);
        Ok(Header {
            major,
            minor,
            uuid,
            entry_count: le32(b, 24),
            cluster_count: le32(b, 28),
            url_ptr_pos: le64(b, 32),
            title_ptr_pos: le64(b, 40),
            cluster_ptr_pos: le64(b, 48),
            mime_list_pos: le64(b, 56),
            main_page: opt(le32(b, 64)),
            layout_page: opt(le32(b, 68)),
            checksum_pos: le64(b, 72),
        })
    }

    /// True for 6.1 and later: content lives in namespace 'C', not 'A'.
    pub fn uses_new_namespaces(&self) -> bool {
        self.major >= 6 && self.minor >= 1
    }

    /// The namespace holding readable content: 'C' (new scheme) or 'A' (old).
    pub fn content_namespace(&self) -> char {
        if self.uses_new_namespaces() { 'C' } else { 'A' }
    }

    /// True when the header points at a title pointer list.
    pub fn has_title_list(&self) -> bool {
        self.title_ptr_pos != u64::MAX
    }

    /// Check every position and count against the file length, so later
    /// reads of the pointer lists cannot run off the end.
    pub(crate) fn check_against(&self, len: u64) -> Result<()> {
        let n = u64::from(self.entry_count);
        list_fits("URL pointer list", self.url_ptr_pos, n, 8, len)?;
        list_fits("cluster pointer list", self.cluster_ptr_pos, u64::from(self.cluster_count), 8, len)?;
        if self.has_title_list() {
            list_fits("title pointer list", self.title_ptr_pos, n, 4, len)?;
        }
        if self.mime_list_pos < HEADER_LEN || self.mime_list_pos >= len {
            return Err(corrupt(format!("the MIME type list is said to start at {}, outside the file ({len} bytes)", self.mime_list_pos), 56));
        }
        // A checksum position inside the file but with no room for the
        // 16-byte checksum means the file was cut short.
        if self.checksum_pos >= HEADER_LEN && self.checksum_pos.saturating_add(16) > len {
            return Err(corrupt(format!("the checksum is said to sit at {} but the file ends at {len} (cut short?)", self.checksum_pos), 72));
        }
        Ok(())
    }

    /// Where the cluster area ends at the latest: the checksum, or the end
    /// of the file when there is no checksum.
    pub(crate) fn area_end(&self, len: u64) -> u64 {
        if self.checksum_pos >= HEADER_LEN && self.checksum_pos <= len { self.checksum_pos } else { len }
    }
}

fn list_fits(what: &str, pos: u64, count: u64, width: u64, len: u64) -> Result<()> {
    // count <= u32::MAX and width <= 8, so the product cannot overflow.
    let end = pos.checked_add(count * width);
    if count > 0 && (pos < HEADER_LEN || end.is_none_or(|e| e > len)) {
        return Err(corrupt(format!("{what}: {count} entries of {width} bytes from offset {pos} do not fit in the file ({len} bytes)"), pos));
    }
    Ok(())
}

/// Read the NUL-separated MIME list, ended by an empty string.
pub(crate) fn read_mime_list(src: &FileSource, pos: u64) -> Result<Vec<String>> {
    let n = src.len().saturating_sub(pos).min(MAX_MIME_LIST);
    let buf = src.read_vec(pos, n, "MIME type list")?;
    let mut out = Vec::new();
    let mut start = 0;
    while let Some(rel) = buf[start..].iter().position(|&b| b == 0) {
        if rel == 0 {
            return Ok(out);
        }
        out.push(String::from_utf8_lossy(&buf[start..start + rel]).into_owned());
        start += rel + 1;
    }
    Err(corrupt(format!("the MIME type list has no end marker within {n} bytes"), pos))
}
