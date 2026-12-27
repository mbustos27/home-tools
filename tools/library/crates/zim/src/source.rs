//! Read-only positional access to the file, and the small byte-source
//! abstraction the decoders read through.
//!
//! Reads are positional (no shared cursor), so one `File` serves many
//! threads without a lock. Every read is checked against the file length
//! taken when the file was opened.

use crate::error::{Result, ZimError, corrupt};
use std::fs::File;
use std::io;
use std::path::Path;

/// The ZIM file, opened read-only.
#[derive(Debug)]
pub(crate) struct FileSource {
    file: File,
    len: u64,
}

impl FileSource {
    pub(crate) fn open(path: &Path) -> Result<FileSource> {
        let io_err = |source| ZimError::Io { what: format!("{}", path.display()), source };
        // File::open opens for reading only; nothing in this crate writes.
        let file = File::open(path).map_err(io_err)?;
        let len = file.metadata().map_err(io_err)?.len();
        Ok(FileSource { file, len })
    }

    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    /// Fill `buf` from `offset`, or say what could not be read and where.
    pub(crate) fn read_at(&self, offset: u64, buf: &mut [u8], what: &str) -> Result<()> {
        let fits = offset.checked_add(buf.len() as u64).is_some_and(|end| end <= self.len);
        if !fits {
            return Err(corrupt(format!("{what} needs {} bytes here but the file ends at {}", buf.len(), self.len), offset));
        }
        read_exact_at(&self.file, buf, offset).map_err(|source| ZimError::Io { what: format!("{what} at offset {offset}"), source })
    }

    pub(crate) fn read_u8(&self, offset: u64, what: &str) -> Result<u8> {
        let mut b = [0u8; 1];
        self.read_at(offset, &mut b, what)?;
        Ok(b[0])
    }

    pub(crate) fn read_u32(&self, offset: u64, what: &str) -> Result<u32> {
        let mut b = [0u8; 4];
        self.read_at(offset, &mut b, what)?;
        Ok(u32::from_le_bytes(b))
    }

    pub(crate) fn read_u64(&self, offset: u64, what: &str) -> Result<u64> {
        let mut b = [0u8; 8];
        self.read_at(offset, &mut b, what)?;
        Ok(u64::from_le_bytes(b))
    }

    /// Read `len` bytes. The caller has already capped `len`.
    pub(crate) fn read_vec(&self, offset: u64, len: u64, what: &str) -> Result<Vec<u8>> {
        let n = usize::try_from(len).map_err(|_| ZimError::TooLarge { what: what.to_string(), size: len, limit: usize::MAX as u64 })?;
        let mut v = vec![0u8; n];
        self.read_at(offset, &mut v, what)?;
        Ok(v)
    }
}

fn read_exact_at(file: &File, buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    let mut done = 0;
    while done < buf.len() {
        match pread(file, &mut buf[done..], offset) {
            Ok(0) => {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the file ended early (did it shrink while open?)"));
            }
            Ok(n) => {
                done += n;
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(windows)]
fn pread(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buf, offset)
}

#[cfg(unix)]
fn pread(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buf, offset)
}

/// Random access to a bounded run of bytes (a cluster's payload, or a test
/// slice). Offsets are relative to the start of the run.
pub(crate) trait RandomRead {
    fn size(&self) -> u64;
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()>;
}

impl RandomRead for [u8] {
    fn size(&self) -> u64 {
        self.len() as u64
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        let start = usize::try_from(offset).ok();
        let range = start.and_then(|s| Some(s..s.checked_add(buf.len())?));
        match range.and_then(|r| self.get(r)) {
            Some(src) => {
                buf.copy_from_slice(src);
                Ok(())
            }
            None => Err(corrupt("read past the end of the data", offset)),
        }
    }
}

/// A cluster's bytes inside the file: `len` bytes from `start`.
pub(crate) struct Span<'a> {
    pub(crate) file: &'a FileSource,
    pub(crate) start: u64,
    pub(crate) len: u64,
}

impl RandomRead for Span<'_> {
    fn size(&self) -> u64 {
        self.len
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        let fits = offset.checked_add(buf.len() as u64).is_some_and(|end| end <= self.len);
        if !fits {
            return Err(corrupt("compressed data runs past the end of its cluster", self.start.saturating_add(offset)));
        }
        self.file.read_at(self.start + offset, buf, "cluster data")
    }
}

/// `std::io::Read` over a [`RandomRead`], from 0 up to `end`.
///
/// A failed read is kept whole in `failure`, so a decoder that can only pass
/// on a text can still tell the drive failing from the data being damaged.
pub(crate) struct Reader<'a, R: RandomRead + ?Sized> {
    src: &'a R,
    pos: u64,
    end: u64,
    failure: &'a std::cell::RefCell<Option<ZimError>>,
}

impl<'a, R: RandomRead + ?Sized> Reader<'a, R> {
    pub(crate) fn new(src: &'a R, end: u64, failure: &'a std::cell::RefCell<Option<ZimError>>) -> Self {
        Reader { src, pos: 0, end: end.min(src.size()), failure }
    }
}

impl<R: RandomRead + ?Sized> io::Read for Reader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.end.saturating_sub(self.pos);
        let n = usize::try_from(left).map_or(buf.len(), |l| l.min(buf.len()));
        if n == 0 {
            return Ok(0);
        }
        if let Err(e) = self.src.read_at(self.pos, &mut buf[..n]) {
            let text = e.to_string();
            *self.failure.borrow_mut() = Some(e);
            return Err(io::Error::other(text));
        }
        self.pos += n as u64;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_past_the_end_is_corrupt_with_its_offset_not_an_io_error() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("ten.bin");
        std::fs::write(&p, b"0123456789").unwrap();
        let f = FileSource::open(&p).unwrap();
        assert_eq!(f.len(), 10);
        let mut buf = [0u8; 4];
        f.read_at(6, &mut buf, "x").unwrap();
        assert_eq!(&buf, b"6789");
        match f.read_at(8, &mut buf, "the thing") {
            Err(ZimError::Corrupt { what, offset }) => {
                assert_eq!(offset, 8);
                assert!(what.contains("the thing") && what.contains("ends at 10"), "{what}");
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(f.read_at(u64::MAX - 1, &mut buf, "x"), Err(ZimError::Corrupt { .. })));
        let span = Span { file: &f, start: 2, len: 5 };
        assert!(span.read_at(1, &mut buf).is_ok());
        assert!(matches!(span.read_at(2, &mut buf), Err(ZimError::Corrupt { offset: 4, .. })));
        let s: &[u8] = b"abc";
        assert!(s.read_at(1, &mut [0u8; 2]).is_ok());
        assert!(s.read_at(2, &mut [0u8; 2]).is_err());
    }
}
