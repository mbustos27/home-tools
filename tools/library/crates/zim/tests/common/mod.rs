//! A small ZIM writer for tests: builds valid files (and, by patching the
//! bytes, broken ones) in a temp dir. Test code only.
#![allow(dead_code)]

use library_zim::Zim;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comp {
    /// Info byte 1.
    None,
    /// zstd (ruzstd's encoder).
    Zstd,
    /// xz from lzma-rs (LZMA2 uncompressed chunks).
    Xz,
    /// xz built here with real LZMA-coded LZMA2 chunks.
    XzLzma,
    /// The same with a CRC32 check after the block (check type 1).
    XzLzmaCrc32,
    /// zstd in two frames, split mid-cluster.
    ZstdTwoFrames,
}

#[derive(Clone, Copy, Debug)]
pub struct ClusterSpec {
    pub comp: Comp,
    pub extended: bool,
}

#[derive(Clone, Debug)]
pub enum Kind {
    Content { mime: String, data: Vec<u8>, cluster: usize },
    Redirect { ns: char, path: String },
    RedirectRaw(u32),
    LinkTarget,
    Deleted,
}

#[derive(Clone, Debug)]
pub struct TEntry {
    pub ns: char,
    pub path: String,
    pub title: String,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Titles {
    /// A title pointer list in the header (ZIM 6.2 and older).
    Header,
    /// Only `X/listing/titleOrdered/v1`, front articles (ZIM 6.3).
    V1,
    /// Only `X/listing/titleOrdered/v0`, all entries.
    V0Entry,
    /// No title order at all.
    None,
}

#[derive(Clone, Debug)]
pub enum Main {
    None,
    Header(char, String),
    HeaderRaw(u32),
}

#[derive(Clone, Debug)]
pub struct Builder {
    pub major: u16,
    pub minor: u16,
    pub entries: Vec<TEntry>,
    pub clusters: Vec<ClusterSpec>,
    pub main: Main,
    pub titles: Titles,
    /// Put the pointer lists and dirents before the clusters (so a cut
    /// file keeps its lists), and write no checksum.
    pub lists_first: bool,
    /// Compression of the cluster holding an `X/listing` (real files: none).
    pub listing_comp: Comp,
}

#[derive(Clone, Debug)]
pub struct Built {
    pub bytes: Vec<u8>,
    pub index: HashMap<(char, String), u32>,
    pub url_ptr_pos: u64,
    pub title_ptr_pos: u64,
    pub cluster_ptr_pos: u64,
    pub mime_pos: u64,
    pub checksum_pos: u64,
    pub cluster_offsets: Vec<u64>,
    /// By URL index.
    pub dirent_offsets: Vec<u64>,
    /// Entries in URL order.
    pub entries: Vec<TEntry>,
}

impl Built {
    pub fn idx(&self, ns: char, path: &str) -> u32 {
        self.index[&(ns, path.to_string())]
    }
    pub fn write(&self, dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, &self.bytes).unwrap();
        p
    }
}

pub const HTML: &str = "text/html";

impl Builder {
    pub fn new(major: u16, minor: u16) -> Self {
        Builder {
            major,
            minor,
            entries: Vec::new(),
            clusters: Vec::new(),
            main: Main::None,
            titles: Titles::Header,
            lists_first: false,
            listing_comp: Comp::None,
        }
    }

    pub fn cluster(&mut self, comp: Comp, extended: bool) -> usize {
        self.clusters.push(ClusterSpec { comp, extended });
        self.clusters.len() - 1
    }

    pub fn content(&mut self, ns: char, path: &str, title: &str, mime: &str, data: &[u8], cluster: usize) -> &mut Self {
        self.entries.push(TEntry { ns, path: path.into(), title: title.into(), kind: Kind::Content { mime: mime.into(), data: data.to_vec(), cluster } });
        self
    }

    pub fn redirect(&mut self, ns: char, path: &str, title: &str, tns: char, tpath: &str) -> &mut Self {
        self.entries.push(TEntry { ns, path: path.into(), title: title.into(), kind: Kind::Redirect { ns: tns, path: tpath.into() } });
        self
    }

    pub fn other(&mut self, ns: char, path: &str, kind: Kind) -> &mut Self {
        self.entries.push(TEntry { ns, path: path.into(), title: String::new(), kind });
        self
    }

    pub fn build(&self) -> Built {
        let mut entries = self.entries.clone();
        let mut clusters = self.clusters.clone();
        let listing = match self.titles {
            Titles::V1 => Some("listing/titleOrdered/v1"),
            Titles::V0Entry => Some("listing/titleOrdered/v0"),
            _ => None,
        };
        let listing_cluster = listing.map(|path| {
            clusters.push(ClusterSpec { comp: self.listing_comp, extended: false });
            let c = clusters.len() - 1;
            entries.push(TEntry {
                ns: 'X',
                path: path.into(),
                title: String::new(),
                kind: Kind::Content { mime: "application/octet-stream+zimlisting".into(), data: Vec::new(), cluster: c },
            });
            c
        });
        entries.sort_by(|a, b| (a.ns as u8, a.path.as_bytes()).cmp(&(b.ns as u8, b.path.as_bytes())));
        let n = entries.len();
        let index: HashMap<(char, String), u32> = entries.iter().enumerate().map(|(i, e)| ((e.ns, e.path.clone()), i as u32)).collect();
        assert_eq!(index.len(), n, "duplicate paths in the fixture");
        let sort_title = |e: &TEntry| -> Vec<u8> { if e.title.is_empty() { e.path.clone().into_bytes() } else { e.title.clone().into_bytes() } };
        let mut by_title: Vec<u32> = (0..n as u32).collect();
        by_title.sort_by(|&a, &b| {
            let (ea, eb) = (&entries[a as usize], &entries[b as usize]);
            (ea.ns as u8, sort_title(ea)).cmp(&(eb.ns as u8, sort_title(eb)))
        });
        if let Some(lc) = listing_cluster {
            let front = |e: &TEntry| match &e.kind {
                Kind::Content { mime, .. } => mime == HTML,
                Kind::Redirect { .. } => true,
                _ => false,
            };
            let list: Vec<u8> = by_title
                .iter()
                .filter(|&&i| {
                    self.titles == Titles::V0Entry || ((entries[i as usize].ns == 'C' || entries[i as usize].ns == 'A') && front(&entries[i as usize]))
                })
                .flat_map(|i| i.to_le_bytes())
                .collect();
            for e in entries.iter_mut() {
                if let Kind::Content { cluster, data, .. } = &mut e.kind
                    && *cluster == lc
                {
                    *data = list.clone();
                }
            }
        }
        // MIME list.
        let mimes: Vec<String> = entries
            .iter()
            .filter_map(|e| match &e.kind {
                Kind::Content { mime, .. } => Some(mime.clone()),
                _ => None,
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mime_index = |m: &str| mimes.iter().position(|x| x == m).unwrap() as u16;
        // Blobs per cluster.
        let mut blobs: Vec<Vec<Vec<u8>>> = vec![Vec::new(); clusters.len()];
        let mut blob_of: Vec<(u32, u32)> = vec![(0, 0); n];
        for (i, e) in entries.iter().enumerate() {
            if let Kind::Content { data, cluster, .. } = &e.kind {
                blob_of[i] = (*cluster as u32, blobs[*cluster].len() as u32);
                blobs[*cluster].push(data.clone());
            }
        }
        let cluster_bytes: Vec<Vec<u8>> = clusters.iter().zip(&blobs).map(|(spec, b)| encode_cluster(*spec, b)).collect();
        // Dirents.
        let dirents: Vec<Vec<u8>> = entries
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let mut d = Vec::new();
                let mime = match &e.kind {
                    Kind::Content { mime, .. } => mime_index(mime),
                    Kind::Redirect { .. } | Kind::RedirectRaw(_) => 0xFFFF,
                    Kind::LinkTarget => 0xFFFE,
                    Kind::Deleted => 0xFFFD,
                };
                d.extend_from_slice(&mime.to_le_bytes());
                d.push(0); // parameter length
                d.push(e.ns as u8);
                d.extend_from_slice(&0u32.to_le_bytes()); // revision
                match &e.kind {
                    Kind::Content { .. } => {
                        d.extend_from_slice(&blob_of[i].0.to_le_bytes());
                        d.extend_from_slice(&blob_of[i].1.to_le_bytes());
                    }
                    Kind::Redirect { ns, path } => {
                        d.extend_from_slice(&index[&(*ns, path.clone())].to_le_bytes());
                    }
                    Kind::RedirectRaw(t) => d.extend_from_slice(&t.to_le_bytes()),
                    Kind::LinkTarget | Kind::Deleted => {}
                }
                d.extend_from_slice(e.path.as_bytes());
                d.push(0);
                if e.title != e.path {
                    d.extend_from_slice(e.title.as_bytes());
                }
                d.push(0);
                d
            })
            .collect();

        // Layout.
        let mut out = vec![0u8; 80];
        let mime_pos = out.len() as u64;
        for m in &mimes {
            out.extend_from_slice(m.as_bytes());
            out.push(0);
        }
        out.push(0);
        let header_list = self.titles == Titles::Header;
        let lists_len = 8 * n + if header_list { 4 * n } else { 0 } + 8 * clusters.len();
        let dirents_len: usize = dirents.iter().map(Vec::len).sum();
        let clusters_len: usize = cluster_bytes.iter().map(Vec::len).sum();
        let (url_ptr_pos, title_ptr_pos, cluster_ptr_pos, dirent_start, cluster_start);
        if self.lists_first {
            url_ptr_pos = out.len();
            title_ptr_pos = url_ptr_pos + 8 * n;
            cluster_ptr_pos = title_ptr_pos + if header_list { 4 * n } else { 0 };
            dirent_start = cluster_ptr_pos + 8 * clusters.len();
            cluster_start = dirent_start + dirents_len;
        } else {
            cluster_start = out.len();
            title_ptr_pos = cluster_start + clusters_len;
            dirent_start = title_ptr_pos + if header_list { 4 * n } else { 0 };
            url_ptr_pos = dirent_start + dirents_len;
            cluster_ptr_pos = url_ptr_pos + 8 * n;
        }
        let total = out.len() + lists_len + dirents_len + clusters_len;
        out.resize(total, 0);
        let mut dirent_offsets = Vec::with_capacity(n);
        let mut at = dirent_start;
        for d in &dirents {
            dirent_offsets.push(at as u64);
            out[at..at + d.len()].copy_from_slice(d);
            at += d.len();
        }
        let mut cluster_offsets = Vec::new();
        let mut at = cluster_start;
        for c in &cluster_bytes {
            cluster_offsets.push(at as u64);
            out[at..at + c.len()].copy_from_slice(c);
            at += c.len();
        }
        for (i, off) in dirent_offsets.iter().enumerate() {
            out[url_ptr_pos + 8 * i..url_ptr_pos + 8 * i + 8].copy_from_slice(&off.to_le_bytes());
        }
        if header_list {
            for (k, i) in by_title.iter().enumerate() {
                out[title_ptr_pos + 4 * k..title_ptr_pos + 4 * k + 4].copy_from_slice(&i.to_le_bytes());
            }
        }
        for (i, off) in cluster_offsets.iter().enumerate() {
            out[cluster_ptr_pos + 8 * i..cluster_ptr_pos + 8 * i + 8].copy_from_slice(&off.to_le_bytes());
        }
        let checksum_pos = if self.lists_first {
            0
        } else {
            let p = out.len() as u64;
            out.extend_from_slice(&[0xAB; 16]);
            p
        };
        // Header.
        let main = match &self.main {
            Main::None => u32::MAX,
            Main::Header(ns, p) => index[&(*ns, p.clone())],
            Main::HeaderRaw(u) => *u,
        };
        let mut h = Vec::with_capacity(80);
        h.extend_from_slice(&library_zim::MAGIC.to_le_bytes());
        h.extend_from_slice(&self.major.to_le_bytes());
        h.extend_from_slice(&self.minor.to_le_bytes());
        h.extend_from_slice(&[0x5A; 16]);
        h.extend_from_slice(&(n as u32).to_le_bytes());
        h.extend_from_slice(&(clusters.len() as u32).to_le_bytes());
        h.extend_from_slice(&(url_ptr_pos as u64).to_le_bytes());
        let tp = if header_list { title_ptr_pos as u64 } else { u64::MAX };
        h.extend_from_slice(&tp.to_le_bytes());
        h.extend_from_slice(&(cluster_ptr_pos as u64).to_le_bytes());
        h.extend_from_slice(&mime_pos.to_le_bytes());
        h.extend_from_slice(&main.to_le_bytes());
        h.extend_from_slice(&u32::MAX.to_le_bytes());
        h.extend_from_slice(&checksum_pos.to_le_bytes());
        out[..80].copy_from_slice(&h);
        Built {
            bytes: out,
            index,
            url_ptr_pos: url_ptr_pos as u64,
            title_ptr_pos: tp,
            cluster_ptr_pos: cluster_ptr_pos as u64,
            mime_pos,
            checksum_pos,
            cluster_offsets,
            dirent_offsets,
            entries,
        }
    }
}

fn encode_cluster(spec: ClusterSpec, blobs: &[Vec<u8>]) -> Vec<u8> {
    let osz = if spec.extended { 8 } else { 4 };
    let mut offs = Vec::new();
    let mut o = osz * (blobs.len() + 1);
    offs.push(o);
    for b in blobs {
        o += b.len();
        offs.push(o);
    }
    let mut raw = Vec::new();
    for o in offs {
        if spec.extended {
            raw.extend_from_slice(&(o as u64).to_le_bytes());
        } else {
            raw.extend_from_slice(&(o as u32).to_le_bytes());
        }
    }
    for b in blobs {
        raw.extend_from_slice(b);
    }
    let (code, payload) = match spec.comp {
        Comp::None => (1u8, raw),
        Comp::Zstd => (5, ruzstd::encoding::compress_to_vec(&raw[..], ruzstd::encoding::CompressionLevel::Fastest)),
        Comp::Xz => {
            let mut z = Vec::new();
            lzma_rs::xz_compress(&mut &raw[..], &mut z).unwrap();
            (4, z)
        }
        Comp::XzLzma => (4, xz_with_lzma_chunks(&raw, false)),
        Comp::XzLzmaCrc32 => (4, xz_with_lzma_chunks(&raw, true)),
        Comp::ZstdTwoFrames => {
            let (a, b) = raw.split_at(raw.len() / 2);
            let mut z = ruzstd::encoding::compress_to_vec(a, ruzstd::encoding::CompressionLevel::Fastest);
            z.extend(ruzstd::encoding::compress_to_vec(b, ruzstd::encoding::CompressionLevel::Fastest));
            (5, z)
        }
    };
    let mut out = vec![code | if spec.extended { 0x10 } else { 0 }];
    out.extend_from_slice(&payload);
    out
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn varint(mut v: u64, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push((v as u8 & 0x7F) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// An xz stream (check type None, or CRC32 when `crc`) whose LZMA2 chunks are LZMA-coded, built
/// from lzma-rs's literal-only LZMA encoder. Each chunk resets the
/// dictionary, the state and the properties, matching a fresh encoder.
pub fn xz_with_lzma_chunks(raw: &[u8], crc: bool) -> Vec<u8> {
    let check: u8 = if crc { 1 } else { 0 };
    let mut chunks = Vec::new();
    for piece in raw.chunks(4096) {
        let mut lz = Vec::new();
        let opts = lzma_rs::compress::Options { unpacked_size: lzma_rs::compress::UnpackedSize::WriteToHeader(Some(piece.len() as u64)) };
        lzma_rs::lzma_compress_with_options(&mut &piece[..], &mut lz, &opts).unwrap();
        let packed = &lz[13..];
        assert!(packed.len() <= 65536);
        let u = piece.len() - 1;
        chunks.push(0xE0 | (u >> 16) as u8);
        chunks.extend_from_slice(&((u & 0xFFFF) as u16).to_be_bytes());
        chunks.extend_from_slice(&((packed.len() - 1) as u16).to_be_bytes());
        chunks.push(lz[0]); // properties (lc/lp/pb)
        chunks.extend_from_slice(packed);
    }
    chunks.push(0);

    let mut out = vec![0xFD, b'7', b'z', b'X', b'Z', 0, 0, check];
    out.extend_from_slice(&crc32(&[0, check]).to_le_bytes());
    // Block header: size, flags (one filter, no sizes), LZMA2 filter with a
    // one-byte dictionary property, padding, CRC32.
    let mut bh = vec![0u8, 0x00, 0x21, 0x01, 0x10];
    while (bh.len() + 4) % 4 != 0 {
        bh.push(0);
    }
    bh[0] = ((bh.len() + 4) / 4 - 1) as u8;
    let c = crc32(&bh);
    bh.extend_from_slice(&c.to_le_bytes());
    let block_start = out.len();
    out.extend_from_slice(&bh);
    out.extend_from_slice(&chunks);
    let unpadded = out.len() - block_start;
    while (out.len() - block_start) % 4 != 0 {
        out.push(0);
    }
    if crc {
        out.extend_from_slice(&crc32(raw).to_le_bytes());
    }
    // Index.
    let mut idx = vec![0u8];
    varint(1, &mut idx);
    varint(unpadded as u64 + if crc { 4 } else { 0 }, &mut idx);
    varint(raw.len() as u64, &mut idx);
    while idx.len() % 4 != 0 {
        idx.push(0);
    }
    let c = crc32(&idx);
    idx.extend_from_slice(&c.to_le_bytes());
    let backward = (idx.len() / 4 - 1) as u32;
    out.extend_from_slice(&idx);
    // Footer.
    let mut f = backward.to_le_bytes().to_vec();
    f.extend_from_slice(&[0, check]);
    let c = crc32(&f);
    out.extend_from_slice(&c.to_le_bytes());
    out.extend_from_slice(&f);
    out.extend_from_slice(b"YZ");
    out
}

pub fn topic_html(i: usize) -> Vec<u8> {
    format!("<html><body><h1>Topic {i:03}</h1>{}</body></html>", "<p>words about the topic</p>".repeat(i % 7 + 1)).into_bytes()
}

/// The main fixture: a ZIM 6.3-style file with every cluster kind,
/// redirects good and bad, metadata and 300 generated articles.
pub fn standard() -> Builder {
    let mut b = Builder::new(6, 3);
    b.titles = Titles::V1;
    let plain = b.cluster(Comp::None, false); // 0
    let zstd = b.cluster(Comp::Zstd, false); // 1
    let xz = b.cluster(Comp::Xz, false); // 2
    let xzl = b.cluster(Comp::XzLzma, false); // 3
    let plain_ext = b.cluster(Comp::None, true); // 4
    let zstd_ext = b.cluster(Comp::Zstd, true); // 5
    let xzc = b.cluster(Comp::XzLzmaCrc32, false); // 6
    let all = [plain, zstd, xz, xzl, plain_ext, zstd_ext, xzc];
    b.content('M', "Title", "", "text/plain", b"Test Library", plain)
        .content('M', "Language", "", "text/plain", b"eng", plain)
        .content('M', "Description", "", "text/plain", "Ünïcode description".as_bytes(), zstd)
        .content('M', "Counter", "", "text/plain", b"text/html=320", xz)
        .content('C', "Main_Page", "Main Page", HTML, b"<html>main page</html>", zstd)
        .redirect('W', "mainPage", "", 'C', "Main_Page")
        .content('C', "Albert_Einstein", "Albert Einstein", HTML, b"<html>Albert Einstein, physicist</html>", zstd)
        .content('C', "Albert_Einstein's_brain", "Albert Einstein's brain", HTML, b"<html>brain</html>", xzc)
        .redirect('C', "Albert_E.", "Albert E.", 'C', "Albert_Einstein")
        .redirect('C', "Einstein", "Einstein", 'C', "Albert_Einstein")
        .content('C', "Einstein_(crater)", "Einstein (crater)", HTML, b"<html>crater</html>", xzl)
        .content('C', "Einstein_family", "Einstein family", HTML, b"<html>family</html>", zstd_ext)
        .content('C', "Water", "Water", HTML, b"<html>H2O</html>", plain_ext)
        .content('C', "Water_cycle", "Water cycle", HTML, b"<html>cycle</html>", xz)
        .content('C', "Water_(molecule)", "Water (molecule)", HTML, b"<html>molecule</html>", xzl)
        .content('C', "water_polo", "water polo", HTML, b"<html>polo</html>", zstd)
        .content('C', "EBay", "eBay", HTML, b"<html>auctions</html>", plain)
        .content('C', "style.css", "", "text/css", b"body{}", plain)
        .content('C', "Empty", "Empty", HTML, b"", plain)
        .content('C', "Empty_zstd", "Empty zstd", HTML, b"", zstd)
        .content('C', "Empty_xz", "Empty xz", HTML, b"", xz)
        .content('C', "Empty_xzl", "Empty xzl", HTML, b"", xzl)
        .content('C', "Empty_xzc", "Empty xzc", HTML, b"", xzc)
        .content('C', "Empty_ext", "Empty ext", HTML, b"", plain_ext)
        .redirect('C', "Loop_A", "Loop A", 'C', "Loop_B")
        .redirect('C', "Loop_B", "Loop B", 'C', "Loop_A")
        .other('C', "Dangling", Kind::RedirectRaw(9_999_999))
        .other('C', "Gone", Kind::Deleted)
        .other('C', "Linked", Kind::LinkTarget);
    // A chain Chain_01 -> ... -> Chain_11 -> Albert_Einstein: 11 hops from
    // Chain_01, 10 from Chain_02.
    for k in 1..=11 {
        let path = format!("Chain_{k:02}");
        if k == 11 {
            b.redirect('C', &path, "", 'C', "Albert_Einstein");
        } else {
            b.redirect('C', &path, "", 'C', &format!("Chain_{:02}", k + 1));
        }
    }
    for i in 0..300 {
        let path = format!("Topic_{i:03}");
        let title = format!("Topic {i:03}");
        b.content('C', &path, &title, HTML, &topic_html(i), all[i % all.len()]);
    }
    b.main = Main::Header('W', "mainPage".into());
    b
}

/// An old-scheme (major 5) file: articles in 'A', images in 'I', header
/// title list, main page set directly in the header.
pub fn old_scheme() -> Builder {
    let mut b = Builder::new(5, 0);
    b.titles = Titles::Header;
    let c0 = b.cluster(Comp::Xz, false);
    let c1 = b.cluster(Comp::None, false);
    b.content('A', "Main_Page", "Main Page", HTML, b"<html>old main</html>", c0)
        .content('A', "Water", "Water", HTML, b"<html>old water</html>", c0)
        .redirect('A', "H2O", "H2O", 'A', "Water")
        .content('I', "logo.png", "", "image/png", b"\x89PNG", c1)
        .content('-', "style.css", "", "text/css", b"p{}", c1)
        .content('M', "Title", "", "text/plain", b"Old Library", c1);
    for i in 0..40 {
        b.content('A', &format!("Topic_{i:03}"), &format!("Topic {i:03}"), HTML, &topic_html(i), if i % 2 == 0 { c0 } else { c1 });
    }
    b.main = Main::Header('A', "Main_Page".into());
    b
}

/// Run `f` on another thread; fail if it panics or takes longer than `secs`.
pub fn watchdog<T: Send + 'static>(secs: u64, what: String, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let r = f();
        let _ = tx.send(r);
    });
    match rx.recv_timeout(Duration::from_secs(secs)) {
        Ok(v) => v,
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("{what}: no answer within {secs} s (a hang?)"),
        Err(mpsc::RecvTimeoutError::Disconnected) => panic!("{what}: the reader panicked"),
    }
}

/// Use every public reading path on a (possibly broken) file. Returns how
/// many calls gave an error, or None when it did not open.
pub fn exercise(path: &Path) -> Option<usize> {
    let zim = Zim::open(path).ok()?;
    let mut errors = 0usize;
    let mut count = |ok: bool| {
        if !ok {
            errors += 1;
        }
    };
    count(zim.metadata("Title").is_ok());
    count(zim.metadata_keys().is_ok());
    count(zim.main_page().is_ok());
    count(zim.title_index_kind().is_ok());
    for i in 0..zim.entry_count().min(2000) {
        match zim.entry_at(i) {
            Ok(e) => {
                count(zim.resolve(&e).is_ok());
                count(zim.read(&e).is_ok());
            }
            Err(_) => count(false),
        }
    }
    for q in ["a", "Albert", "einstein", "Topic 1", "water", "zzz"] {
        count(zim.search_titles(q, 20).is_ok());
    }
    for p in ["Albert_Einstein", "Water", "nope"] {
        count(zim.content_by_path(p).is_ok());
    }
    Some(errors)
}

/// Tiny deterministic generator for the flip tests.
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}
