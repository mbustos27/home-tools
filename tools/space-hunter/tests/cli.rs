//! Checks what the person sees, by running the real program on folders made under the build
//! folder (CARGO_TARGET_TMPDIR, on F:). No test touches a real drive's files.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const MB: usize = 1024 * 1024;

fn fixture(name: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&root);
    let w = |p: &str, bytes: usize| {
        let f = root.join(p);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, vec![7u8; bytes]).unwrap();
    };
    // A Rust project with build output, and photos spread over two folders.
    w(r"app\Cargo.toml", 100);
    w(r"app\src\main.rs", 200);
    w(r"app\target\CACHEDIR.TAG", 10);
    w(r"app\target\.rustc_info.json", 10);
    w(r"app\target\debug\big.rlib", 3 * MB);
    w(r"photos\2024\a.jpg", 2 * MB);
    w(r"photos\2025\b.jpg", 2 * MB);
    w(r"notes\todo.txt", 1000);
    root
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_space-hunter"))
        .args(args)
        .env("SPACE_HUNTER_HOME", Path::new(env!("CARGO_TARGET_TMPDIR")).join("sh-home"))
        .output()
        .unwrap()
}

fn text(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn snapshot(root: &Path) -> Vec<(PathBuf, u64)> {
    let mut v = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap().flatten() {
            let m = e.metadata().unwrap();
            if m.is_dir() {
                stack.push(e.path());
            }
            v.push((e.path(), m.len()));
        }
    }
    v.sort();
    v
}

#[test]
fn scan_lists_folders_with_size_kind_and_total() {
    let root = fixture("scan");
    let o = run(&["scan", root.to_str().unwrap(), "--no-save"]);
    assert!(o.status.success(), "{}", err(&o));
    let t = text(&o);
    assert!(t.contains("0.0 GB in 8 files"), "{t}"); // 7 MB rounds to 0.0 GB in the summary line
    let target_line = t.lines().find(|l| l.contains(r"app\target")).expect("target listed");
    assert!(target_line.contains("Rust build output"), "{target_line}");
    // Folders whose space is spread over subfolders are opened, so each row is something to act on,
    // and a row never sits inside another row.
    assert!(t.contains(r"photos\2024") && t.contains(r"photos\2025"), "{t}");
    let rows: Vec<&str> = t.lines().filter(|l| l.contains(&*root.to_string_lossy())).collect();
    assert!(!rows.iter().any(|r| r.ends_with(r"\photos") || r.ends_with(r"\app")), "{t}");
    assert!(!t.contains(r"target\debug"), "{t}");
}

#[test]
fn shared_build_folder_is_one_item_and_its_command_keeps_other_files() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("shared-build");
    let _ = fs::remove_dir_all(&root);
    for t in ["main", "fix", "review"] {
        let d = root.join(t);
        fs::create_dir_all(d.join("debug")).unwrap();
        fs::write(d.join(".rustc_info.json"), "{}").unwrap();
        fs::write(d.join(r"debug\app.exe"), vec![1u8; MB]).unwrap();
    }
    fs::create_dir_all(root.join("testdata")).unwrap();
    fs::write(root.join(r"testdata\keep.bin"), vec![1u8; MB]).unwrap();
    fs::write(root.join("ledger.bak"), "keep").unwrap();

    let t = text(&run(&["plan", root.to_str().unwrap(), "--min-mb", "1"]));
    let rows: Vec<&str> = t.lines().filter(|l| l.contains("Rust build output")).collect();
    assert_eq!(rows.len(), 1, "{t}");
    assert!(t.contains("3 build folders in here (only those are removed)"), "{t}");
    let cmd = t.lines().find_map(|l| l.trim().strip_prefix("run:  ")).expect("a command");

    // Run the printed command on this test folder: only the cargo folders go.
    let ok = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", cmd])
        .status()
        .unwrap();
    assert!(ok.success());
    assert!(!root.join("main").exists() && !root.join("fix").exists() && !root.join("review").exists());
    assert!(root.join(r"testdata\keep.bin").exists() && root.join("ledger.bak").exists());
}

#[test]
fn steam_downloads_and_wallpapers_are_named() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("steam");
    let _ = fs::remove_dir_all(&root);
    let apps = root.join("steamapps");
    let dl = apps.join(r"downloading\4242");
    fs::create_dir_all(&dl).unwrap();
    fs::write(dl.join("data.pak"), vec![1u8; 2 * MB]).unwrap();
    fs::write(
        apps.join("appmanifest_4242.acf"),
        "\"AppState\"\n{\n\t\"name\"\t\t\"Test Game\"\n\t\"BytesToDownload\"\t\t\"1000\"\n\t\"BytesDownloaded\"\t\t\"250\"\n}\n",
    )
    .unwrap();
    let wp = apps.join(r"workshop\content\431960\777");
    fs::create_dir_all(&wp).unwrap();
    fs::write(wp.join("scene.pkg"), vec![1u8; 3 * MB]).unwrap();
    fs::write(
        wp.join("project.json"),
        r#"{"file":"scene.pkg","title":"Night Harbor","type":"scene"}"#,
    )
    .unwrap();

    let t = text(&run(&["plan", root.to_str().unwrap(), "--min-mb", "1"]));
    let dl_line = t
        .lines()
        .position(|l| l.contains("unfinished Steam download"))
        .expect("download listed");
    let block = t.lines().skip(dl_line).take(3).collect::<Vec<_>>().join("\n");
    assert!(block.contains("run:  Start-Process steam://open/downloads"), "{block}");
    assert!(block.contains("Test Game: 25% of a"), "{block}");
    assert!(
        t.contains("1 wallpapers; deleted files come back from Steam. Biggest: Night Harbor 0.0 GB"),
        "{t}"
    );
}

#[test]
fn plan_prints_commands_and_runs_none() {
    let root = fixture("plan");
    let before = snapshot(&root);
    let o = run(&["plan", root.to_str().unwrap(), "--min-mb", "1"]);
    assert!(o.status.success(), "{}", err(&o));
    let t = text(&o);
    let target = root.join(r"app\target");
    assert!(
        t.contains(&format!("run:  Remove-Item -LiteralPath '{}' -Recurse -Force", target.display())),
        "{t}"
    );
    assert!(t.contains("space-hunter ran none of these commands."), "{t}");
    assert!(t.contains("Total: 0.0 GB in 1 items."), "{t}");
    assert_eq!(before, snapshot(&root), "plan changed files");
}

#[test]
fn small_items_are_summed_not_hidden() {
    let root = fixture("small");
    let t = text(&run(&["plan", root.to_str().unwrap()]));
    assert!(t.contains("No reclaimable items of 100 MB or more."), "{t}");
    assert!(t.contains("Not listed: 1 items under 100 MB"), "{t}");
}

#[test]
fn plan_output_is_the_same_in_either_order() {
    let a = fixture("order-a");
    let b = fixture("order-b");
    let (a, b) = (a.to_str().unwrap(), b.to_str().unwrap());
    let strip = |o: Output| text(&o).lines().filter(|l| !l.contains(" s).")).collect::<Vec<_>>().join("\n");
    let ab = strip(run(&["plan", a, b, "--min-mb", "0"]));
    let ba = strip(run(&["plan", b, a, "--min-mb", "0"]));
    assert_eq!(ab, ba);
    assert!(ab.contains("order-a") && ab.contains("order-b"));
}

fn unused_letter() -> char {
    ('D'..='Z')
        .rev()
        .find(|l| !Path::new(&format!("{l}:\\")).exists())
        .expect("a free drive letter")
}

#[test]
fn missing_drive_is_named_and_others_still_run() {
    let l = unused_letter();
    let o = run(&["scan", &format!("{l}:"), "--no-save"]);
    assert_eq!(o.status.code(), Some(3));
    assert!(err(&o).contains(&format!("{l}: is not connected")), "{}", err(&o));

    let root = fixture("missing-plus");
    let o = run(&["plan", &format!("{l}"), root.to_str().unwrap(), "--min-mb", "0"]);
    assert_eq!(o.status.code(), Some(3));
    assert!(text(&o).contains("Rust build output"), "the folder that exists was still planned");
}

#[test]
fn unreadable_folder_is_counted_not_fatal() {
    let root = fixture("locked");
    let locked = root.join("locked");
    fs::create_dir_all(&locked).unwrap();
    fs::write(locked.join("x.bin"), vec![1u8; 1000]).unwrap();
    let deny = Command::new("icacls")
        .arg(&locked)
        .args(["/deny", "*S-1-1-0:(RD)"])
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(deny.success());
    let o = run(&["scan", root.to_str().unwrap(), "--no-save"]);
    let _ = Command::new("icacls")
        .arg(&locked)
        .args(["/remove:d", "*S-1-1-0"])
        .stdout(Stdio::null())
        .status();
    assert!(o.status.success(), "{}", err(&o));
    let t = text(&o);
    assert!(t.contains("Could not read 1 folders (counted as 0)"), "{t}");
    assert!(t.contains(&locked.display().to_string()), "{t}");
}

#[test]
fn scan_saves_filegraph_tables() {
    let root = fixture("fg");
    let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fg-home");
    let _ = fs::remove_dir_all(&home);
    let o = Command::new(env!("CARGO_BIN_EXE_space-hunter"))
        .args(["scan", root.to_str().unwrap()])
        .env("SPACE_HUNTER_HOME", &home)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", err(&o));
    assert!(err(&o).contains("(FileGraph format)"), "{}", err(&o));
    let con = rusqlite::Connection::open(home.join("filegraph.db")).unwrap();
    let (n, bytes): (i64, i64) = con
        .query_row("SELECT dirs, bytes FROM scans ORDER BY id DESC LIMIT 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(n, 9); // root, app, src, target, debug, photos, 2024, 2025, notes
    assert_eq!(bytes as usize, 100 + 200 + 10 + 10 + 3 * MB + 4 * MB + 1000);
    let t: i64 = con
        .query_row(
            "SELECT total_bytes FROM dirs WHERE path = ?1",
            [root.join("photos").display().to_string()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(t as usize, 4 * MB);
}

#[test]
fn second_scan_names_what_grew_and_what_went() {
    let root = fixture("grew");
    let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join("grew-home");
    let _ = fs::remove_dir_all(&home);
    let scan = |extra: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_space-hunter"))
            .args(["scan", root.to_str().unwrap(), "--min-mb", "1"])
            .args(extra)
            .env("SPACE_HUNTER_HOME", &home)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", err(&o));
        text(&o)
    };
    // The first read has nothing to compare with, and says nothing about changes.
    assert!(!scan(&[]).contains("Since the last read"));
    // A new 5 MB download folder, the 2024 photos removed, notes changed by under 1 MB.
    let dl = root.join(r"downloads\setup.iso");
    fs::create_dir_all(dl.parent().unwrap()).unwrap();
    fs::write(&dl, vec![1u8; 5 * MB]).unwrap();
    fs::remove_dir_all(root.join(r"photos\2024")).unwrap();
    fs::write(root.join(r"notes\more.txt"), vec![1u8; 1000]).unwrap();
    let t = scan(&["--no-save"]);
    assert!(t.contains("Since the last read on") && t.contains("(today)"), "{t}");
    let row = |name: &str| {
        t.lines()
            .find(|l| l.ends_with(name))
            .unwrap_or_else(|| panic!("no row for {name}:\n{t}"))
    };
    assert!(row(r"\downloads  (new)").trim_start().starts_with('+'), "{t}");
    assert!(row(r"photos\2024  (gone)").trim_start().starts_with('-'), "{t}");
    let changes = &t[t.find("Since the last read").unwrap()..];
    assert!(!changes.contains(r"\notes"), "{t}");
    // Growth is listed before shrinkage.
    assert!(t.find("(new)").unwrap() < t.find("(gone)").unwrap(), "{t}");
    // --no-save kept the first read as the one to compare with.
    assert!(scan(&["--no-save"]).contains(r"\downloads  (new)"));
}

#[test]
fn skipped_folder_is_never_opened_counted_or_called_gone() {
    let root = fixture("skip");
    let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join("skip-home");
    let _ = fs::remove_dir_all(&home);
    let go = |cmd: &str| {
        let o = Command::new(env!("CARGO_BIN_EXE_space-hunter"))
            .args([cmd, root.to_str().unwrap(), "--min-mb", "1"])
            .env("SPACE_HUNTER_HOME", &home)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", err(&o));
        text(&o)
    };
    // A read before the skip line exists: the build folder is in it.
    assert!(go("scan").contains(r"app\target"));
    // The config names the project folder in other letter case, with a trailing backslash.
    let app = root.join("app").display().to_string().to_uppercase();
    fs::write(home.join("config.toml"), format!("skip = {app}\\\n")).unwrap();
    let t = go("scan");
    let skipped = t
        .lines()
        .find(|l| l.starts_with("Not opened (skip in config.toml): "))
        .unwrap_or_else(|| panic!("{t}"));
    assert!(skipped.ends_with(r"\app"), "{t}");
    let rest: String = t.lines().filter(|l| !l.starts_with("Not opened")).collect::<Vec<_>>().join("\n");
    assert!(!rest.contains(r"\app"), "{t}");
    // The old read had the folder; it is left out of the comparison, not reported as gone.
    assert!(t.contains("Since the last read") && !t.contains("(gone)"), "{t}");
    // The plan has nothing to say about the build folder inside it.
    assert!(!go("plan").contains(r"\app"));
}

#[test]
fn room_input_errors_have_exits() {
    let o = run(&["room"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("space-hunter room 400"), "{}", err(&o));
    assert_eq!(run(&["room", "lots"]).status.code(), Some(2));
    let l = unused_letter();
    let o = run(&["room", "400", &format!("{l}:")]);
    assert_eq!(o.status.code(), Some(3));
    assert!(err(&o).contains("is not connected"), "{}", err(&o));
    let root = fixture("room-folder");
    let o = run(&["room", "1", root.to_str().unwrap()]);
    assert!(err(&o).contains("room works on drives, not folders"), "{}", err(&o));
}

#[test]
fn help_and_bad_input_have_exits() {
    let o = run(&[]);
    assert!(o.status.success() && text(&o).contains("Usage:"));
    assert_eq!(run(&["wipe", "C:"]).status.code(), Some(2));
    assert_eq!(run(&["plan"]).status.code(), Some(2));
    assert_eq!(run(&["plan", "C:", "--top"]).status.code(), Some(2));
}

fn http(port: u16, req: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

#[test]
fn window_shows_the_plan_and_stop_ends_it() {
    let root = fixture("ui");
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_space-hunter"))
        .args([
            "ui",
            root.to_str().unwrap(),
            "--port",
            &port.to_string(),
            "--min-mb",
            "0",
            "--no-open",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(start.elapsed() < Duration::from_secs(20), "window never opened");
        std::thread::sleep(Duration::from_millis(100));
    }
    let host = format!("127.0.0.1:{port}");
    let page = http(port, &format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n"));
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains("Rust build output") && page.contains("Stop window"), "{page}");
    assert!(page.contains("Remove-Item -LiteralPath &#39;"), "commands are escaped as text");

    let other = http(port, &format!("GET / HTTP/1.1\r\nHost: evil.example:{port}\r\n\r\n"));
    assert!(other.starts_with("HTTP/1.1 403"), "{other}");
    let csrf = http(
        port,
        &format!("POST /stop HTTP/1.1\r\nHost: {host}\r\nOrigin: http://evil.example\r\n\r\n"),
    );
    assert!(csrf.starts_with("HTTP/1.1 403"), "{csrf}");
    assert!(child.try_wait().unwrap().is_none(), "a cross-site stop must not end the window");

    let stop = http(
        port,
        &format!("POST /stop HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\r\n"),
    );
    assert!(stop.starts_with("HTTP/1.1 200"), "{stop}");
    let start = Instant::now();
    loop {
        if let Some(code) = child.try_wait().unwrap() {
            assert!(code.success());
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "Stop did not end the window");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn taken_port_says_so() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let root = fixture("port");
    let o = run(&["ui", root.to_str().unwrap(), "--port", &port.to_string(), "--no-open"]);
    assert_eq!(o.status.code(), Some(4));
    assert!(err(&o).contains(&format!("Port {port} is in use")), "{}", err(&o));
}
