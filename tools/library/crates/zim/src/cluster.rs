//! Clusters: the info byte, the blob offset table and zstd decoding.
//! (xz lives in `xz.rs`.)

use crate::error::ZimError;
use crate::source::{RandomRead, Reader};
use ruzstd::decoding::{FrameDecoder, StreamingDecoder};
use std::io::{BufRead, BufReader, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};

/// Largest zstd window accepted (ruzstd's own default).
const MAX_ZSTD_WINDOW: u64 = 128 * 1024 * 1024;
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Compression {
    None,
    Xz,
    Zstd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Info {
    pub(crate) compression: Compression,
    /// Offsets are u64 instead of u32.
    pub(crate) extended: bool,
}

impl Info {
    pub(crate) fn offset_size(self) -> u64 {
        if self.extended { 8 } else { 4 }
    }
}

/// Decode the first byte of a cluster. `Err(kind)` for an unknown
/// compression nibble or unknown flag bits.
pub(crate) fn parse_info(byte: u8) -> Result<Info, u8> {
    if byte & 0xE0 != 0 {
        return Err(byte);
    }
    let compression = match byte & 0x0F {
        0 | 1 => Compression::None,
        4 => Compression::Xz,
        5 => Compression::Zstd,
        other => return Err(other),
    };
    Ok(Info { compression, extended: byte & 0x10 != 0 })
}

/// Why a decode failed, before the caller adds the cluster and offset.
#[derive(Debug)]
pub(crate) enum DecodeError {
    Bad(String),
    TooLarge(u64),
    Read(ZimError),
}

impl From<ZimError> for DecodeError {
    fn from(e: ZimError) -> Self {
        DecodeError::Read(e)
    }
}

fn read_off(data: &[u8], at: usize, size: u64) -> Option<u64> {
    if size == 8 {
        let b = data.get(at..at.checked_add(8)?)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Some(u64::from_le_bytes(a))
    } else {
        let b = data.get(at..at.checked_add(4)?)?;
        Some(u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]])))
    }
}

/// Check a blob table's first offset against the data length; returns the
/// number of blobs.
pub(crate) fn blob_count(first: u64, osz: u64, data_len: u64) -> Result<u64, String> {
    if first < osz || !first.is_multiple_of(osz) {
        return Err(format!("the blob table's first offset is {first}, not a positive multiple of {osz}"));
    }
    if first > data_len {
        return Err(format!("the blob table claims {} blobs ({first} bytes of offsets) but the cluster holds {data_len} bytes", first / osz - 1));
    }
    Ok(first / osz - 1)
}

/// Check one blob's two offsets.
pub(crate) fn check_blob(blob: u32, start: u64, end: u64, first: u64, data_len: u64) -> Result<(), String> {
    if start < first || start > end || end > data_len {
        return Err(format!("blob {blob} spans {start}..{end}, outside the cluster data ({first}..{data_len})"));
    }
    Ok(())
}

/// The bytes of blob `blob` in a decompressed cluster.
pub(crate) fn blob_slice(data: &[u8], info: Info, blob: u32) -> Result<&[u8], String> {
    let osz = info.offset_size();
    let len = data.len() as u64;
    let first = read_off(data, 0, osz).ok_or_else(|| format!("the cluster holds {len} bytes, too few for a blob table"))?;
    let count = blob_count(first, osz, len)?;
    if u64::from(blob) >= count {
        return Err(format!("blob {blob} asked for but the cluster has {count} blobs"));
    }
    // blob < count <= first/osz - 1, and first <= len: both reads fit.
    let at = usize::try_from(u64::from(blob) * osz).map_err(|e| e.to_string())?;
    let osz_us = osz as usize;
    let start = read_off(data, at, osz).ok_or("blob table cut short")?;
    let end = read_off(data, at + osz_us, osz).ok_or("blob table cut short")?;
    check_blob(blob, start, end, first, len)?;
    // Both fit in usize: they are <= data.len().
    Ok(&data[start as usize..end as usize])
}

/// True when `data` already holds every blob its table describes.
fn table_satisfied(data: &[u8], osz: u64) -> bool {
    let Some(first) = read_off(data, 0, osz) else {
        return false;
    };
    let Ok(count) = blob_count(first, osz, data.len() as u64) else {
        return false;
    };
    let last_at = usize::try_from(count * osz).unwrap_or(usize::MAX);
    read_off(data, last_at, osz).is_some_and(|last| last <= data.len() as u64)
}

/// Decode a zstd cluster payload. Several frames are accepted (decoding stops
/// once the blob table is satisfied or the next bytes are not a frame);
/// bytes after the last frame are ignored, as libzim does.
pub(crate) fn zstd<R: RandomRead + ?Sized>(src: &R, info: Info, max: usize) -> Result<Vec<u8>, DecodeError> {
    let run = || -> Result<Vec<u8>, DecodeError> {
        let failure = std::cell::RefCell::new(None);
        // a drive that failed is reported as that, never as damaged data
        let drive = |bad: DecodeError| match failure.take() {
            Some(e) => DecodeError::Read(e),
            None => bad,
        };
        let mut input = BufReader::with_capacity(1 << 16, Reader::new(src, src.size(), &failure));
        let mut out: Vec<u8> = Vec::new();
        let mut chunk = vec![0u8; 1 << 16];
        loop {
            let mut fd = FrameDecoder::new();
            fd.set_max_window_size(MAX_ZSTD_WINDOW);
            let mut dec = StreamingDecoder::new_with_decoder(&mut input, fd).map_err(|e| drive(DecodeError::Bad(format!("zstd frame header: {e}"))))?;
            loop {
                let n = dec.read(&mut chunk).map_err(|e| drive(DecodeError::Bad(format!("zstd data: {e}"))))?;
                if n == 0 {
                    break;
                }
                let total = out.len().saturating_add(n);
                if total > max {
                    return Err(DecodeError::TooLarge(total as u64));
                }
                out.extend_from_slice(&chunk[..n]);
            }
            drop(dec);
            if table_satisfied(&out, info.offset_size()) {
                break;
            }
            let rest = input.fill_buf().map_err(|e| drive(DecodeError::Bad(format!("zstd input: {e}"))))?;
            if rest.len() < 4 || rest[..4] != ZSTD_MAGIC {
                break;
            }
        }
        Ok(out)
    };
    catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(|_| Err(DecodeError::Bad("the zstd decoder failed on malformed data".to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(ext: bool) -> Info {
        Info { compression: Compression::None, extended: ext }
    }

    #[test]
    fn info_byte() {
        assert_eq!(parse_info(0x05).unwrap().compression, Compression::Zstd);
        assert_eq!(parse_info(0x04).unwrap().compression, Compression::Xz);
        assert_eq!(parse_info(0x00).unwrap().compression, Compression::None);
        assert!(parse_info(0x11).unwrap().extended);
        assert!(!parse_info(0x01).unwrap().extended);
        assert_eq!(parse_info(0x02), Err(2));
        assert_eq!(parse_info(0x03), Err(3));
        assert_eq!(parse_info(0x06), Err(6));
        assert!(parse_info(0x25).is_err());
    }

    #[test]
    fn blob_table_rules() {
        // Two blobs: "ab" and "".
        let data = [12, 0, 0, 0, 14, 0, 0, 0, 14, 0, 0, 0, b'a', b'b'];
        assert_eq!(blob_slice(&data, plain(false), 0).unwrap(), b"ab");
        assert_eq!(blob_slice(&data, plain(false), 1).unwrap(), b"");
        // Blob 2 of 2 is refused for its number, not by luck elsewhere.
        let e = blob_slice(&data, plain(false), 2).unwrap_err();
        assert!(e.contains("blob 2 asked for but the cluster has 2 blobs"), "{e}");
        // A blob may not start inside the offset table.
        let inside = [12, 0, 0, 0, 4, 0, 0, 0, 14, 0, 0, 0, b'a', b'b'];
        let e = blob_slice(&inside, plain(false), 1).unwrap_err();
        assert!(e.contains("outside the cluster data"), "{e}");
        assert!(check_blob(0, 11, 12, 12, 20).is_err());
        assert!(check_blob(0, 12, 12, 12, 20).is_ok());
        assert!(check_blob(0, 12, 20, 12, 20).is_ok());
        assert!(check_blob(0, 12, 21, 12, 20).is_err());
        assert!(check_blob(0, 13, 12, 12, 20).is_err());
        // A table claiming more blobs than there are bytes.
        let lie = [0, 1, 0, 0, 4, 0, 0, 0];
        let e = blob_slice(&lie, plain(false), 0).unwrap_err();
        assert!(e.contains("claims"), "{e}");
        // First offset zero or not a multiple of the offset size.
        assert!(blob_slice(&[0, 0, 0, 0], plain(false), 0).is_err());
        assert!(blob_slice(&[5, 0, 0, 0, 5], plain(false), 0).is_err());
        // A blob ending past the data.
        let past = [8, 0, 0, 0, 99, 0, 0, 0];
        assert!(blob_slice(&past, plain(false), 0).is_err());
        // Extended offsets.
        let mut ext = Vec::new();
        for o in [16u64, 19] {
            ext.extend_from_slice(&o.to_le_bytes());
        }
        ext.extend_from_slice(b"xyz");
        assert_eq!(blob_slice(&ext, plain(true), 0).unwrap(), b"xyz");
        assert!(blob_slice(&ext, plain(false), 0).is_err());
        assert!(blob_slice(&[], plain(false), 0).is_err());
    }

    #[test]
    fn zstd_cap_and_garbage() {
        let raw: Vec<u8> = [8u32, 8 + 4000].iter().flat_map(|v| v.to_le_bytes()).chain(std::iter::repeat_n(7u8, 4000)).collect();
        let z = ruzstd::encoding::compress_to_vec(&raw[..], ruzstd::encoding::CompressionLevel::Fastest);
        let info = Info { compression: Compression::Zstd, extended: false };
        assert_eq!(zstd(&z[..], info, 1 << 20).unwrap(), raw);
        assert!(matches!(zstd(&z[..], info, 100), Err(DecodeError::TooLarge(_))));
        // Trailing bytes after the frame are ignored.
        let mut t = z.clone();
        t.extend_from_slice(b"trailing dirents");
        assert_eq!(zstd(&t[..], info, 1 << 20).unwrap(), raw);
        // Not a zstd frame at all.
        assert!(matches!(zstd(&b"hello world"[..], info, 1 << 20), Err(DecodeError::Bad(_))));
    }

    /// Every read fails, as with a drive that was unplugged.
    struct Gone(u64);

    impl RandomRead for Gone {
        fn size(&self) -> u64 {
            self.0
        }
        fn read_at(&self, _offset: u64, _buf: &mut [u8]) -> crate::error::Result<()> {
            Err(ZimError::Io { what: "cluster data".to_string(), source: std::io::Error::other("The device is not ready. (os error 21)") })
        }
    }

    /// Answers the first `after` reads, then fails.
    struct FailAfter<'a>(&'a [u8], usize, std::cell::Cell<usize>);

    impl RandomRead for FailAfter<'_> {
        fn size(&self) -> u64 {
            self.0.len() as u64
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> crate::error::Result<()> {
            self.2.set(self.2.get() + 1);
            if self.2.get() > self.1 {
                return Err(ZimError::Io { what: "cluster data".to_string(), source: std::io::Error::other("The device is not ready. (os error 21)") });
            }
            self.0.read_at(offset, buf)
        }
    }

    #[test]
    fn a_drive_that_fails_in_the_middle_of_the_data_is_a_read_error_too() {
        // more than the 64 KiB the decoder buffers at a time, in a form that does not shrink, so it needs several reads
        let mut x = 12345u32;
        let body: Vec<u8> = (0..300_000)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 24) as u8
            })
            .collect();
        let raw: Vec<u8> = [8u32, 8 + body.len() as u32].iter().flat_map(|v| v.to_le_bytes()).chain(body).collect();
        let z = ruzstd::encoding::compress_to_vec(&raw[..], ruzstd::encoding::CompressionLevel::Fastest);
        let info = Info { compression: Compression::Zstd, extended: false };
        assert_eq!(zstd(&FailAfter(&z, usize::MAX, std::cell::Cell::new(0)), info, 1 << 22).unwrap(), raw);
        assert!(matches!(zstd(&FailAfter(&z, 1, std::cell::Cell::new(0)), info, 1 << 22), Err(DecodeError::Read(ZimError::Io { .. }))));
    }

    #[test]
    fn a_drive_that_fails_is_a_read_error_not_zstd_damage() {
        let info = Info { compression: Compression::Zstd, extended: false };
        assert!(matches!(zstd(&Gone(5000), info, 1 << 20), Err(DecodeError::Read(ZimError::Io { .. }))));
    }
}
