//! Untrusted input: broken files give errors, never a panic or a hang.

mod common;

use common::{Builder, Comp, Rng};
use library_zim::{Zim, ZimError};
use std::path::{Path, PathBuf};

fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

fn patch_u32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn patch_u64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

fn open_err(bytes: &[u8]) -> ZimError {
    let dir = tempfile::tempdir().unwrap();
    let p = write(dir.path(), "bad.zim", bytes);
    Zim::open(&p).expect_err("a broken file opened")
}

/// Run `exercise` on `bytes` under a watchdog.
fn survive(bytes: Vec<u8>, what: String) -> Option<usize> {
    let dir = tempfile::tempdir().unwrap();
    let p = write(dir.path(), "x.zim", &bytes);
    let r = common::watchdog(30, what, move || common::exercise(&p));
    drop(dir);
    r
}

#[test]
fn bad_magic_tiny_and_empty_files() {
    let mut b = common::standard().build().bytes;
    b[0] ^= 0xFF;
    assert!(matches!(open_err(&b), ZimError::NotZim { .. }));
    assert!(matches!(open_err(b"PK\x03\x04 a zip file, not a zim"), ZimError::NotZim { .. }));
    assert!(matches!(open_err(&[]), ZimError::Corrupt { .. }));
    assert!(matches!(open_err(&library_zim::MAGIC.to_le_bytes()), ZimError::Corrupt { .. }));
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(Zim::open(dir.path().join("missing.zim")), Err(ZimError::Io { .. })));
}

#[test]
fn unsupported_major_versions() {
    for major in [0u16, 4, 7, 0xFFFF] {
        let mut b = common::standard().build().bytes;
        b[4..6].copy_from_slice(&major.to_le_bytes());
        match open_err(&b) {
            ZimError::UnsupportedVersion { major: m, minor: 3 } => assert_eq!(m, major),
            e => panic!("{e}"),
        }
    }
}

#[test]
fn huge_claimed_counts_and_positions_fail_at_open() {
    let base = common::standard().build().bytes;
    let cases: [(&str, usize, u64, bool); 8] = [
        ("MIME list inside the header", 56, 40, true),
        ("entry count", 24, 0xFFFF_FFFF, false),
        ("cluster count", 28, 0xFFFF_FFFF, false),
        ("URL list position", 32, u64::MAX - 3, true),
        ("title list position", 40, 1 << 60, true),
        ("cluster list position", 48, 79, true),
        ("MIME list position", 56, 1 << 40, true),
        ("checksum position", 72, 1 << 50, true),
    ];
    for (what, at, v, wide) in cases {
        let mut b = base.clone();
        if wide {
            patch_u64(&mut b, at, v);
        } else {
            patch_u32(&mut b, at, v as u32);
        }
        let e = open_err(&b);
        assert!(matches!(e, ZimError::Corrupt { .. }), "{what}: {e}");
    }
}

#[test]
fn a_cluster_offset_past_the_end_is_corrupt() {
    let built = common::standard().build();
    let mut b = built.bytes.clone();
    let len = b.len() as u64;
    patch_u64(&mut b, built.cluster_ptr_pos as usize + 8, len + 100); // cluster 1
    let dir = tempfile::tempdir().unwrap();
    let zim = Zim::open(write(dir.path(), "c.zim", &b)).unwrap();
    for p in ["Main_Page", "EBay"] {
        // Main_Page is in cluster 1; EBay in cluster 0, whose end is cluster 1's start.
        let e = zim.content_by_path(p).unwrap().unwrap();
        match zim.read(&e) {
            Err(ZimError::Corrupt { what, .. }) => assert!(what.contains("cluster"), "{what}"),
            other => panic!("{p}: {other:?}"),
        }
    }
    // Other clusters still read.
    let w = zim.content_by_path("Water_cycle").unwrap().unwrap();
    assert_eq!(zim.read(&w).unwrap(), b"<html>cycle</html>");
}

#[test]
fn a_dirent_pointing_at_a_missing_cluster_or_blob_is_corrupt() {
    let built = common::standard().build();
    let i = built.idx('C', "Water_cycle") as usize;
    let at = built.dirent_offsets[i] as usize;
    let dir = tempfile::tempdir().unwrap();
    let mut b = built.bytes.clone();
    patch_u32(&mut b, at + 8, 999); // cluster number
    let zim = Zim::open(write(dir.path(), "c.zim", &b)).unwrap();
    let e = zim.content_by_path("Water_cycle").unwrap().unwrap();
    assert!(matches!(zim.read(&e), Err(ZimError::Corrupt { .. })));
    let mut b = built.bytes.clone();
    patch_u32(&mut b, at + 12, 999); // blob number
    let zim = Zim::open(write(dir.path(), "b.zim", &b)).unwrap();
    let e = zim.content_by_path("Water_cycle").unwrap().unwrap();
    match zim.read(&e) {
        Err(ZimError::Corrupt { what, .. }) => assert!(what.contains("blob 999"), "{what}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_blob_table_claiming_more_blobs_than_bytes_is_corrupt() {
    let built = common::standard().build();
    let dir = tempfile::tempdir().unwrap();
    // Plain cluster 0: first offset just after the info byte.
    let mut b = built.bytes.clone();
    patch_u32(&mut b, built.cluster_offsets[0] as usize + 1, 0x00F0_0000);
    let zim = Zim::open(write(dir.path(), "p.zim", &b)).unwrap();
    let e = zim.content_by_path("EBay").unwrap().unwrap();
    match zim.read(&e) {
        Err(ZimError::Corrupt { what, .. }) => assert!(what.contains("claims"), "{what}"),
        other => panic!("{other:?}"),
    }
    // Same lie inside a compressed cluster, built with a lying table.
    let mut builder = common::standard();
    let c = builder.cluster(Comp::Zstd, false);
    builder.content('C', "Liar", "Liar", common::HTML, b"x", c);
    let mut built = builder.build();
    let off = built.cluster_offsets[c] as usize;
    let mut raw = Vec::new();
    raw.extend_from_slice(&4000u32.to_le_bytes());
    raw.extend_from_slice(&4001u32.to_le_bytes());
    raw.push(b'x');
    let z = ruzstd::encoding::compress_to_vec(&raw[..], ruzstd::encoding::CompressionLevel::Fastest);
    let old_len = built.cluster_offsets.get(c + 1).map(|&n| n as usize - off).unwrap();
    assert!(z.len() < old_len, "replacement must fit");
    built.bytes[off + 1..off + 1 + z.len()].copy_from_slice(&z);
    let zim = Zim::open(write(dir.path(), "z.zim", &built.bytes)).unwrap();
    let e = zim.content_by_path("Liar").unwrap().unwrap();
    match zim.read(&e) {
        Err(ZimError::Corrupt { what, .. }) => assert!(what.contains("claims"), "{what}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn unknown_compression_is_reported() {
    let built = common::standard().build();
    let dir = tempfile::tempdir().unwrap();
    for code in [2u8, 3, 6, 0x0F, 0x45] {
        let mut b = built.bytes.clone();
        b[built.cluster_offsets[1] as usize] = code;
        let zim = Zim::open(write(dir.path(), "u.zim", &b)).unwrap();
        let e = zim.content_by_path("Main_Page").unwrap().unwrap();
        assert!(matches!(zim.read(&e), Err(ZimError::UnsupportedCompression { cluster: 1, .. })), "code {code}");
    }
}

#[test]
fn corrupt_zstd_and_xz_payloads_are_errors() {
    let built = common::standard().build();
    let dir = tempfile::tempdir().unwrap();
    // (cluster, an entry in it)
    for (c, path) in [(1usize, "Main_Page"), (2, "Water_cycle"), (3, "Einstein_(crater)"), (5, "Einstein_family"), (6, "Albert_Einstein's_brain")] {
        let start = built.cluster_offsets[c] as usize;
        // Magic destroyed: always an error.
        let mut b = built.bytes.clone();
        b[start + 1..start + 4].copy_from_slice(b"BAD");
        let zim = Zim::open(write(dir.path(), "m.zim", &b)).unwrap();
        let e = zim.content_by_path(path).unwrap().unwrap();
        assert!(matches!(zim.read(&e), Err(ZimError::Decompress { .. })), "cluster {c}");
        // Payload truncated by moving the next cluster's start back: an error.
        let next = built.cluster_offsets[c + 1] as usize;
        for keep in [8usize, (next - start) / 2, next - start - 3] {
            let mut b = built.bytes.clone();
            patch_u64(&mut b, built.cluster_ptr_pos as usize + 8 * (c + 1), (start + keep) as u64);
            let zim = Zim::open(write(dir.path(), "t.zim", &b)).unwrap();
            let e = zim.content_by_path(path).unwrap().unwrap();
            assert!(zim.read(&e).is_err(), "cluster {c} cut to {keep} bytes read fine");
        }
        // Random flips in the payload: never a panic or a hang.
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ c as u64);
        for round in 0..40 {
            let mut b = built.bytes.clone();
            for _ in 0..1 + rng.below(3) {
                let at = start + 1 + rng.below(next - start - 1);
                b[at] ^= 1 << rng.below(8);
            }
            let p = write(dir.path(), &format!("f{c}_{round}.zim"), &b);
            let path = path.to_string();
            common::watchdog(20, format!("cluster {c} flip round {round}"), move || {
                let zim = Zim::open(&p).unwrap();
                let e = zim.content_by_path(&path).unwrap().unwrap();
                let _ = zim.read(&e);
            });
        }
    }
}

#[test]
fn truncated_files_fail_to_open() {
    let built = common::standard().build();
    let len = built.bytes.len();
    let mut cuts: Vec<usize> = (0..len).step_by(997).collect();
    cuts.extend([1, 3, 79, 80, 81, len - 17, len - 16, len - 1]);
    for c in &built.cluster_offsets {
        cuts.push(*c as usize + 1);
    }
    for cut in cuts {
        let r = survive(built.bytes[..cut].to_vec(), format!("cut at {cut}"));
        assert!(r.is_none(), "file cut at {cut} of {len} opened");
    }
}

#[test]
fn files_cut_after_their_lists_give_errors_not_panics() {
    // Lists first and no checksum: a cut leaves the lists whole and takes
    // dirents and clusters away, so the reads themselves must cope.
    let mut b: Builder = common::standard();
    b.lists_first = true;
    let built = b.build();
    let len = built.bytes.len();
    let lists_end = built.dirent_offsets[0] as usize;
    let mut opened = 0;
    let mut cut = lists_end;
    while cut < len {
        if let Some(errors) = survive(built.bytes[..cut].to_vec(), format!("cut at {cut}")) {
            opened += 1;
            assert!(errors > 0, "file cut at {cut} of {len} read without a single error");
        }
        cut += 613;
    }
    assert!(opened > 10, "the cut files should open; only {opened} did");
    // Uncut, the same file reads with no errors at all except the planted ones.
    let whole = survive(built.bytes.clone(), "whole".into()).unwrap();
    let planted = survive(common::standard().build().bytes, "standard".into()).unwrap();
    assert_eq!(whole, planted);
}

#[test]
fn zeroed_tails_give_errors_not_panics() {
    let built = common::standard().build();
    let len = built.bytes.len();
    for start in (80..len).step_by(1499) {
        let mut b = built.bytes.clone();
        // Keep the lists at the end so the file opens; zero a run before them.
        let end = (start + 4000).min(built.url_ptr_pos as usize);
        if start >= end {
            continue;
        }
        b[start..end].fill(0);
        survive(b, format!("zeroed {start}..{end}"));
    }
}

#[test]
fn random_flips_in_the_header_and_first_dirents() {
    let built = common::standard().build();
    let first_dirents = built.dirent_offsets[0] as usize..built.dirent_offsets[12] as usize;
    let lists = built.url_ptr_pos as usize..built.bytes.len();
    for seed in 1..=150u64 {
        let mut rng = Rng(seed.wrapping_mul(0x2545_F491_4F6C_DD1D));
        for (name, region) in [("header", 0..80), ("dirents", first_dirents.clone()), ("lists", lists.clone())] {
            let mut b = built.bytes.clone();
            for _ in 0..1 + rng.below(4) {
                let at = region.start + rng.below(region.len());
                b[at] ^= 1 << rng.below(8);
            }
            survive(b, format!("seed {seed} {name}"));
        }
    }
}

#[test]
fn the_standard_fixture_has_only_the_planted_errors() {
    // So that "errors > 0" above means something: the intact file reads with
    // exactly the errors planted in it (loop, dangling, 11-hop chain, the
    // deleted and link-target entries), each counted for resolve and/or read.
    let errors = survive(common::standard().build().bytes, "standard".into()).unwrap();
    // Loop_A, Loop_B, Dangling, Chain_01: resolve and read fail (2 each);
    // Gone, Linked: read fails (1 each); X listing reads fine.
    assert_eq!(errors, 4 * 2 + 2);
}

#[test]
fn a_plain_blob_running_past_its_cluster_is_corrupt_not_cut_short() {
    let built = common::standard().build();
    let dir = tempfile::tempdir().unwrap();
    let zim = Zim::open(write(dir.path(), "ok.zim", &built.bytes)).unwrap();
    let e = zim.content_by_path("EBay").unwrap().unwrap();
    let library_zim::EntryKind::Content { cluster: 0, blob } = e.kind else { panic!("{:?}", e.kind) };
    let start = built.cluster_offsets[0] as usize;
    let data_len = built.cluster_offsets[1] as usize - start - 1;
    let mut b = built.bytes.clone();
    patch_u32(&mut b, start + 1 + 4 * (blob as usize + 1), (data_len + 10) as u32);
    let zim = Zim::open(write(dir.path(), "past.zim", &b)).unwrap();
    match zim.read(&e) {
        Err(ZimError::Corrupt { what, .. }) => assert!(what.contains("outside the cluster data"), "{what}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_title_listing_longer_than_the_entry_count_is_corrupt() {
    let built = common::standard().build();
    let listing = *built.cluster_offsets.last().unwrap() as usize; // plain, one blob
    let n = built.entries.len();
    let mut b = built.bytes.clone();
    patch_u32(&mut b, listing + 1 + 4, (8 + 4 * (n + 1)) as u32);
    let dir = tempfile::tempdir().unwrap();
    let zim = Zim::open(write(dir.path(), "l.zim", &b)).unwrap();
    match zim.title_index_kind() {
        Err(ZimError::Corrupt { what, .. }) => assert!(what.contains("listing/titleOrdered/v1"), "{what}"),
        other => panic!("{other:?}"),
    }
    assert!(zim.search_titles("Water", 10).is_err(), "unknown is not fine: no silent empty result");
}

#[test]
fn a_mime_list_over_64_kib_is_refused() {
    let mut b = common::standard();
    let long = "a".repeat(70_000);
    b.content('C', "Odd", "Odd", &long, b"x", 0);
    match open_err(&b.build().bytes) {
        ZimError::Corrupt { what, .. } => assert!(what.contains("MIME type list"), "{what}"),
        e => panic!("{e}"),
    }
}

#[test]
fn a_blob_number_equal_to_the_blob_count_is_refused_in_a_plain_cluster() {
    let built = common::standard().build();
    let i = built.idx('C', "EBay") as usize;
    let at = built.dirent_offsets[i] as usize;
    let start = built.cluster_offsets[0] as usize;
    let first = u32::from_le_bytes(built.bytes[start + 1..start + 5].try_into().unwrap());
    let count = first / 4 - 1;
    let mut b = built.bytes.clone();
    patch_u32(&mut b, at + 12, count);
    let dir = tempfile::tempdir().unwrap();
    let zim = Zim::open(write(dir.path(), "n.zim", &b)).unwrap();
    let e = zim.content_by_path("EBay").unwrap().unwrap();
    match zim.read(&e) {
        Err(ZimError::Corrupt { what, .. }) => assert!(what.contains(&format!("blob {count} asked for but the cluster has {count} blobs")), "{what}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_last_cluster_ends_at_the_checksum() {
    // A plain last cluster (no listing after it in this layout) whose last
    // blob is stretched into the 16 checksum bytes: refused, not read.
    let mut builder = common::standard();
    builder.titles = common::Titles::Header;
    builder.minor = 2;
    let c = builder.cluster(Comp::None, false);
    builder.content('C', "Last", "Last", common::HTML, b"last blob", c);
    let built = builder.build();
    let start = *built.cluster_offsets.last().unwrap() as usize;
    assert_eq!(start, built.cluster_offsets[c] as usize, "the plain cluster is the last one");
    let dir = tempfile::tempdir().unwrap();
    let zim = Zim::open(write(dir.path(), "ok.zim", &built.bytes)).unwrap();
    assert_eq!(zim.read(&zim.content_by_path("Last").unwrap().unwrap()).unwrap(), b"last blob");
    let mut b = built.bytes.clone();
    let into_checksum = built.checksum_pos as usize + 8 - (start + 1);
    patch_u32(&mut b, start + 1 + 4, into_checksum as u32);
    let zim = Zim::open(write(dir.path(), "cs.zim", &b)).unwrap();
    match zim.read(&zim.content_by_path("Last").unwrap().unwrap()) {
        Err(ZimError::Corrupt { what, .. }) => assert!(what.contains("outside the cluster data"), "{what}"),
        other => panic!("{other:?}"),
    }
}
