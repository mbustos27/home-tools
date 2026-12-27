//! xz (LZMA2) clusters.
//!
//! lzma-rs keeps a whole LZMA2 dictionary in memory before handing bytes
//! on, so a capped output writer alone would not bound memory: a small
//! hostile stream could expand to gigabytes first. So the stream is walked
//! first without decoding: every LZMA2 chunk header states its unpacked size
//! (at most 2 MiB each), and their sum is checked against the cap before the
//! decoder runs. The walk also finds where the xz stream ends, because
//! lzma-rs rejects any bytes after the footer while a ZIM cluster may be
//! followed by other data.

use crate::cluster::DecodeError;
use crate::source::{RandomRead, Reader};
use std::io::{self, BufReader, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};

const MAGIC: [u8; 6] = [0xFD, b'7', b'z', b'X', b'Z', 0];
const FOOTER_MAGIC: [u8; 2] = *b"YZ";
const LZMA2_FILTER: u64 = 0x21;

fn bad(s: impl Into<String>) -> DecodeError {
    DecodeError::Bad(s.into())
}

/// Bytes read per refill during the walk. A chunk header is 3 to 6 bytes,
/// so one refill serves thousands of tiny chunks.
const WINDOW: usize = 64 * 1024;

/// The walk reads small fields at increasing offsets; a window of the
/// stream keeps that to one file read per 64 KiB instead of two per chunk.
struct Windowed<'a, R: RandomRead + ?Sized> {
    src: &'a R,
    buf: Vec<u8>,
    start: u64,
}

impl<'a, R: RandomRead + ?Sized> Windowed<'a, R> {
    fn new(src: &'a R) -> Self {
        Windowed { src, buf: Vec::new(), start: 0 }
    }

    fn read(&mut self, at: u64, out: &mut [u8], what: &str) -> Result<(), DecodeError> {
        let past = || bad(format!("xz {what} at byte {at} is past the end of the cluster"));
        let end = at.checked_add(out.len() as u64).ok_or_else(past)?;
        if end > self.src.size() {
            return Err(past());
        }
        if out.len() > WINDOW {
            return self.src.read_at(at, out).map_err(DecodeError::from);
        }
        let buf_end = self.start + self.buf.len() as u64;
        if at < self.start || end > buf_end {
            // end <= size, so at < size and the refill holds all of `out`.
            let n = (self.src.size() - at).min(WINDOW as u64) as usize;
            self.buf.resize(n, 0);
            self.src.read_at(at, &mut self.buf).map_err(DecodeError::from)?;
            self.start = at;
        }
        let from = (at - self.start) as usize;
        out.copy_from_slice(&self.buf[from..from + out.len()]);
        Ok(())
    }

    fn byte(&mut self, at: u64, what: &str) -> Result<u8, DecodeError> {
        let mut b = [0u8; 1];
        self.read(at, &mut b, what)?;
        Ok(b[0])
    }
}

/// Most LZMA2 chunks (and blocks) walked for a cluster of at most `max`
/// bytes: one per 4 KiB of the limit, plus a margin. liblzma's chunks hold
/// up to 2 MiB (64 KiB when stored), so real streams stay far below this;
/// a stream of millions of one-byte chunks is refused instead of walked.
pub(crate) fn max_chunks(max: u64) -> u64 {
    max / 4096 + 256
}

/// xz multibyte integer: 7 bits per byte, at most 9 bytes.
fn varint(buf: &[u8], p: &mut usize) -> Result<u64, DecodeError> {
    let mut v: u64 = 0;
    for i in 0..9 {
        let b = *buf.get(*p).ok_or_else(|| bad("xz integer runs past its field"))?;
        *p += 1;
        v |= u64::from(b & 0x7F) << (7 * i);
        if b & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err(bad("xz integer longer than 9 bytes"))
}

/// Walk the xz stream without decoding. Returns (stream length in bytes,
/// total unpacked size announced by the LZMA2 chunks).
pub(crate) fn scan<R: RandomRead + ?Sized>(src: &R, max: u64) -> Result<(u64, u64), DecodeError> {
    let size = src.size();
    let mut w = Windowed::new(src);
    let chunk_cap = max_chunks(max);
    let mut chunks: u64 = 0;
    let mut head = [0u8; 12];
    w.read(0, &mut head, "stream header")?;
    if head[..6] != MAGIC {
        return Err(bad("not an xz stream (bad magic)"));
    }
    if head[6] != 0 || head[7] & 0xF0 != 0 {
        return Err(bad("xz stream flags have reserved bits set"));
    }
    let check_size: u64 = match head[7] {
        0 => 0,
        1 => 4,
        4 => 8,
        0x0A => 32,
        other => return Err(bad(format!("unsupported xz check type {other}"))),
    };
    let mut pos: u64 = 12;
    let mut total: u64 = 0;
    let mut blocks: u64 = 0;
    loop {
        let b = w.byte(pos, "block header")?;
        if b == 0 {
            break; // the index starts here
        }
        // Every block ends with a chunk end marker, which the chunk cap counts,
        // so the number of blocks is bounded by it too.
        blocks += 1;
        let hsize = (u64::from(b) + 1) * 4; // 8..=1024
        let mut h = vec![0u8; hsize as usize];
        w.read(pos, &mut h, "block header")?;
        let flags = h[1];
        if flags & 0x3C != 0 {
            return Err(bad("xz block flags have reserved bits set"));
        }
        if flags & 0x03 != 0 {
            return Err(bad("xz block with more than one filter (only plain LZMA2 is supported)"));
        }
        let body = &h[..h.len() - 4];
        let mut p = 2usize;
        if flags & 0x40 != 0 {
            varint(body, &mut p)?;
        }
        if flags & 0x80 != 0 {
            varint(body, &mut p)?;
        }
        let id = varint(body, &mut p)?;
        if id != LZMA2_FILTER {
            return Err(bad(format!("xz filter {id:#x} is not supported (only LZMA2)")));
        }
        let props = varint(body, &mut p)?;
        if props > (body.len() - p.min(body.len())) as u64 {
            return Err(bad("xz filter properties run past the block header"));
        }
        // LZMA2 chunks.
        let mut q = pos + hsize;
        loop {
            chunks += 1;
            if chunks > chunk_cap {
                return Err(bad(format!("the xz stream has more than {chunk_cap} LZMA2 chunks (refused: real streams use far fewer)")));
            }
            let c = w.byte(q, "LZMA2 chunk")?;
            match c {
                0 => {
                    q += 1;
                    break;
                }
                1 | 2 => {
                    let mut s = [0u8; 2];
                    w.read(q + 1, &mut s, "LZMA2 chunk size")?;
                    let u = u64::from(u16::from_be_bytes(s)) + 1;
                    total += u;
                    q += 3 + u;
                }
                3..=0x7F => {
                    return Err(bad(format!("invalid LZMA2 control byte {c:#x} at byte {q}")));
                }
                _ => {
                    let mut s = [0u8; 4];
                    w.read(q + 1, &mut s, "LZMA2 chunk sizes")?;
                    let u = ((u64::from(c & 0x1F) << 16) | u64::from(u16::from_be_bytes([s[0], s[1]]))) + 1;
                    let packed = u64::from(u16::from_be_bytes([s[2], s[3]])) + 1;
                    total += u;
                    q += 5 + u64::from(c >= 0xC0) + packed;
                }
            }
            if total > max {
                return Err(DecodeError::TooLarge(total));
            }
            if q > size {
                return Err(bad("an LZMA2 chunk runs past the end of the cluster"));
            }
        }
        let unpadded = q - pos;
        q = pos + unpadded.div_ceil(4) * 4 + check_size;
        if q > size {
            return Err(bad("an xz block runs past the end of the cluster"));
        }
        pos = q;
    }
    // Index: indicator, record count, records, padding, CRC32.
    let want = (1 + 9 + blocks * 18 + 3 + 4).min(size - pos);
    let mut idx = vec![0u8; want as usize];
    w.read(pos, &mut idx, "index")?;
    let mut p = 1usize;
    let records = varint(&idx, &mut p)?;
    if records != blocks {
        return Err(bad(format!("xz index lists {records} blocks but the stream has {blocks}")));
    }
    for _ in 0..records {
        varint(&idx, &mut p)?;
        varint(&idx, &mut p)?;
    }
    let index_len = (p as u64).div_ceil(4) * 4 + 4;
    let end = pos + index_len + 12;
    if end > size {
        return Err(bad("the xz stream footer is past the end of the cluster"));
    }
    let mut foot = [0u8; 2];
    w.read(end - 2, &mut foot, "footer")?;
    if foot != FOOTER_MAGIC {
        return Err(bad("xz stream footer magic is wrong"));
    }
    Ok((end, total))
}

/// A Vec that refuses to grow past `max`.
struct Capped {
    buf: Vec<u8>,
    max: usize,
}

impl Write for Capped {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.buf.len().saturating_add(data.len()) > self.max {
            return Err(io::Error::other("decompressed data over the limit"));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Decode an xz cluster payload, at most `max` bytes out.
pub(crate) fn decompress<R: RandomRead + ?Sized>(src: &R, max: usize) -> Result<Vec<u8>, DecodeError> {
    let (stream_len, total) = scan(src, max as u64)?;
    let run = || -> Result<Vec<u8>, DecodeError> {
        let failure = std::cell::RefCell::new(None);
        let mut input = BufReader::with_capacity(1 << 16, Reader::new(src, stream_len, &failure));
        let mut out = Capped { buf: Vec::new(), max };
        lzma_rs::xz_decompress(&mut input, &mut out).map_err(|e| match failure.take() {
            // a drive that failed is reported as that, never as damaged data
            Some(read) => DecodeError::Read(read),
            None => bad(format!("xz data: {e}")),
        })?;
        if out.buf.len() as u64 != total {
            return Err(bad(format!("xz decoded to {} bytes but its chunks announce {total}", out.buf.len())));
        }
        Ok(out.buf)
    };
    catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(|_| Err(bad("the xz decoder failed on malformed data")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hostile but well-formed stream: one block of `n` LZMA2 chunks of
    /// one uncompressed byte each (4 bytes per chunk). CRCs are not filled
    /// in: only the walk is exercised.
    pub(crate) fn tiny_chunks(n: usize) -> Vec<u8> {
        let mut s = vec![0xFD, b'7', b'z', b'X', b'Z', 0, 0, 0, 0, 0, 0, 0];
        let block = s.len();
        s.extend_from_slice(&[2, 0x00, 0x21, 0x01, 0x10, 0, 0, 0, 0, 0, 0, 0]);
        for i in 0..n {
            s.extend_from_slice(&[if i == 0 { 1 } else { 2 }, 0, 0, b'x']);
        }
        s.push(0);
        let unpadded = s.len() - block;
        while (s.len() - block) % 4 != 0 {
            s.push(0);
        }
        let mut idx = vec![0u8, 1];
        for mut v in [unpadded as u64, n as u64] {
            while v >= 0x80 {
                idx.push((v as u8 & 0x7F) | 0x80);
                v >>= 7;
            }
            idx.push(v as u8);
        }
        while idx.len() % 4 != 0 {
            idx.push(0);
        }
        idx.extend_from_slice(&[0; 4]);
        let backward = (idx.len() / 4 - 1) as u32;
        s.extend_from_slice(&idx);
        s.extend_from_slice(&[0; 4]);
        s.extend_from_slice(&backward.to_le_bytes());
        s.extend_from_slice(&[0, 0, b'Y', b'Z']);
        s
    }

    /// Measures the walk over a file, as a cluster read does. Run with
    /// `cargo test -p library_zim --release xz_tiny_chunk_walk_timing -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing only"]
    fn xz_tiny_chunk_walk_timing() {
        use crate::source::{FileSource, Span};
        let dir = tempfile::tempdir().unwrap();
        for n in [100_000usize, 1_000_000] {
            let bytes = tiny_chunks(n);
            let p = dir.path().join(format!("{n}.xz"));
            std::fs::write(&p, &bytes).unwrap();
            let f = FileSource::open(&p).unwrap();
            let span = Span { file: &f, start: 0, len: f.len() };
            for (label, max) in [("default 128 MiB cap", 128u64 << 20), ("cap raised to allow the walk", 1u64 << 40)] {
                let t = std::time::Instant::now();
                let r = scan(&span, max);
                println!("{n} one-byte chunks, {label}: {:?} -> {:?}", t.elapsed(), r.map_err(|e| format!("{e:?}")));
            }
        }
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &b in data {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
            }
        }
        !c
    }

    fn crc64(data: &[u8]) -> u64 {
        let mut c = u64::MAX;
        for &b in data {
            c ^= u64::from(b);
            for _ in 0..8 {
                c = if c & 1 != 0 { (c >> 1) ^ 0xC96C_5795_D787_0F42 } else { c >> 1 };
            }
        }
        !c
    }

    fn push_varint(mut v: u64, out: &mut Vec<u8>) {
        while v >= 0x80 {
            out.push((v as u8 & 0x7F) | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }

    /// A complete xz stream with a CRC64 check whose LZMA2 chunks use the
    /// given control bytes (0xE0: dictionary reset + props; 0xC0: state
    /// reset + props; 0xA0: state reset, no props byte). Each piece is coded
    /// by a fresh literal-only encoder; that matches the decoder's state
    /// after a 0xA0/0xC0 chunk because every piece is a multiple of 4 bytes
    /// and ends in a byte below 0x20 (literal context 0, position 0 mod 4).
    fn xz_with_controls(pieces: &[Vec<u8>], controls: &[u8]) -> Vec<u8> {
        let mut chunks = Vec::new();
        for (piece, &ctl) in pieces.iter().zip(controls) {
            let mut lz = Vec::new();
            let opts = lzma_rs::compress::Options { unpacked_size: lzma_rs::compress::UnpackedSize::WriteToHeader(Some(piece.len() as u64)) };
            lzma_rs::lzma_compress_with_options(&mut &piece[..], &mut lz, &opts).unwrap();
            let packed = &lz[13..];
            let u = piece.len() - 1;
            chunks.push(ctl | (u >> 16) as u8);
            chunks.extend_from_slice(&((u & 0xFFFF) as u16).to_be_bytes());
            chunks.extend_from_slice(&((packed.len() - 1) as u16).to_be_bytes());
            if ctl >= 0xC0 {
                chunks.push(lz[0]);
            }
            chunks.extend_from_slice(packed);
        }
        chunks.push(0);
        let raw: Vec<u8> = pieces.concat();
        let mut out = vec![0xFD, b'7', b'z', b'X', b'Z', 0, 0, 4];
        out.extend_from_slice(&crc32(&[0, 4]).to_le_bytes());
        let mut bh = vec![2u8, 0x00, 0x21, 0x01, 0x10, 0, 0, 0];
        let c = crc32(&bh);
        bh.extend_from_slice(&c.to_le_bytes());
        let block = out.len();
        out.extend_from_slice(&bh);
        out.extend_from_slice(&chunks);
        let unpadded = out.len() - block + 8;
        while (out.len() - block) % 4 != 0 {
            out.push(0);
        }
        out.extend_from_slice(&crc64(&raw).to_le_bytes());
        let mut idx = vec![0u8];
        push_varint(1, &mut idx);
        push_varint(unpadded as u64, &mut idx);
        push_varint(raw.len() as u64, &mut idx);
        while idx.len() % 4 != 0 {
            idx.push(0);
        }
        let c = crc32(&idx);
        idx.extend_from_slice(&c.to_le_bytes());
        let mut f = ((idx.len() / 4 - 1) as u32).to_le_bytes().to_vec();
        f.extend_from_slice(&[0, 4]);
        out.extend_from_slice(&idx);
        out.extend_from_slice(&crc32(&f).to_le_bytes());
        out.extend_from_slice(&f);
        out.extend_from_slice(b"YZ");
        out
    }

    #[test]
    fn chunks_without_a_props_byte_and_a_crc64_check() {
        let pieces: Vec<Vec<u8>> = (0..4u8)
            .map(|k| {
                let mut p: Vec<u8> = (0..1000u32).map(|i| b'a' + ((i * 7 + u32::from(k)) % 26) as u8).collect();
                p.extend_from_slice(&[b'\n', b'\n', b'\n', 0]);
                p
            })
            .collect();
        let controls = [0xE0, 0xA0, 0xC0, 0xA0];
        let z = xz_with_controls(&pieces, &controls);
        let raw = pieces.concat();
        assert_eq!(scan(&z[..], 1 << 20).unwrap(), (z.len() as u64, raw.len() as u64));
        let mut t = z.clone();
        t.extend_from_slice(b"trailing");
        assert_eq!(decompress(&t[..], 1 << 20).unwrap(), raw);
        // The CRC64 is checked: a wrong one is an error.
        let mut bad = z.clone();
        let n = bad.len();
        let check_at = n - 12 - 12 - 8; // footer, index (12 bytes here), check
        bad[check_at] ^= 1;
        assert!(decompress(&bad[..], 1 << 20).is_err());
    }

    #[test]
    fn a_stream_of_too_many_tiny_chunks_is_refused_by_count() {
        let max: u64 = 1 << 20;
        let cap = max_chunks(max) as usize; // 512, counting the end marker
        // cap - 1 data chunks plus the end marker: walked.
        let ok = tiny_chunks(cap - 1);
        assert_eq!(scan(&ok[..], max).unwrap(), (ok.len() as u64, cap as u64 - 1));
        // One more: refused, although its total (512 bytes) is far below max.
        let many = tiny_chunks(cap);
        match scan(&many[..], max) {
            Err(DecodeError::Bad(s)) => assert!(s.contains("more than 512 LZMA2 chunks"), "{s}"),
            other => panic!("{other:?}"),
        }
        // The default limit allows real streams: 128 MiB / 4 KiB + 256.
        assert_eq!(max_chunks(128 << 20), 33_024);
    }

    #[test]
    fn the_window_serves_reads_across_refills_and_refuses_the_end() {
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 253) as u8).collect();
        let mut w = Windowed::new(&data[..]);
        for at in [0u64, 5, 65_530, 65_536, 130_000, 10, 199_996] {
            let mut b = [0u8; 4];
            w.read(at, &mut b, "x").unwrap();
            assert_eq!(&b[..], &data[at as usize..at as usize + 4], "at {at}");
        }
        let mut big = vec![0u8; WINDOW + 10];
        w.read(3, &mut big, "x").unwrap();
        assert_eq!(&big[..], &data[3..3 + WINDOW + 10]);
        assert!(w.read(199_997, &mut [0u8; 4], "x").is_err());
        assert!(w.read(u64::MAX - 1, &mut [0u8; 4], "x").is_err());
    }

    fn xz(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        lzma_rs::xz_compress(&mut &data[..], &mut out).unwrap();
        out
    }

    #[test]
    fn scan_finds_the_stream_end_and_size() {
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let z = xz(&data);
        assert_eq!(scan(&z[..], 1 << 30).unwrap(), (z.len() as u64, data.len() as u64));
        let mut t = z.clone();
        t.extend_from_slice(b"some dirents after the cluster");
        assert_eq!(scan(&t[..], 1 << 30).unwrap().0, z.len() as u64);
        assert_eq!(decompress(&t[..], 1 << 30).unwrap(), data);
    }

    #[test]
    fn scan_refuses_before_decoding_when_over_the_cap() {
        let data = vec![0u8; 300_000];
        let z = xz(&data);
        assert!(matches!(scan(&z[..], 299_999), Err(DecodeError::TooLarge(_))));
        assert!(matches!(decompress(&z[..], 1000), Err(DecodeError::TooLarge(_))));
        assert_eq!(decompress(&z[..], 300_000).unwrap().len(), 300_000);
    }

    #[test]
    fn every_truncation_and_flip_is_an_error_or_a_value_never_a_panic() {
        let z = xz(b"hello xz in a zim cluster");
        for cut in 0..z.len() {
            assert!(decompress(&z[..cut], 1 << 20).is_err(), "cut {cut}");
        }
        for i in 0..z.len() {
            for bit in [0x01u8, 0x80] {
                let mut f = z.clone();
                f[i] ^= bit;
                let _ = decompress(&f[..], 1 << 20);
            }
        }
    }

    /// A stream with no check and one block per entry, each coded as stored
    /// LZMA2 chunks (at most 64 KiB each). An empty entry is a block with only
    /// the end marker.
    fn stored_blocks(blocks: &[Vec<u8>]) -> Vec<u8> {
        let mut out = vec![0xFD, b'7', b'z', b'X', b'Z', 0, 0, 0];
        out.extend_from_slice(&crc32(&[0, 0]).to_le_bytes());
        let mut records = Vec::new();
        for raw in blocks {
            let block = out.len();
            let mut bh = vec![2u8, 0x00, 0x21, 0x01, 0x10, 0, 0, 0];
            let c = crc32(&bh);
            bh.extend_from_slice(&c.to_le_bytes());
            out.extend_from_slice(&bh);
            for (i, part) in raw.chunks(65_536).enumerate() {
                out.push(if i == 0 { 1 } else { 2 });
                out.extend_from_slice(&((part.len() - 1) as u16).to_be_bytes());
                out.extend_from_slice(part);
            }
            out.push(0);
            records.push(((out.len() - block) as u64, raw.len() as u64));
            while (out.len() - block) % 4 != 0 {
                out.push(0);
            }
        }
        let mut idx = vec![0u8];
        push_varint(records.len() as u64, &mut idx);
        for (unpadded, size) in records {
            push_varint(unpadded, &mut idx);
            push_varint(size, &mut idx);
        }
        while idx.len() % 4 != 0 {
            idx.push(0);
        }
        let c = crc32(&idx);
        idx.extend_from_slice(&c.to_le_bytes());
        let mut f = ((idx.len() / 4 - 1) as u32).to_le_bytes().to_vec();
        f.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&idx);
        out.extend_from_slice(&crc32(&f).to_le_bytes());
        out.extend_from_slice(&f);
        out.extend_from_slice(b"YZ");
        out
    }

    #[test]
    fn a_stream_of_several_blocks_is_walked_and_decoded() {
        // Records of six bytes each (three-byte sizes), so an index read sized for fewer would be cut short.
        let blocks: Vec<Vec<u8>> = (0..6u8).map(|k| (0..40_000u32).map(|i| (i as u8).wrapping_add(k)).collect()).collect();
        let z = stored_blocks(&blocks);
        let raw = blocks.concat();
        assert_eq!(scan(&z[..], 1 << 30).unwrap(), (z.len() as u64, raw.len() as u64));
        assert_eq!(decompress(&z[..], 1 << 30).unwrap(), raw);
    }

    #[test]
    fn blocks_with_nothing_in_them_still_count_toward_the_cap() {
        let max: u64 = 1 << 20;
        let cap = max_chunks(max) as usize; // 512
        let empty = |n: usize| stored_blocks(&vec![Vec::new(); n]);
        // Each empty block costs its end marker: cap of them are walked, one more is refused.
        let ok = empty(cap);
        assert_eq!(scan(&ok[..], max).unwrap(), (ok.len() as u64, 0));
        let many = empty(cap + 1);
        match scan(&many[..], max) {
            Err(DecodeError::Bad(s)) => assert!(s.contains("more than 512 LZMA2 chunks"), "{s}"),
            other => panic!("{other:?}"),
        }
    }

    /// Counts the reads the source is asked for.
    struct Counting<'a> {
        data: &'a [u8],
        reads: std::cell::Cell<usize>,
    }

    impl RandomRead for Counting<'_> {
        fn size(&self) -> u64 {
            self.data.len() as u64
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> crate::error::Result<()> {
            self.reads.set(self.reads.get() + 1);
            self.data.read_at(offset, buf)
        }
    }

    #[test]
    fn walking_many_small_chunks_reads_the_file_a_window_at_a_time() {
        let z = tiny_chunks(30_000); // about 120 KB of 4-byte chunks
        let src = Counting { data: &z, reads: std::cell::Cell::new(0) };
        scan(&src, 1 << 27).unwrap();
        let windows = z.len() / WINDOW + 1;
        assert!(src.reads.get() <= windows * 2 + 4, "{} reads for {} windows", src.reads.get(), windows);
    }

    /// A drive that stops answering after `after` reads.
    struct FailAfter<'a> {
        data: &'a [u8],
        after: usize,
        reads: std::cell::Cell<usize>,
    }

    impl RandomRead for FailAfter<'_> {
        fn size(&self) -> u64 {
            self.data.len() as u64
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> crate::error::Result<()> {
            self.reads.set(self.reads.get() + 1);
            if self.reads.get() > self.after {
                return Err(crate::error::ZimError::Io {
                    what: "cluster data".to_string(),
                    source: io::Error::other("The device is not ready. (os error 21)"),
                });
            }
            self.data.read_at(offset, buf)
        }
    }

    #[test]
    fn a_drive_that_fails_is_a_read_error_not_a_damaged_cluster() {
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let z = xz(&data);
        let is_io = |e: DecodeError| matches!(e, DecodeError::Read(crate::error::ZimError::Io { .. }));
        let counting = Counting { data: &z, reads: std::cell::Cell::new(0) };
        scan(&counting, 1 << 30).unwrap();
        let walk = counting.reads.get();
        assert!(walk >= 3, "{walk}");
        // The drive goes at the first read, in the middle of the walk, and on the first read of the decoding itself.
        for after in [0, walk / 2, walk] {
            let src = FailAfter { data: &z, after, reads: std::cell::Cell::new(0) };
            let e = decompress(&src, 1 << 30).unwrap_err();
            assert!(is_io(e), "after {after} reads");
        }
        let src = FailAfter { data: &z, after: usize::MAX, reads: std::cell::Cell::new(0) };
        assert_eq!(decompress(&src, 1 << 30).unwrap(), data);
    }

    #[test]
    fn bad_control_byte_and_varints() {
        let mut z = xz(b"abc");
        // The first chunk control byte follows the 12-byte stream header and
        // the block header ((z[12]+1)*4 bytes).
        let at = 12 + (usize::from(z[12]) + 1) * 4;
        assert_eq!(z[at], 1);
        z[at] = 0x05;
        let e = scan(&z[..], 1 << 20).unwrap_err();
        assert!(matches!(e, DecodeError::Bad(ref s) if s.contains("control byte")), "{e:?}");
        let mut p = 0;
        assert!(varint(&[0x80; 10], &mut p).is_err());
        let mut p = 0;
        assert_eq!(varint(&[0x81, 0x01], &mut p).unwrap(), 129);
    }
}
