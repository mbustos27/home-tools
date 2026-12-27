//! The command line end to end, on throwaway folders: what each command prints, what it exits with, and above all what it never writes.
use assert_cmd::Command;
use std::fs;
use std::path::{Path, PathBuf};

struct Lib {
    dir: tempfile::TempDir,
}

impl Lib {
    fn new() -> Lib {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("lib")).unwrap();
        Lib { dir }
    }
    fn root(&self) -> PathBuf {
        self.dir.path().join("lib")
    }
    fn put(&self, rel: &str, bytes: &[u8]) {
        let path = self.root().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn cmd(&self, args: &[&str]) -> Command {
        let mut cmd = Command::cargo_bin("library").unwrap();
        cmd.env_remove("LIBRARY_ROOT").args(args).arg("--root").arg(self.root());
        cmd
    }
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let out = self.cmd(args).output().unwrap();
        (out.status.code().unwrap(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
    }
    fn add(&self, paths: &[&str], basis: &str) -> (i32, String, String) {
        let mut args = vec!["add"];
        args.extend(paths);
        args.extend(["--source", "https://example.org/", "--basis", basis, "--apply"]);
        self.run(&args)
    }
    fn manifest_text(&self) -> String {
        fs::read_to_string(self.root().join("manifest.csv")).unwrap_or_default()
    }
}

fn tree(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push((p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), fs::read(&p).unwrap()));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn add_without_apply_shows_what_it_would_do_and_writes_nothing() {
    let lib = Lib::new();
    lib.put("books/capital.txt", b"workers of the world");
    let before = tree(&lib.root());
    let (code, out, _) = lib.run(&["add", "books", "--source", "https://example.org/", "--basis", "public-domain"]);
    assert_eq!(code, 0);
    assert!(out.contains("would add books/capital.txt"), "{out}");
    assert!(out.contains("Nothing written"), "{out}");
    assert_eq!(tree(&lib.root()), before);
}

#[test]
fn add_with_apply_writes_the_manifest_and_leaves_the_files_alone() {
    let lib = Lib::new();
    lib.put("books/capital.txt", b"workers of the world");
    let before = tree(&lib.root());
    let (code, out, _) = lib.add(&["books"], "public-domain");
    assert_eq!(code, 0, "{out}");
    let text = lib.manifest_text();
    assert!(text.contains("books/capital.txt,"), "{text}");
    assert!(text.contains("https://example.org/,public-domain,"), "{text}");
    let after = tree(&lib.root());
    let content_only: Vec<_> = after.iter().filter(|(p, _)| p != "manifest.csv").cloned().collect();
    assert_eq!(content_only, before);
    assert!(!lib.root().join("manifest.csv.library-tmp").exists());
}

#[test]
fn adding_the_same_files_again_adds_nothing() {
    let lib = Lib::new();
    lib.put("a.txt", b"one");
    assert_eq!(lib.add(&["a.txt"], "cc0").0, 0);
    let first = lib.manifest_text();
    let (code, out, _) = lib.add(&["a.txt"], "cc0");
    assert_eq!(code, 0);
    assert!(out.contains("0 to add, 1 already listed"), "{out}");
    assert_eq!(lib.manifest_text(), first);
}

#[test]
fn add_refuses_a_listed_file_whose_contents_changed_and_does_not_replace_the_row() {
    let lib = Lib::new();
    lib.put("a.txt", b"one");
    lib.add(&["a.txt"], "cc0");
    let first = lib.manifest_text();
    lib.put("a.txt", b"two");
    let (code, _, err) = lib.add(&["a.txt"], "cc0");
    assert_eq!(code, 1);
    assert!(err.contains("different contents"), "{err}");
    assert_eq!(lib.manifest_text(), first);
}

#[test]
fn add_refuses_paths_outside_the_root() {
    let lib = Lib::new();
    fs::write(lib.dir.path().join("outside.txt"), b"x").unwrap();
    let outside = lib.dir.path().join("outside.txt");
    let (code, _, err) = lib.run(&["add", outside.to_str().unwrap(), "--source", "x", "--basis", "cc0", "--apply"]);
    assert_eq!(code, 4);
    assert!(err.contains("not inside"), "{err}");
    assert!(!lib.root().join("manifest.csv").exists());
}

#[test]
fn add_does_not_list_the_manifest_itself() {
    let lib = Lib::new();
    lib.put("a.txt", b"one");
    lib.add(&["a.txt"], "cc0");
    lib.put("b.txt", b"two");
    let (code, out, _) = lib.add(&["."], "cc0");
    assert_eq!(code, 0, "{out}");
    let text = lib.manifest_text();
    assert!(!text.contains("manifest.csv,"), "{text}");
    assert!(text.contains("b.txt,"), "{text}");
}

#[test]
fn an_empty_source_and_an_unknown_basis_are_refused_before_anything_is_read() {
    let lib = Lib::new();
    lib.put("a.txt", b"one");
    let (code, _, err) = lib.run(&["add", "a.txt", "--source", " ", "--basis", "cc0"]);
    assert_eq!(code, 4);
    assert!(err.contains("--source"), "{err}");
    let (code, _, err) = lib.run(&["add", "a.txt", "--source", "x", "--basis", "free"]);
    assert_eq!(code, 2);
    assert!(err.contains("library basis"), "{err}");
}

#[test]
fn verify_passes_on_a_library_that_matches() {
    let lib = Lib::new();
    lib.put("a.txt", b"one");
    lib.put("deep/b.txt", b"two");
    lib.add(&["."], "public-domain");
    let (code, out, _) = lib.run(&["verify"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("OK: 2 items match"), "{out}");
}

#[test]
fn verify_names_a_changed_file() {
    let lib = Lib::new();
    lib.put("a.txt", b"one");
    lib.add(&["a.txt"], "cc0");
    lib.put("a.txt", b"uno");
    let (code, out, _) = lib.run(&["verify"]);
    assert_eq!(code, 1);
    assert!(out.contains("changed           a.txt"), "{out}");
}

#[test]
fn verify_names_a_resized_file_without_reading_it_and_quick_still_sees_it() {
    let lib = Lib::new();
    lib.put("a.txt", b"one");
    lib.add(&["a.txt"], "cc0");
    lib.put("a.txt", b"longer");
    for args in [&["verify"][..], &["verify", "--quick"][..]] {
        let (code, out, _) = lib.run(args);
        assert_eq!(code, 1);
        assert!(out.contains("size-changed") && out.contains("manifest says 3 bytes, found 6 bytes"), "{out}");
    }
}

#[test]
fn quick_cannot_see_a_same_size_change_and_the_full_run_can() {
    let lib = Lib::new();
    lib.put("a.txt", b"one");
    lib.add(&["a.txt"], "cc0");
    lib.put("a.txt", b"uno");
    assert_eq!(lib.run(&["verify", "--quick"]).0, 0);
    assert_eq!(lib.run(&["verify"]).0, 1);
}

#[test]
fn verify_names_a_missing_file_and_an_unlisted_one() {
    let lib = Lib::new();
    lib.put("a.txt", b"one");
    lib.add(&["a.txt"], "cc0");
    fs::remove_file(lib.root().join("a.txt")).unwrap();
    lib.put("new.txt", b"fresh");
    let (code, out, _) = lib.run(&["verify"]);
    assert_eq!(code, 1);
    assert!(out.contains("missing           a.txt"), "{out}");
    assert!(out.contains("unlisted          new.txt"), "{out}");
    assert!(!out.contains("manifest.csv"), "{out}");
}

#[test]
fn verify_notices_a_file_whose_name_differs_only_in_letter_case_as_the_same_file() {
    let lib = Lib::new();
    lib.put("Books/A.txt", b"one");
    lib.add(&["Books"], "cc0");
    let text = lib.manifest_text().replace("Books/A.txt", "books/a.txt");
    fs::write(lib.root().join("manifest.csv"), text).unwrap();
    assert_eq!(lib.run(&["verify"]).0, 0);
}

#[test]
fn rights_left_unknown_keep_verify_and_status_at_attention() {
    let lib = Lib::new();
    lib.put("a.txt", b"one");
    lib.add(&["a.txt"], "unknown");
    let (code, out, _) = lib.run(&["verify"]);
    assert_eq!(code, 1);
    assert!(out.contains("rights-unsettled  a.txt"), "{out}");
    let (code, out, _) = lib.run(&["status"]);
    assert_eq!(code, 1);
    assert!(out.contains("1 items have basis unknown"), "{out}");
}

#[test]
fn status_reports_size_and_basis_and_exits_clean() {
    let lib = Lib::new();
    lib.put("a.txt", &[7u8; 2048]);
    lib.put("b.txt", b"x");
    lib.add(&["a.txt"], "public-domain");
    lib.add(&["b.txt"], "cc-by-sa");
    let (code, out, _) = lib.run(&["status"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("2 items, 2.0 KB"), "{out}");
    assert!(out.contains("public-domain") && out.contains("cc-by-sa") && out.contains("oldest rights check:"), "{out}");
}

#[test]
fn a_root_that_cannot_be_read_is_could_not_determine_not_a_clean_pass() {
    let lib = Lib::new();
    let gone = lib.dir.path().join("not-plugged-in");
    for cmd in ["status", "verify"] {
        let out = Command::cargo_bin("library").unwrap().env_remove("LIBRARY_ROOT").args([cmd, "--root"]).arg(&gone).output().unwrap();
        assert_eq!(out.status.code(), Some(4), "{cmd}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("unlocked"), "{cmd}");
    }
}

#[test]
fn a_missing_manifest_is_could_not_determine() {
    let lib = Lib::new();
    lib.put("a.txt", b"one");
    for cmd in ["status", "verify"] {
        let (code, _, err) = lib.run(&[cmd]);
        assert_eq!(code, 4, "{cmd}");
        assert!(err.contains("library add"), "{err}");
    }
}

#[test]
fn a_manifest_with_problems_is_not_used_and_every_problem_is_listed() {
    let lib = Lib::new();
    fs::write(
        lib.root().join("manifest.csv"),
        "path,sha256,bytes,source,basis,note,checked,added\na,zz,1,x,cc0,,2026-01-01,2026-01-01\nb,zz,1,x,nope,,2026-01-01,2026-01-01\n",
    )
    .unwrap();
    let (code, out, err) = lib.run(&["verify"]);
    assert_eq!(code, 4);
    assert!(err.contains("line 2") && err.contains("line 3"), "{err}");
    assert!(!out.contains("OK"), "{out}");
}

#[test]
fn a_corrupt_manifest_stops_add_from_overwriting_it() {
    let lib = Lib::new();
    lib.put("a.txt", b"one");
    fs::write(lib.root().join("manifest.csv"), "not,a,manifest\n").unwrap();
    let (code, _, _) = lib.add(&["a.txt"], "cc0");
    assert_eq!(code, 4);
    assert_eq!(lib.manifest_text(), "not,a,manifest\n");
}

#[test]
fn basis_lists_every_value() {
    let lib = Lib::new();
    let out = Command::cargo_bin("library").unwrap().arg("basis").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    drop(lib);
    for b in ["public-domain", "cc0", "cc-by", "cc-by-sa", "cc-by-nc-sa", "government-work", "odbl", "gfdl", "permission", "software", "unknown"] {
        assert!(text.contains(b), "{b}");
    }
}

#[test]
fn the_root_can_come_from_the_environment() {
    let lib = Lib::new();
    lib.put("a.txt", b"one");
    lib.add(&["a.txt"], "cc0");
    let out = Command::cargo_bin("library").unwrap().env("LIBRARY_ROOT", lib.root()).arg("verify").output().unwrap();
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn a_manifest_kept_outside_the_root_is_used_and_the_root_has_nothing_unlisted() {
    let lib = Lib::new();
    lib.put("a.txt", b"one");
    let manifest = lib.dir.path().join("elsewhere.csv");
    let m = manifest.to_str().unwrap();
    let (code, _, err) = lib.run(&["add", "a.txt", "--source", "x", "--basis", "cc0", "--apply", "--manifest", m]);
    assert_eq!(code, 0, "{err}");
    let (code, out, _) = lib.run(&["verify", "--manifest", m]);
    assert_eq!(code, 0, "{out}");
}

const SHELVES: &str = "id,shelf,name,method,url,bytes,basis,note,dest,sum\n\
    wiki,core,Wikipedia,download,https://example.org/wiki.zim,53687091200,cc-by-sa,\"2026-06, no pictures\",zim/wiki.zim,https://example.org/wiki.zim.sha256\n\
    dict,core,Wiktionary,download,https://example.org/dict.zim,9126805504,cc-by-sa,,zim/dict.zim,\n\
    site,novels,A mirrored site,mirror,https://example.org/site/,,permission,site invites mirrors,novels/site/,\n\
    book,novels,A book collection,manual,,,unknown,terms to read first,novels/books,\n";

impl Lib {
    fn shelves_file(&self, text: &str) -> PathBuf {
        let path = self.dir.path().join("shelves.csv");
        fs::write(&path, text).unwrap();
        path
    }
    /// `library plan` with the drive's free space forced, so no test depends on a real disk.
    fn plan(&self, shelves: &Path, free_gb: u64, extra: &[&str]) -> (i32, String, String) {
        let out = Command::cargo_bin("library")
            .unwrap()
            .env_remove("LIBRARY_ROOT")
            .env("LIBRARY_FREE_BYTES", (free_gb * 1024 * 1024 * 1024).to_string())
            .args(["plan", "--shelves"])
            .arg(shelves)
            .args(extra)
            .arg("--root")
            .arg(self.root())
            .output()
            .unwrap();
        (out.status.code().unwrap(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

#[test]
fn plan_lays_the_shelf_list_out_with_sizes_and_writes_nothing() {
    let lib = Lib::new();
    lib.put("keep.txt", b"x");
    let shelves = lib.shelves_file(SHELVES);
    let before = tree(lib.dir.path());
    let (code, out, err) = lib.plan(&shelves, 800, &[]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("shelf core") && out.contains("shelf novels"), "{out}");
    assert!(out.contains("todo  wiki") && out.contains("about 50.0 GB"), "{out}");
    assert!(out.contains("look  book") && out.contains("no address yet"), "{out}");
    assert!(out.contains("To fetch: 3 items, about 58.5 GB") && out.contains("1 of unknown size"), "{out}");
    assert!(out.contains("fits with") && out.contains("Nothing was fetched"), "{out}");
    assert_eq!(tree(lib.dir.path()), before);
}

#[test]
fn plan_counts_what_the_manifest_already_holds() {
    let lib = Lib::new();
    lib.put("zim/wiki.zim", b"pretend this is fifty gigabytes");
    lib.add(&["zim/wiki.zim"], "cc-by-sa");
    let shelves = lib.shelves_file(SHELVES);
    let (code, out, _) = lib.plan(&shelves, 800, &["--shelf", "core"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("have  wiki"), "{out}");
    assert!(out.contains("To fetch: 1 items, about 8.5 GB") && out.contains("Already held: 1"), "{out}");
    assert!(!out.contains("shelf novels"), "{out}");
}

#[test]
fn plan_is_at_attention_when_the_fetch_does_not_fit_the_free_space() {
    let lib = Lib::new();
    let shelves = lib.shelves_file(SHELVES);
    let (code, out, _) = lib.plan(&shelves, 120, &[]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("short by 38.5 GB"), "{out}");
    assert_eq!(lib.plan(&shelves, 120, &["--keep-free-gb", "10"]).0, 0);
}

#[test]
fn plan_says_when_the_fetch_is_over_the_budget() {
    let lib = Lib::new();
    let shelves = lib.shelves_file(SHELVES);
    let (code, out, _) = lib.plan(&shelves, 800, &["--budget-gb", "50"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Over the 50 GB budget by 8.5 GB"), "{out}");
    let (code, out, _) = lib.plan(&shelves, 800, &["--budget-gb", "60"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Within the 60 GB budget"), "{out}");
}

#[test]
fn plan_refuses_a_bad_shelf_list_and_names_every_bad_line() {
    let lib = Lib::new();
    let shelves = lib.shelves_file("id,shelf,name,method,url,bytes,basis,note,dest,sum\nA,core,N,download,https://x.org/a,1,cc0,,zim/a,\nb,core,N,fetch,https://x.org/b,1,cc0,,zim/b,\nc,core,N,download,,1,cc0,,zim/c,\n");
    let (code, out, err) = lib.plan(&shelves, 800, &[]);
    assert_eq!(code, 4);
    assert!(err.contains("line 2") && err.contains("line 3") && err.contains("line 4"), "{err}");
    assert!(!out.contains("To fetch"), "{out}");
}

#[test]
fn plan_stops_on_a_missing_shelf_list_an_unknown_shelf_and_an_unreadable_root() {
    let lib = Lib::new();
    let (code, _, err) = lib.plan(&lib.dir.path().join("nope.csv"), 800, &[]);
    assert_eq!((code, err.contains("shelf list")), (4, true), "{err}");
    let shelves = lib.shelves_file(SHELVES);
    let (code, _, err) = lib.plan(&shelves, 800, &["--shelf", "novel"]);
    assert_eq!(code, 4);
    assert!(err.contains("core, novels"), "{err}");
    let out = Command::cargo_bin("library")
        .unwrap()
        .env_remove("LIBRARY_ROOT")
        .args(["plan", "--shelves"])
        .arg(&shelves)
        .arg("--root")
        .arg(lib.dir.path().join("not-plugged-in"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(4));
}

#[test]
fn plan_reads_the_real_free_space_when_not_forced() {
    let lib = Lib::new();
    let shelves = lib.shelves_file("id,shelf,name,method,url,bytes,basis,note,dest,sum\n");
    let out = Command::cargo_bin("library")
        .unwrap()
        .env_remove("LIBRARY_ROOT")
        .env_remove("LIBRARY_FREE_BYTES")
        .args(["plan", "--keep-free-gb", "0", "--shelves"])
        .arg(&shelves)
        .arg("--root")
        .arg(lib.root())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("Free on the drive:"));
}
