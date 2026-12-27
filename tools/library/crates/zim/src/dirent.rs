//! Directory entries ("dirents"): the record each URL pointer leads to.

use crate::error::{Result, corrupt};
use crate::source::FileSource;

/// Longest path or title accepted, in bytes (without the NUL).
pub(crate) const MAX_STRING: usize = 64 * 1024;
/// First read size: enough for nearly every real entry.
const FIRST_READ: u64 = 512;
/// The largest a dirent can be: fixed part, two strings and their NULs.
/// Extra parameters are not read (nothing uses them).
const MAX_DIRENT: u64 = 16 + 2 * (MAX_STRING as u64 + 1);

pub(crate) const MIME_REDIRECT: u16 = 0xFFFF;
pub(crate) const MIME_LINKTARGET: u16 = 0xFFFE;
pub(crate) const MIME_DELETED: u16 = 0xFFFD;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RawKind {
    Content { cluster: u32, blob: u32 },
    Redirect { target: u32 },
    LinkTarget,
    Deleted,
}

#[derive(Debug, Clone)]
pub(crate) struct RawDirent {
    pub(crate) offset: u64,
    pub(crate) mime: u16,
    pub(crate) namespace: u8,
    pub(crate) kind: RawKind,
    pub(crate) path: Vec<u8>,
    pub(crate) title: Vec<u8>,
}

impl RawDirent {
    /// The title as sorted in the title lists: the path when the title is empty.
    pub(crate) fn sort_title(&self) -> &[u8] {
        if self.title.is_empty() { &self.path } else { &self.title }
    }
}

/// Read the dirent at `offset`, growing the read only when a string is long.
pub(crate) fn read(src: &FileSource, offset: u64) -> Result<RawDirent> {
    let cap = src.len().saturating_sub(offset).min(MAX_DIRENT);
    let mut want = cap.min(FIRST_READ);
    loop {
        let buf = src.read_vec(offset, want, "directory entry")?;
        let at_limit = want == cap;
        if let Some(d) = parse(&buf, offset, at_limit)? {
            return Ok(d);
        }
        // parse only asks for more when want < cap, so this always grows.
        want = want.saturating_mul(8).min(cap);
    }
}

enum Str {
    End(usize),
    TooLong,
    Short,
}

fn cstr(buf: &[u8], start: usize) -> Str {
    let limit = start.saturating_add(MAX_STRING + 1);
    let window = buf.get(start..limit.min(buf.len())).unwrap_or(&[]);
    match window.iter().position(|&b| b == 0) {
        Some(p) => Str::End(start + p),
        None if buf.len() >= limit => Str::TooLong,
        None => Str::Short,
    }
}

fn le16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn le32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

/// Parse one dirent from `buf` (read at `offset`). `Ok(None)` means "read
/// more"; when `at_limit` is set (no more can be read) it never returns
/// `Ok(None)`.
pub(crate) fn parse(buf: &[u8], offset: u64, at_limit: bool) -> Result<Option<RawDirent>> {
    let short = |what: &str| {
        if at_limit { Err(corrupt(format!("directory entry: {what} is cut short by the end of the file"), offset)) } else { Ok(None) }
    };
    if buf.len() < 8 {
        return short("the fixed part");
    }
    let mime = le16(buf, 0);
    let namespace = buf[3];
    let (kind, fixed) = match mime {
        MIME_REDIRECT => {
            if buf.len() < 12 {
                return short("the redirect target");
            }
            (RawKind::Redirect { target: le32(buf, 8) }, 12)
        }
        MIME_LINKTARGET => (RawKind::LinkTarget, 8),
        MIME_DELETED => (RawKind::Deleted, 8),
        _ => {
            if buf.len() < 16 {
                return short("the cluster and blob numbers");
            }
            (RawKind::Content { cluster: le32(buf, 8), blob: le32(buf, 12) }, 16)
        }
    };
    let path_end = match cstr(buf, fixed) {
        Str::End(e) => e,
        Str::TooLong => {
            return Err(corrupt(format!("directory entry path is longer than {MAX_STRING} bytes"), offset));
        }
        Str::Short => return short("the path"),
    };
    let title_end = match cstr(buf, path_end + 1) {
        Str::End(e) => e,
        Str::TooLong => {
            return Err(corrupt(format!("directory entry title is longer than {MAX_STRING} bytes"), offset));
        }
        Str::Short => return short("the title"),
    };
    Ok(Some(RawDirent { offset, mime, namespace, kind, path: buf[fixed..path_end].to_vec(), title: buf[path_end + 1..title_end].to_vec() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content(path: &[u8], title: &[u8]) -> Vec<u8> {
        let mut v = vec![3, 0, 0, b'C', 0, 0, 0, 0, 7, 0, 0, 0, 9, 0, 0, 0];
        v.extend_from_slice(path);
        v.push(0);
        v.extend_from_slice(title);
        v.push(0);
        v
    }

    #[test]
    fn parses_content_and_redirect() {
        let d = parse(&content(b"a/b", b"T"), 5, true).unwrap().unwrap();
        assert_eq!(d.kind, RawKind::Content { cluster: 7, blob: 9 });
        assert_eq!((d.path.as_slice(), d.title.as_slice()), (&b"a/b"[..], &b"T"[..]));
        assert_eq!(d.sort_title(), b"T");
        let r = [0xFF, 0xFF, 0, b'C', 0, 0, 0, 0, 4, 0, 0, 0, b'x', 0, 0];
        let d = parse(&r, 0, true).unwrap().unwrap();
        assert_eq!(d.kind, RawKind::Redirect { target: 4 });
        assert_eq!(d.sort_title(), b"x");
    }

    #[test]
    fn short_buffer_asks_for_more_or_errors_at_the_limit() {
        let full = content(b"path", b"");
        for cut in 0..full.len() {
            assert!(parse(&full[..cut], 0, false).unwrap().is_none(), "cut {cut}");
            assert!(parse(&full[..cut], 0, true).is_err(), "cut {cut}");
        }
    }

    #[test]
    fn overlong_path_is_an_error_not_a_request_for_more() {
        let mut v = vec![3, 0, 0, b'C', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        v.extend(std::iter::repeat_n(b'a', MAX_STRING + 1));
        let e = parse(&v, 0, false).unwrap_err().to_string();
        assert!(e.contains("longer than"), "{e}");
        // Exactly MAX_STRING bytes, path and title, is accepted.
        let mut v = vec![3, 0, 0, b'C', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        v.extend(std::iter::repeat_n(b'p', MAX_STRING));
        v.push(0);
        v.extend(std::iter::repeat_n(b't', MAX_STRING));
        v.push(0);
        assert_eq!(v.len() as u64, MAX_DIRENT);
        let d = parse(&v, 0, true).unwrap().unwrap();
        assert_eq!((d.path.len(), d.title.len()), (MAX_STRING, MAX_STRING));
    }
}
