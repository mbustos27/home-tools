//! `library ui` end to end: the real program is started on a free port over a temporary library and asked over a real socket. Nothing here runs a downloaded program.
use assert_cmd::Command;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

struct Lib {
    dir: tempfile::TempDir,
}

impl Lib {
    /// A library with a ZIM, a book and a note, all recorded; then one file goes missing, one changes size and one unlisted file appears.
    fn new() -> Lib {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib");
        fs::create_dir_all(root.join("zim")).unwrap();
        fs::write(root.join("zim/wiki.zim"), b"wikiwiki").unwrap();
        fs::write(root.join("zim/gone.zim"), b"gone").unwrap();
        fs::write(root.join("zim/grown.zim"), b"grow").unwrap();
        fs::write(root.join("book.epub"), b"book").unwrap();
        let lib = Lib { dir };
        let out = Command::cargo_bin("library")
            .unwrap()
            .env_remove("LIBRARY_ROOT")
            .args(["add", ".", "--source", "https://example.org/", "--basis", "cc-by-sa", "--apply", "--root"])
            .arg(&root)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stdout));
        fs::remove_file(root.join("zim/gone.zim")).unwrap();
        fs::write(root.join("zim/grown.zim"), b"grown a lot").unwrap();
        fs::write(root.join("zim/stray.zim"), b"stray").unwrap();
        fs::write(root.join("zim/half.zim.library-part"), b"half").unwrap();
        lib
    }
    fn root(&self) -> PathBuf {
        self.dir.path().join("lib")
    }
}

struct Window {
    child: Child,
    port: u16,
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port()
}

fn open(root: &std::path::Path, extra: &[&str]) -> Window {
    let port = free_port();
    let child = std::process::Command::new(env!("CARGO_BIN_EXE_library"))
        .env_remove("LIBRARY_ROOT")
        .env("LIBRARY_FREE_BYTES", "123456789")
        .arg("ui")
        .arg("--root")
        .arg(root)
        .args(["--port", &port.to_string()])
        .args(if extra.contains(&"--serve-port") { Vec::new() } else { vec!["--serve-port".to_string(), free_port().to_string()] })
        .args(extra)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let window = Window { child, port };
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return window;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the window did not come up");
}

fn get(port: u16, path: &str) -> (u16, serde_json::Value) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
    let mut text = String::new();
    s.read_to_string(&mut text).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or(serde_json::Value::Null))
}

fn state_of(v: &serde_json::Value, path: &str) -> String {
    v["rows"].as_array().unwrap().iter().find(|r| r["path"] == path).unwrap_or_else(|| panic!("no row {path}"))["state"].as_str().unwrap().to_string()
}

#[test]
fn the_window_tells_present_missing_changed_and_unlisted_apart_and_counts_them() {
    let lib = Lib::new();
    let w = open(&lib.root(), &[]);
    let (status, v) = get(w.port, "/api/library");
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["totals"]["items"], 4);
    assert_eq!((v["totals"]["missing"].as_u64(), v["totals"]["changed"].as_u64(), v["totals"]["unlisted"].as_u64()), (Some(1), Some(1), Some(1)));
    assert_eq!(state_of(&v, "zim/wiki.zim"), "held");
    assert_eq!(state_of(&v, "zim/gone.zim"), "missing");
    assert_eq!(state_of(&v, "zim/grown.zim"), "changed");
    assert_eq!(state_of(&v, "zim/stray.zim"), "unlisted");
    assert_eq!(v["free"], 123456789);
    assert_eq!(v["totals"]["zims"], 1, "only a ZIM that is present at its recorded size counts as readable");
    assert_eq!(v["total"], 5);
}

#[test]
fn the_tools_own_working_files_and_the_manifest_are_not_shown_as_unlisted() {
    let lib = Lib::new();
    let w = open(&lib.root(), &[]);
    let (_, v) = get(w.port, "/api/library");
    let paths: Vec<&str> = v["rows"].as_array().unwrap().iter().map(|r| r["path"].as_str().unwrap()).collect();
    assert!(!paths.iter().any(|p| p.contains("library-part") || p.contains("manifest.csv")), "{paths:?}");
}

#[test]
fn a_search_narrows_the_rows_but_not_the_totals() {
    let lib = Lib::new();
    let w = open(&lib.root(), &[]);
    let (_, v) = get(w.port, "/api/library?q=missing");
    assert_eq!(v["matched"], 1);
    assert_eq!(v["rows"][0]["path"], "zim/gone.zim");
    assert_eq!(v["total"], 5);
    assert_eq!(v["totals"]["items"], 4);
    let (_, v) = get(w.port, "/api/library?q=nothing+like+this");
    assert_eq!((v["matched"].as_u64(), v["rows"].as_array().unwrap().len()), (Some(0), 0));
}

#[test]
fn the_window_does_not_read_bytes_so_a_same_size_change_still_shows_as_present() {
    let lib = Lib::new();
    fs::write(lib.root().join("book.epub"), b"BOOK").unwrap();
    let w = open(&lib.root(), &[]);
    let (_, v) = get(w.port, "/api/library");
    assert_eq!(state_of(&v, "book.epub"), "held");
}

#[test]
fn a_shelf_list_names_the_shelves_and_lists_what_is_not_on_the_drive() {
    let lib = Lib::new();
    let shelves = lib.dir.path().join("shelves.csv");
    fs::write(
        &shelves,
        "id,shelf,name,method,url,bytes,basis,note,dest,sum\n\
         wiki,core,The Wiki,download,https://example.org/wiki.zim,8,cc-by-sa,,zim/wiki.zim,\n\
         later,core,Later Wiki,download,https://example.org/later.zim,1000,cc-by-sa,,zim/later.zim,\n\
         look,novels,Needs A Look,manual,,,unknown,,novels/look,\n",
    )
    .unwrap();
    let w = open(&lib.root(), &["--shelves", shelves.to_str().unwrap()]);
    let (_, v) = get(w.port, "/api/library");
    let wiki = v["rows"].as_array().unwrap().iter().find(|r| r["path"] == "zim/wiki.zim").unwrap();
    assert_eq!((wiki["name"].as_str(), wiki["shelf"].as_str()), (Some("The Wiki"), Some("core")));
    let todo: Vec<&str> = v["todo"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap()).collect();
    assert_eq!(todo, vec!["later", "look"]);
    assert_eq!(v["todoBytes"], 1000);
}

#[test]
fn a_root_that_cannot_be_read_is_an_error_answer_never_an_empty_picture() {
    let lib = Lib::new();
    let w = open(&lib.dir.path().join("not-plugged-in"), &[]);
    let (status, v) = get(w.port, "/api/library");
    assert_eq!(status, 502);
    assert!(v["error"].as_str().unwrap().contains("could not read the library folder"), "{v}");
    assert!(v.get("totals").is_none());
}

#[test]
fn a_broken_manifest_is_an_error_answer_and_says_which_line() {
    let lib = Lib::new();
    let manifest = lib.root().join("manifest.csv");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, format!("{text}not,a,real,row\n")).unwrap();
    let w = open(&lib.root(), &[]);
    let (status, v) = get(w.port, "/api/library");
    assert_eq!(status, 502);
    assert!(v["error"].as_str().unwrap().contains("line "), "{v}");
}

#[test]
fn it_says_whether_something_is_answering_where_kiwix_serve_would() {
    let lib = Lib::new();
    let held = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let busy = held.local_addr().unwrap().port().to_string();
    let w = open(&lib.root(), &["--serve-port", &busy]);
    let (_, v) = get(w.port, "/api/library");
    assert_eq!(v["kiwix"]["listening"], true);
    assert_eq!(v["kiwix"]["port"].as_u64().unwrap().to_string(), busy);
    drop(held);
    let w2 = open(&lib.root(), &[]);
    let (_, v) = get(w2.port, "/api/library");
    assert_eq!((v["kiwix"]["listening"].clone(), v["kiwix"]["programFound"].clone()), (false.into(), false.into()));
}

#[test]
fn a_privileged_port_is_usage_and_a_port_in_use_could_not_determine() {
    let lib = Lib::new();
    let out = Command::cargo_bin("library").unwrap().env_remove("LIBRARY_ROOT").args(["ui", "--port", "80", "--root"]).arg(lib.root()).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let held = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = held.local_addr().unwrap().port().to_string();
    let out = Command::cargo_bin("library").unwrap().env_remove("LIBRARY_ROOT").args(["ui", "--port", &port, "--root"]).arg(lib.root()).output().unwrap();
    assert_eq!(out.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&out.stderr).contains("could not listen"));
}

#[test]
fn it_never_changes_the_library() {
    let lib = Lib::new();
    let snapshot = |root: &PathBuf| {
        let mut all: Vec<(String, Vec<u8>)> = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            for e in fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    all.push((p.display().to_string(), fs::read(&p).unwrap()));
                }
            }
        }
        all.sort();
        all
    };
    let before = snapshot(&lib.root());
    {
        let w = open(&lib.root(), &[]);
        for q in ["", "missing", "wiki", "zzz"] {
            get(w.port, &format!("/api/library?q={q}"));
        }
    }
    assert_eq!(before, snapshot(&lib.root()));
}

#[test]
fn rows_carry_the_manifests_dates_and_hash_and_an_unlisted_file_carries_none() {
    let lib = Lib::new();
    let w = open(&lib.root(), &[]);
    let (_, v) = get(w.port, "/api/library");
    let find = |path: &str| v["rows"].as_array().unwrap().iter().find(|r| r["path"] == path).unwrap().clone();
    let wiki = find("zim/wiki.zim");
    for field in ["checked", "added"] {
        let day = wiki[field].as_str().unwrap();
        assert!(day.len() == 10 && day.as_bytes()[4] == b'-' && day.as_bytes()[7] == b'-', "{field}: {day}");
    }
    assert_eq!(wiki["sha256"].as_str().unwrap().len(), 64);
    let stray = find("zim/stray.zim");
    assert!(stray["checked"].is_null() && stray["added"].is_null() && stray["sha256"].is_null() && stray["basis"].is_null());
}

#[test]
fn the_answer_counts_each_filter_over_every_row_and_honours_the_filters_it_is_given() {
    let lib = Lib::new();
    let w = open(&lib.root(), &[]);
    let (_, v) = get(w.port, "/api/library");
    let facet = |name: &str| -> Vec<(String, u64)> {
        v["facets"][name].as_array().unwrap().iter().map(|f| (f["value"].as_str().unwrap().to_string(), f["count"].as_u64().unwrap())).collect()
    };
    assert_eq!(facet("state"), vec![("held".to_string(), 2), ("missing".to_string(), 1), ("changed".to_string(), 1), ("unlisted".to_string(), 1)]);
    assert_eq!(facet("basis"), vec![("cc-by-sa".to_string(), 4), ("none".to_string(), 1)]);
    assert!(facet("shelf").contains(&("zim".to_string(), 4)));
    let (_, narrowed) = get(w.port, "/api/library?state=missing");
    assert_eq!((narrowed["matched"].as_u64(), narrowed["rows"][0]["path"].as_str()), (Some(1), Some("zim/gone.zim")));
    assert_eq!(narrowed["facets"], v["facets"], "the choices do not shift as a person narrows");
    let (_, v2) = get(w.port, "/api/library?shelf=zim&basis=none");
    assert_eq!((v2["matched"].as_u64(), v2["rows"][0]["path"].as_str()), (Some(1), Some("zim/stray.zim")));
}

#[test]
fn a_read_is_reused_for_a_moment_and_fresh_reads_the_drive_again() {
    let lib = Lib::new();
    let w = open(&lib.root(), &[]);
    let (_, first) = get(w.port, "/api/library");
    assert_eq!(first["totals"]["unlisted"], 1);
    fs::write(lib.root().join("late.txt"), b"late").unwrap();
    let (_, again) = get(w.port, "/api/library?q=anything");
    assert_eq!(again["totals"]["unlisted"], 1, "typing in the search box does not walk the drive again");
    let (_, fresh) = get(w.port, "/api/library?fresh=1");
    assert_eq!(fresh["totals"]["unlisted"], 2);
}

#[test]
fn after_a_failed_read_a_plain_request_is_an_error_too_never_the_picture_from_before() {
    let lib = Lib::new();
    let w = open(&lib.root(), &[]);
    assert_eq!(get(w.port, "/api/library?fresh=1").0, 200);
    let manifest = lib.root().join("manifest.csv");
    let kept = lib.root().join("manifest.kept");
    fs::rename(&manifest, &kept).unwrap();
    assert_eq!(get(w.port, "/api/library?fresh=1").0, 502, "the drive's manifest is gone");
    let (status, v) = get(w.port, "/api/library?q=wiki");
    assert_eq!(status, 502, "a search a moment later must not be answered from the old picture");
    assert!(v["error"].as_str().unwrap().contains("manifest"), "{v}");
    fs::rename(&kept, &manifest).unwrap();
    assert_eq!(get(w.port, "/api/library?q=wiki").0, 200, "and the drive coming back is picked up at once");
}

#[test]
fn shelf_titles_reach_the_rows_and_the_answer_and_the_search_finds_a_title() {
    let lib = Lib::new();
    let shelves = lib.dir.path().join("shelves.csv");
    fs::write(
        &shelves,
        "id,shelf,name,method,url,bytes,basis,note,dest,sum\nwiki,core,The Wiki,download,https://example.org/wiki.zim,8,cc-by-sa,,zim/wiki.zim,\n",
    )
    .unwrap();
    let titles = lib.dir.path().join("titles.csv");
    fs::write(&titles, "shelf,title,about\ncore,Reference and guides,\"Wikipedia, wikis and guides\"\n").unwrap();
    let w = open(&lib.root(), &["--shelves", shelves.to_str().unwrap(), "--shelf-titles", titles.to_str().unwrap()]);
    let (_, v) = get(w.port, "/api/library");
    assert_eq!(v["shelfInfo"][0]["shelf"], "core");
    assert_eq!(v["shelfInfo"][0]["title"], "Reference and guides");
    assert_eq!(v["shelfInfo"][0]["about"], "Wikipedia, wikis and guides");
    let find = |v: &serde_json::Value, path: &str| v["rows"].as_array().unwrap().iter().find(|r| r["path"] == path).unwrap().clone();
    assert_eq!(find(&v, "zim/wiki.zim")["shelfTitle"], "Reference and guides");
    assert_eq!(find(&v, "book.epub")["shelfTitle"], "", "a shelf with no title keeps none");
    let (_, found) = get(w.port, "/api/library?q=reference+guides");
    assert_eq!((found["matched"].as_u64(), found["rows"][0]["path"].as_str()), (Some(1), Some("zim/wiki.zim")));
}

#[test]
fn a_shelf_titles_file_with_problems_is_could_not_determine_and_names_the_line() {
    let lib = Lib::new();
    let titles = lib.dir.path().join("titles.csv");
    fs::write(&titles, "shelf,title,about\ncore,,no title\n").unwrap();
    // a port this test holds itself: if the error were ignored the window would fail to listen instead, and the message asserted below would not be the one printed
    let held = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = held.local_addr().unwrap().port().to_string();
    let run = |args: &[&str]| {
        Command::cargo_bin("library")
            .unwrap()
            .env_remove("LIBRARY_ROOT")
            .args(["ui", "--port", &port])
            .args(args)
            .arg("--root")
            .arg(lib.root())
            .output()
            .unwrap()
    };
    let out = run(&["--shelf-titles", titles.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(4));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("line 2") && err.contains("title is empty"), "{err}");
    assert!(!err.contains("could not listen"), "the file is judged before a port is used: {err}");
    let out = run(&["--shelf-titles", "no-such-file.csv"]);
    assert_eq!(out.status.code(), Some(4));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("could not read the shelf titles") && err.contains("no-such-file.csv"), "{err}");
    assert!(!err.contains("could not listen"), "{err}");
}

#[test]
fn a_titled_shelf_that_the_shelf_list_never_uses_is_said_so_a_typo_does_not_go_unnoticed() {
    let lib = Lib::new();
    let shelves = lib.dir.path().join("shelves.csv");
    fs::write(
        &shelves,
        "id,shelf,name,method,url,bytes,basis,note,dest,sum\nwiki,core,The Wiki,download,https://example.org/wiki.zim,8,cc-by-sa,,zim/wiki.zim,\n",
    )
    .unwrap();
    let titles = lib.dir.path().join("titles.csv");
    fs::write(&titles, "shelf,title,about\ncor,Reference,typo\ncore,Reference and guides,ok\n").unwrap();
    let held = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = held.local_addr().unwrap().port().to_string();
    let out = Command::cargo_bin("library")
        .unwrap()
        .env_remove("LIBRARY_ROOT")
        .args(["ui", "--port", &port, "--shelves"])
        .arg(&shelves)
        .arg("--shelf-titles")
        .arg(&titles)
        .arg("--root")
        .arg(lib.root())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("name shelf cor, which the shelf list does not use") && !err.contains("name shelf core"), "{err}");
}
