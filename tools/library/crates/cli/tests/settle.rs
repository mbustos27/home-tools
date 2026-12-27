//! `library settle` end to end: what it changes (only basis, note and checked date), what it refuses, and that it never half-applies.
use assert_cmd::Command;
use std::fs;
use std::path::PathBuf;

struct Lib {
    dir: tempfile::TempDir,
}

impl Lib {
    /// A library holding `tools/kiwix.zip`, `zim/a.zim` and `zim/b.zim`, all recorded with basis unknown, and `doc.txt` recorded as cc0.
    fn new() -> Lib {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib");
        fs::create_dir_all(root.join("tools")).unwrap();
        fs::create_dir_all(root.join("zim")).unwrap();
        fs::write(root.join("tools/kiwix.zip"), b"zip").unwrap();
        fs::write(root.join("zim/a.zim"), b"aaa").unwrap();
        fs::write(root.join("zim/b.zim"), b"bbb").unwrap();
        fs::write(root.join("doc.txt"), b"doc").unwrap();
        let lib = Lib { dir };
        assert_eq!(lib.add(&["tools", "zim"], "unknown").0, 0);
        assert_eq!(lib.add(&["doc.txt"], "cc0").0, 0);
        lib
    }
    fn root(&self) -> PathBuf {
        self.dir.path().join("lib")
    }
    fn add(&self, paths: &[&str], basis: &str) -> (i32, String) {
        let mut args = vec!["add"];
        args.extend(paths);
        args.extend(["--source", "https://example.org/", "--basis", basis, "--note", "from the shelf list", "--apply"]);
        self.run(&args)
    }
    fn run(&self, args: &[&str]) -> (i32, String) {
        let out = Command::cargo_bin("library").unwrap().env_remove("LIBRARY_ROOT").args(args).arg("--root").arg(self.root()).output().unwrap();
        (out.status.code().unwrap(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }
    fn settle(&self, paths: &[&str], basis: &str, extra: &[&str]) -> (i32, String) {
        let mut args = vec!["settle"];
        args.extend(paths);
        args.extend(["--basis", basis, "--note", "GPLv3+, read on the Kiwix download page"]);
        args.extend(extra);
        self.run(&args)
    }
    fn manifest(&self) -> String {
        fs::read_to_string(self.root().join("manifest.csv")).unwrap()
    }
    fn row(&self, path: &str) -> Vec<String> {
        self.manifest().lines().find(|l| l.starts_with(&format!("{path},"))).map(|l| l.split(',').map(String::from).collect()).unwrap_or_default()
    }
}

#[test]
fn a_preview_shows_the_change_and_writes_nothing() {
    let lib = Lib::new();
    let before = lib.manifest();
    let (code, out) = lib.settle(&["tools/kiwix.zip"], "software", &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("would settle tools/kiwix.zip  unknown -> software") && out.contains("Nothing written"), "{out}");
    assert_eq!(lib.manifest(), before);
}

#[test]
fn apply_settles_the_row_with_a_dated_reason_and_verify_goes_quiet_for_it() {
    let lib = Lib::new();
    let (code, out) = lib.settle(&["tools/kiwix.zip"], "software", &["--apply"]);
    assert_eq!(code, 0, "{out}");
    let manifest = lib.manifest();
    assert!(manifest.contains(",software,"), "{manifest}");
    assert!(manifest.contains("settled ") && manifest.contains(" as software: GPLv3+, read on the Kiwix download page"), "{manifest}");
    let (_, verify) = lib.run(&["verify"]);
    assert!(!verify.contains("rights-unsettled  tools/kiwix.zip"), "{verify}");
    assert!(verify.contains("rights-unsettled  zim/a.zim"), "the rows that were not named stay flagged: {verify}");
}

#[test]
fn only_the_basis_the_note_and_the_checked_date_change() {
    let lib = Lib::new();
    let before = lib.row("tools/kiwix.zip");
    lib.settle(&["tools/kiwix.zip"], "software", &["--apply"]);
    let after = lib.row("tools/kiwix.zip");
    // columns: path, sha256, bytes, source, basis, note..., checked, added (the note holds commas, so compare the ends)
    assert_eq!((&after[0], &after[1], &after[2], &after[3]), (&before[0], &before[1], &before[2], &before[3]));
    assert_eq!(after.last(), before.last(), "the added date must not move");
    assert_eq!(after[4], "software");
}

#[test]
fn a_folder_settles_every_row_below_it_and_skips_the_already_settled() {
    let lib = Lib::new();
    let (code, out) = lib.settle(&["."], "cc-by-sa", &["--apply"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("3 to settle as cc-by-sa, 1 skipped") && out.contains("skip doc.txt  already cc0"), "{out}");
    assert!(lib.row("doc.txt")[4] == "cc0", "a settled basis must survive");
    assert_eq!(lib.run(&["verify"]).0, 0);
}

#[test]
fn a_settled_basis_is_replaced_only_when_change_is_given() {
    let lib = Lib::new();
    let (code, out) = lib.settle(&["doc.txt"], "public-domain", &["--apply"]);
    assert_eq!(code, 0);
    assert!(out.contains("0 to settle") && out.contains("--change"), "{out}");
    assert_eq!(lib.row("doc.txt")[4], "cc0");
    let (code, out) = lib.settle(&["doc.txt"], "public-domain", &["--change", "--apply"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(lib.row("doc.txt")[4], "public-domain");
}

#[test]
fn one_unmatched_target_stops_everything_and_nothing_is_written() {
    let lib = Lib::new();
    let before = lib.manifest();
    let (code, out) = lib.settle(&["zim/a.zim", "zim/typo.zim"], "cc-by-sa", &["--apply"]);
    assert_eq!(code, 4, "{out}");
    assert!(out.contains("no manifest row matches zim/typo.zim") && out.contains("everything named or to nothing"), "{out}");
    assert_eq!(lib.manifest(), before);
}

#[test]
fn a_note_is_required_and_unknown_is_not_a_basis_to_settle_to() {
    let lib = Lib::new();
    let (code, out) = lib.run(&["settle", "zim/a.zim", "--basis", "cc-by-sa", "--note", "  ", "--apply"]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("--note"), "{out}");
    let (code, out) = lib.run(&["settle", "zim/a.zim", "--basis", "cc-by-sa"]);
    assert_eq!(code, 2, "a missing --note is a usage error: {out}");
    let (code, out) = lib.run(&["settle", "zim/a.zim", "--basis", "unknown", "--note", "x"]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("changes nothing"), "{out}");
}

#[test]
fn a_path_that_could_escape_the_root_is_refused() {
    let lib = Lib::new();
    let (code, out) = lib.settle(&["../outside"], "cc0", &["--apply"]);
    assert_eq!(code, 4, "{out}");
}

#[test]
fn an_absolute_path_inside_the_root_works() {
    let lib = Lib::new();
    let abs = lib.root().join("zim").join("a.zim");
    let (code, out) = lib.settle(&[abs.to_str().unwrap()], "cc-by-sa", &["--apply"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(lib.row("zim/a.zim")[4], "cc-by-sa");
}

#[test]
fn a_held_lock_or_a_missing_manifest_stops_it() {
    let lib = Lib::new();
    fs::write(lib.root().join("manifest.csv.library-lock"), "held\n").unwrap();
    let before = lib.manifest();
    let (code, out) = lib.settle(&["zim/a.zim"], "cc0", &["--apply"]);
    assert_eq!(code, 4);
    assert!(out.contains("another run"), "{out}");
    assert_eq!(lib.manifest(), before);
    fs::remove_file(lib.root().join("manifest.csv.library-lock")).unwrap();
    fs::remove_file(lib.root().join("manifest.csv")).unwrap();
    assert_eq!(lib.settle(&["zim/a.zim"], "cc0", &[]).0, 4);
}

#[test]
fn the_lock_is_released_after_an_apply() {
    let lib = Lib::new();
    lib.settle(&["zim/a.zim"], "cc0", &["--apply"]);
    assert!(!lib.root().join("manifest.csv.library-lock").exists());
}
