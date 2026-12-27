//! `library serve` end to end. A fake `kiwix-serve` (a script that writes its arguments to a file) stands in for the real program, so no downloaded program is ever run by a test.
use assert_cmd::Command;
use std::fs;
use std::net::TcpListener;
use std::path::PathBuf;

struct Lib {
    dir: tempfile::TempDir,
}

impl Lib {
    /// A library with three ZIMs, a zip and a book, all recorded in the manifest.
    fn new() -> Lib {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib");
        fs::create_dir_all(root.join("zim")).unwrap();
        fs::create_dir_all(root.join("tools")).unwrap();
        fs::write(root.join("zim/b-wiki.zim"), b"bbb").unwrap();
        fs::write(root.join("zim/a-law.zim"), b"aaaa").unwrap();
        fs::write(root.join("zim/c-gone.zim"), b"c").unwrap();
        fs::write(root.join("tools/kiwix.zip"), b"zip").unwrap();
        fs::write(root.join("book.epub"), b"book").unwrap();
        let lib = Lib { dir };
        let (code, out) = lib.run(&["add", ".", "--source", "https://example.org/", "--basis", "cc0", "--apply"]);
        assert_eq!(code, 0, "{out}");
        lib
    }
    fn root(&self) -> PathBuf {
        self.dir.path().join("lib")
    }
    fn run(&self, args: &[&str]) -> (i32, String) {
        let out = Command::cargo_bin("library").unwrap().env_remove("LIBRARY_ROOT").args(args).arg("--root").arg(self.root()).output().unwrap();
        (out.status.code().unwrap(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }
    /// A script that records the arguments it was started with, and exits with `code`.
    fn fake(&self, code: i32) -> PathBuf {
        let path = self.dir.path().join("fake-serve.cmd");
        fs::write(&path, format!("@echo off\r\n> \"%~dp0args.txt\" echo %*\r\nexit /b {code}\r\n")).unwrap();
        path
    }
    fn started_with(&self) -> Option<String> {
        fs::read_to_string(self.dir.path().join("args.txt")).ok()
    }
}

fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port()
}

#[test]
fn a_preview_lists_the_zims_and_the_command_and_starts_nothing() {
    let lib = Lib::new();
    fs::remove_file(lib.root().join("zim/c-gone.zim")).unwrap();
    let fake = lib.fake(0);
    let (code, out) = lib.run(&["serve", "--kiwix-serve", fake.to_str().unwrap(), "--port", "8777"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.find("serve  zim/a-law.zim").unwrap() < out.find("serve  zim/b-wiki.zim").unwrap(), "{out}");
    assert!(out.contains("skip   zim/c-gone.zim") && out.contains("not on disk"), "{out}");
    assert!(out.contains("--address=127.0.0.1 --port=8777") && out.contains("http://127.0.0.1:8777/") && out.contains("Nothing started"), "{out}");
    assert!(!out.contains("kiwix.zip") && !out.contains("book.epub"), "only ZIMs are served: {out}");
    assert_eq!(lib.started_with(), None);
}

#[test]
fn run_starts_the_program_with_listen_on_this_machine_only_and_the_listed_zims() {
    let lib = Lib::new();
    fs::remove_file(lib.root().join("zim/c-gone.zim")).unwrap();
    let fake = lib.fake(0);
    let port = free_port().to_string();
    let (code, out) = lib.run(&["serve", "--kiwix-serve", fake.to_str().unwrap(), "--port", &port, "--run"]);
    assert_eq!(code, 0, "{out}");
    // Windows wraps an argument containing `=` in quotes when the program is a .cmd script; a real .exe is handed the plain text.
    let raw = lib.started_with().expect("the fake program should have been started");
    let args = raw.replace('"', "");
    assert!(args.starts_with(&format!("--address=127.0.0.1 --port={port} ")), "{args}");
    let (a, b) = (args.find("a-law.zim").unwrap(), args.find("b-wiki.zim").unwrap());
    assert!(a < b && !args.contains("c-gone") && !args.contains("kiwix.zip"), "{args}");
}

#[test]
fn a_zim_whose_size_changed_or_that_the_manifest_does_not_list_is_not_served() {
    let lib = Lib::new();
    fs::write(lib.root().join("zim/b-wiki.zim"), b"bbbbbbbb").unwrap();
    fs::write(lib.root().join("zim/unlisted.zim"), b"u").unwrap();
    fs::write(lib.root().join("zim/half.zim.library-part"), b"h").unwrap();
    let fake = lib.fake(0);
    let (code, out) = lib.run(&["serve", "--kiwix-serve", fake.to_str().unwrap(), "--port", "8777"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("skip   zim/b-wiki.zim") && out.contains("library verify"), "{out}");
    assert!(!out.contains("unlisted.zim") && !out.contains("half.zim"), "{out}");
    assert!(out.contains("serve  zim/a-law.zim"), "{out}");
}

#[test]
fn only_narrows_the_zims_by_a_word_in_the_path() {
    let lib = Lib::new();
    let fake = lib.fake(0);
    let (code, out) = lib.run(&["serve", "--kiwix-serve", fake.to_str().unwrap(), "--only", "LAW", "--port", "8777"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("serve  zim/a-law.zim") && !out.contains("serve  zim/b-wiki.zim"), "{out}");
}

#[test]
fn a_port_already_in_use_stops_the_run_before_the_program_starts() {
    let lib = Lib::new();
    let fake = lib.fake(0);
    let held = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = held.local_addr().unwrap().port().to_string();
    let (code, out) = lib.run(&["serve", "--kiwix-serve", fake.to_str().unwrap(), "--port", &port, "--run"]);
    assert_eq!(code, 4, "{out}");
    assert!(out.contains("already in use"), "{out}");
    assert_eq!(lib.started_with(), None);
}

#[test]
fn a_program_that_ends_badly_is_attention() {
    let lib = Lib::new();
    let fake = lib.fake(3);
    let port = free_port().to_string();
    let (code, out) = lib.run(&["serve", "--kiwix-serve", fake.to_str().unwrap(), "--port", &port, "--run"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("kiwix-serve ended with"), "{out}");
}

#[test]
fn without_a_program_it_says_how_to_unpack_one_and_with_one_unpacked_it_finds_it() {
    let lib = Lib::new();
    let (code, out) = lib.run(&["serve", "--port", "8777"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Expand-Archive") && out.contains("not unpacked yet"), "{out}");
    fs::create_dir_all(lib.root().join("tools/kiwix-tools")).unwrap();
    fs::write(lib.root().join("tools/kiwix-tools/kiwix-serve.exe"), b"not a real program").unwrap();
    let (code, out) = lib.run(&["serve", "--port", "8777"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("kiwix-serve.exe") && out.contains("Nothing started"), "{out}");
}

#[test]
fn a_program_path_that_is_not_a_file_is_could_not_determine() {
    let lib = Lib::new();
    let (code, out) = lib.run(&["serve", "--kiwix-serve", lib.dir.path().join("nope.exe").to_str().unwrap()]);
    assert_eq!(code, 4, "{out}");
}

#[test]
fn nothing_to_serve_and_a_privileged_port_are_attention() {
    let lib = Lib::new();
    let fake = lib.fake(0);
    let (code, out) = lib.run(&["serve", "--kiwix-serve", fake.to_str().unwrap(), "--only", "no-such-word"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("no ZIM file to serve"), "{out}");
    let (code, out) = lib.run(&["serve", "--kiwix-serve", fake.to_str().unwrap(), "--port", "80"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("privileged"), "{out}");
}

#[test]
fn a_missing_manifest_is_could_not_determine() {
    let lib = Lib::new();
    fs::remove_file(lib.root().join("manifest.csv")).unwrap();
    assert_eq!(lib.run(&["serve"]).0, 4);
}
