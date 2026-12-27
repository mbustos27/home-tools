//! Checks what the person sees, by running the real program on test folders. Each test gets a fake
//! user profile under the system temp folder (the source drive) and moves into the build folder's
//! temp (CARGO_TARGET_TMPDIR, the destination). TEMP and TMP are read from and written to a text
//! file, never the registry. No test touches a real cache.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

struct Env {
    home: PathBuf,
    /// Where the settings and the record of moves are.
    cm: PathBuf,
    /// Destination folder for --to.
    dest: PathBuf,
}

/// None when the system temp folder and the build folder are on the same drive (a move needs two).
fn env(name: &str) -> Option<Env> {
    let src_root = std::env::temp_dir().join("space-hunter-move-tests").join(name);
    // Cargo writes this with forward slashes; paths print with backslashes.
    let dst_root = PathBuf::from(env!("CARGO_TARGET_TMPDIR").replace('/', "\\"))
        .join("space-hunter-move-tests")
        .join(name);
    let letter = |p: &Path| p.to_string_lossy().chars().next().map(|c| c.to_ascii_uppercase());
    if letter(&src_root) == letter(&dst_root) {
        eprintln!("skipped: source and destination test folders are on the same drive");
        return None;
    }
    for r in [&src_root, &dst_root] {
        let _ = fs::remove_dir_all(r);
        fs::create_dir_all(r).unwrap();
    }
    let home = src_root.join("home");
    let cm = src_root.join("cm-home");
    fs::create_dir_all(home.join(r"AppData\Local\Temp")).unwrap();
    fs::create_dir_all(&cm).unwrap();
    // The destination drive is often past the default limit on a build machine: allow it in tests.
    let dl = letter(&dst_root).unwrap();
    fs::write(cm.join("config.toml"), format!("limit.{dl} = 100\n")).unwrap();
    fs::write(
        cm.join("env.txt"),
        "TEMP=%USERPROFILE%\\AppData\\Local\\Temp\nTMP=%USERPROFILE%\\AppData\\Local\\Temp\n",
    )
    .unwrap();
    Some(Env {
        home,
        cm,
        dest: dst_root.join("moved"),
    })
}

fn write(p: &Path, bytes: usize, fill: u8) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, vec![fill; bytes]).unwrap();
}

/// A NuGet cache (recognized by its place) with nested files.
fn nuget(e: &Env) -> PathBuf {
    let n = e.home.join(r".nuget\packages");
    write(&n.join(r"newtonsoft.json\13.0.3\lib\a.dll"), 300_000, 1);
    write(&n.join(r"serilog\4.0.0\b.dll"), 20_000, 2);
    write(&n.join("serilog.nupkg.metadata"), 77, 3);
    n
}

fn run(e: &Env, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_space-hunter"))
        .args(args)
        .env("USERPROFILE", &e.home)
        .env("LOCALAPPDATA", e.home.join(r"AppData\Local"))
        .env("TEMP", e.home.join(r"AppData\Local\Temp"))
        .env("TMP", e.home.join(r"AppData\Local\Temp"))
        .env("CACHE_MOVER_HOME", &e.cm)
        .env("SPACE_HUNTER_HOME", e.home.join(".space-hunter"))
        .env("CACHE_MOVER_ENV_FILE", e.cm.join("env.txt"))
        .output()
        .unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Every file below `root` with its bytes, following junctions (what a program reading the path sees).
fn contents(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut v = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for x in fs::read_dir(&d).unwrap().flatten() {
            if x.path().is_dir() {
                stack.push(x.path());
            } else {
                v.push((x.path().strip_prefix(root).unwrap().to_path_buf(), fs::read(x.path()).unwrap()));
            }
        }
    }
    v.sort();
    v
}

fn is_junction(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    })
}

fn old(p: &Path) -> PathBuf {
    PathBuf::from(format!("{}.cache-mover-old", p.display()))
}

#[test]
fn dry_run_shows_exact_sizes_and_changes_nothing() {
    let Some(e) = env("dry") else { return };
    let n = nuget(&e);
    let before = contents(&n);
    let o = run(&e, &["move", n.to_str().unwrap(), "--to", e.dest.to_str().unwrap()]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    let t = out(&o);
    assert!(t.contains("NuGet cache, 0.00 GB (320,077 bytes) in 3 files"), "{t}");
    assert!(t.contains("becomes a junction"), "{t}");
    assert!(t.contains("Dry run: nothing was changed. Add --yes to move."), "{t}");
    assert!(t.contains("% used now,") && t.contains("% after; limit 100%"), "{t}");
    assert_eq!(contents(&n), before);
    assert!(!is_junction(&n) && !old(&n).exists() && !e.dest.exists());
    assert!(!e.cm.join("moves.tsv").exists(), "a dry run records nothing");
}

#[test]
fn move_then_back_restores_the_folder() {
    let Some(e) = env("roundtrip") else { return };
    let n = nuget(&e);
    let before = contents(&n);
    let o = run(&e, &["move", n.to_str().unwrap(), "--to", e.dest.to_str().unwrap(), "--yes"]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    let t = out(&o);
    assert!(t.contains("Moved 3 files, 0.00 GB (320,077 bytes); every file checked."), "{t}");
    assert!(
        t.contains(&format!("Remove-Item -LiteralPath '{}' -Recurse -Force", old(&n).display())),
        "{t}"
    );
    assert!(t.contains("Undo: space-hunter back 1"), "{t}");
    // Programs reading the old path see the same files; the original waits under its new name.
    assert!(is_junction(&n));
    assert_eq!(contents(&n), before);
    assert_eq!(contents(&old(&n)), before);

    let s = out(&run(&e, &["moves"]));
    assert!(s.contains("  1  ") && s.contains("moved") && s.contains("junction to"), "{s}");
    assert!(s.contains("old copy waiting: Remove-Item"), "{s}");

    // Undo previews first.
    let preview = run(&e, &["back", "1"]);
    assert!(preview.status.success(), "{}", out(&preview));
    assert!(out(&preview).contains("Dry run: nothing was changed. Add --yes to undo."));
    assert!(is_junction(&n));

    let b = run(&e, &["back", "1", "--yes"]);
    assert!(b.status.success(), "{}{}", out(&b), err(&b));
    assert!(!is_junction(&n) && n.is_dir() && !old(&n).exists());
    assert_eq!(contents(&n), before);
    let s = out(&run(&e, &["moves"]));
    assert!(
        s.contains("undone") && s.contains("copy left on the other drive: Remove-Item"),
        "{s}"
    );
    let again = run(&e, &["back", "1"]);
    assert_eq!(again.status.code(), Some(3));
    assert!(out(&again).contains("already undone"));
}

#[test]
fn back_after_the_old_copy_was_deleted_copies_it_back() {
    let Some(e) = env("copyback") else { return };
    let n = nuget(&e);
    let before = contents(&n);
    assert!(run(&e, &["move", n.to_str().unwrap(), "--to", e.dest.to_str().unwrap(), "--yes"])
        .status
        .success());
    fs::remove_dir_all(old(&n)).unwrap(); // what the person's delete command does
    let p = out(&run(&e, &["back", "1"]));
    assert!(p.contains("copied back from"), "{p}");
    let b = run(&e, &["back", "1", "--yes"]);
    assert!(b.status.success(), "{}{}", out(&b), err(&b));
    assert!(!is_junction(&n));
    assert_eq!(contents(&n), before);
}

#[test]
fn a_folder_in_use_is_refused_and_left_as_it_was() {
    use std::os::windows::fs::OpenOptionsExt;
    let Some(e) = env("inuse") else { return };
    let n = nuget(&e);
    let before = contents(&n);
    // Open the way most programs do: others may read but not delete or rename.
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(n.join("serilog.nupkg.metadata"))
        .unwrap();
    let o = run(&e, &["move", n.to_str().unwrap(), "--to", e.dest.to_str().unwrap(), "--yes"]);
    drop(held);
    assert_eq!(o.status.code(), Some(4), "{}{}", out(&o), err(&o));
    assert!(err(&o).contains("is in use"), "{}", err(&o));
    assert!(err(&o).contains("Nothing at"), "{}", err(&o));
    assert!(!is_junction(&n) && !old(&n).exists());
    assert_eq!(contents(&n), before);
    assert!(!e.cm.join("moves.tsv").exists());
    // Once it is free, the same command works and reuses the partial copy.
    let o = run(&e, &["move", n.to_str().unwrap(), "--to", e.dest.to_str().unwrap(), "--yes"]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert_eq!(contents(&n), before);
}

#[test]
fn refusals_say_why_and_exit_3() {
    let Some(e) = env("refuse") else { return };
    let to = e.dest.to_str().unwrap().to_string();
    let docs = e.home.join("Documents");
    write(&docs.join("letter.txt"), 10, 1);
    let o = run(&e, &["move", docs.to_str().unwrap(), "--to", &to]);
    assert_eq!(o.status.code(), Some(3));
    assert!(out(&o).contains("is not a cache space-hunter recognizes. Add --any"), "{}", out(&o));
    let any = run(&e, &["move", docs.to_str().unwrap(), "--to", &to, "--any"]);
    assert!(any.status.success(), "{}", out(&any));

    let n = nuget(&e);
    let same_drive = format!("{}\\x", &n.to_str().unwrap()[..2]);
    let o = run(&e, &["move", n.to_str().unwrap(), "--to", &same_drive]);
    assert_eq!(o.status.code(), Some(3));
    assert!(out(&o).contains("a move to the same drive frees nothing"), "{}", out(&o));

    let o = run(&e, &["move", n.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(3));
    assert!(out(&o).contains("Name where it goes with --to"), "{}", out(&o));

    let o = run(&e, &["move", e.home.to_str().unwrap(), "--to", &to, "--any"]);
    assert_eq!(o.status.code(), Some(3));
    assert!(out(&o).contains("is a drive or Windows folder"), "{}", out(&o));

    let o = run(&e, &["move", e.home.join("nope").to_str().unwrap(), "--to", &to]);
    assert!(out(&o).contains("does not exist"), "{}", out(&o));
    assert!(!e.cm.join("moves.tsv").exists());
}

#[test]
fn config_destination_and_limit_are_used() {
    let Some(e) = env("config") else { return };
    let n = nuget(&e);
    let dl = e.dest.to_string_lossy().chars().next().unwrap();
    fs::write(e.cm.join("config.toml"), format!("to = {}\nlimit.{dl} = 1\n", e.dest.display())).unwrap();
    let o = run(&e, &["move", n.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(3));
    let t = out(&o);
    assert!(t.contains(&format!("To      {}", e.dest.display())), "{t}");
    assert!(t.contains("over its 1% limit"), "{t}");
}

#[test]
fn a_drive_without_its_own_limit_uses_space_hunters() {
    let Some(e) = env("shlimit") else { return };
    let n = nuget(&e);
    let dl = e.dest.to_string_lossy().chars().next().unwrap();
    let to = e.dest.to_str().unwrap();
    fs::create_dir_all(e.home.join(".space-hunter")).unwrap();
    fs::write(e.home.join(r".space-hunter\config.toml"), format!("limit.{dl} = 1\n")).unwrap();
    // The line beside the record of moves wins.
    let own = run(&e, &["move", n.to_str().unwrap(), "--to", to]);
    assert!(own.status.success(), "{}", out(&own));
    assert!(out(&own).contains("limit 100%."), "{}", out(&own));
    // Without it, space-hunter's limit applies.
    fs::write(e.cm.join("config.toml"), "").unwrap();
    let sh = run(&e, &["move", n.to_str().unwrap(), "--to", to]);
    assert_eq!(sh.status.code(), Some(3), "{}", out(&sh));
    let t = out(&sh);
    assert!(t.contains("limit 1%."), "{t}");
    assert!(t.contains("over its 1% limit"), "{t}");
}

#[test]
fn several_folders_move_together_in_either_order() {
    let Some(e) = env("batch") else { return };
    let n = nuget(&e);
    let proj = e.home.join(r"Dev\app");
    let target = proj.join("target");
    write(&target.join(".rustc_info.json"), 10, 1);
    write(&target.join(r"debug\big.rlib"), 2_000_000, 1);
    let (bn, bt) = (contents(&n), contents(&target));
    let to = e.dest.to_str().unwrap();
    let a = run(&e, &["move", n.to_str().unwrap(), target.to_str().unwrap(), "--to", to]);
    let b = run(&e, &["move", target.to_str().unwrap(), n.to_str().unwrap(), "--to", to]);
    assert!(a.status.success(), "{}", out(&a));
    assert_eq!(out(&a), out(&b));
    let t = out(&a);
    assert!(t.contains("Together: 2 folders, 0.00 GB (2,320,087 bytes) in 5 files"), "{t}");
    assert!(t.contains("Dry run: nothing was changed. Add --yes to move all 2."), "{t}");
    assert_eq!(t.matches("Dry run").count(), 1, "one dry-run line for the batch: {t}");
    assert!(!is_junction(&n) && !is_junction(&target));

    // A folder inside another named one stops the whole batch.
    let inner = n.join("serilog");
    let o = run(
        &e,
        &["move", n.to_str().unwrap(), inner.to_str().unwrap(), "--to", to, "--any", "--yes"],
    );
    assert_eq!(o.status.code(), Some(3), "{}", out(&o));
    assert!(
        out(&o).contains("which is also named") && out(&o).contains("Nothing was moved"),
        "{}",
        out(&o)
    );
    assert!(!is_junction(&n));

    let y = run(&e, &["move", n.to_str().unwrap(), target.to_str().unwrap(), "--to", to, "--yes"]);
    assert!(y.status.success(), "{}{}", out(&y), err(&y));
    assert!(is_junction(&n) && is_junction(&target));
    assert_eq!((contents(&n), contents(&target)), (bn.clone(), bt.clone()));
    let s = out(&run(&e, &["moves"]));
    assert!(s.contains("  1  ") && s.contains("  2  "), "{s}");
    for id in ["1", "2"] {
        assert!(run(&e, &["back", id, "--yes"]).status.success());
    }
    assert!(!is_junction(&n) && !is_junction(&target));
    assert_eq!((contents(&n), contents(&target)), (bn, bt));
}

#[test]
fn temp_moves_by_changing_temp_and_tmp_and_back_restores_them() {
    let Some(e) = env("temp") else { return };
    let temp = e.home.join(r"AppData\Local\Temp");
    write(&temp.join(r"some-app\log.txt"), 5000, 1);
    let o = run(&e, &["move", temp.to_str().unwrap(), "--to", e.dest.to_str().unwrap()]);
    assert!(o.status.success(), "{}", out(&o));
    assert!(out(&o).contains("TEMP and TMP name the new folder"), "{}", out(&o));
    let env_before = fs::read_to_string(e.cm.join("env.txt")).unwrap();

    let o = run(&e, &["move", temp.to_str().unwrap(), "--to", e.dest.to_str().unwrap(), "--yes"]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    let vars = fs::read_to_string(e.cm.join("env.txt")).unwrap();
    let new_temp = e.dest.join(&temp.to_str().unwrap()[0..1]).join(&temp.to_str().unwrap()[3..]);
    assert!(vars.contains(&format!("TEMP={}", new_temp.display())), "{vars}");
    assert!(vars.contains(&format!("TMP={}", new_temp.display())), "{vars}");
    assert!(new_temp.is_dir());
    assert!(
        temp.join(r"some-app\log.txt").exists(),
        "the old temp folder is left for the person"
    );
    assert!(out(&o).contains("Get-ChildItem -LiteralPath"), "{}", out(&o));

    let b = run(&e, &["back", "1", "--yes"]);
    assert!(b.status.success(), "{}{}", out(&b), err(&b));
    let mut after: Vec<String> = fs::read_to_string(e.cm.join("env.txt"))
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    let mut want: Vec<String> = env_before.lines().map(String::from).collect();
    after.sort();
    want.sort();
    assert_eq!(after, want);
}

#[test]
fn list_names_caches_the_same_in_either_order() {
    let Some(e) = env("list") else { return };
    let n = nuget(&e);
    let proj = e.home.join(r"Dev\app");
    write(&proj.join(r"target\.rustc_info.json"), 10, 1);
    write(&proj.join(r"target\debug\big.rlib"), 2_000_000, 1);
    write(&proj.join(r"src\main.rs"), 100, 1);
    let a = run(&e, &["caches", proj.to_str().unwrap(), n.to_str().unwrap(), "--min-mb", "0"]);
    let b = run(&e, &["caches", n.to_str().unwrap(), proj.to_str().unwrap(), "--min-mb", "0"]);
    assert!(a.status.success(), "{}", err(&a));
    assert_eq!(out(&a), out(&b));
    let t = out(&a);
    let target = t.lines().find(|l| l.ends_with(r"app\target")).expect("target listed");
    assert!(target.contains("Rust build output"), "{t}");
    assert!(t.contains("NuGet cache"), "{t}");
    assert!(!t.contains(r"app\src"), "{t}");
    assert!(t.contains("Total: 0.0 GB in 2 folders."), "{t}");

    let small = out(&run(&e, &["caches", proj.to_str().unwrap()]));
    assert!(small.contains("Not listed: 1 folder under 100 MB"), "{small}");
}

#[test]
fn help_and_bad_input_have_exits() {
    let Some(e) = env("help") else { return };
    assert!(out(&run(&e, &["help"])).contains("space-hunter back <move number>"));
    assert_eq!(run(&e, &["frobnicate"]).status.code(), Some(2));
    assert_eq!(run(&e, &["move"]).status.code(), Some(2));
    assert_eq!(run(&e, &["caches"]).status.code(), Some(2));
    assert_eq!(run(&e, &["back", "x"]).status.code(), Some(2));
    assert_eq!(run(&e, &["back", "9"]).status.code(), Some(3));
    assert_eq!(run(&e, &["caches", "--port"]).status.code(), Some(2));
    assert!(out(&run(&e, &["moves"])).contains("No moves yet."));
}

/// Ends the window if a check fails before Stop is pressed.
struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

fn http(port: u16, req: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut buf = String::new();
    let _ = s.read_to_string(&mut buf);
    buf
}

#[test]
fn window_shows_moves_and_candidates_and_stop_ends_it() {
    let Some(e) = env("ui") else { return };
    let n = nuget(&e);
    assert!(run(&e, &["move", n.to_str().unwrap(), "--to", e.dest.to_str().unwrap(), "--yes"])
        .status
        .success());
    let proj = e.home.join(r"Dev\app");
    write(&proj.join(r"target\.rustc_info.json"), 10, 1);
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut child = Kill(
        Command::new(env!("CARGO_BIN_EXE_space-hunter"))
            .args([
                "ui",
                proj.to_str().unwrap(),
                "--port",
                &port.to_string(),
                "--min-mb",
                "0",
                "--no-open",
            ])
            .env("USERPROFILE", &e.home)
            .env("CACHE_MOVER_HOME", &e.cm)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let start = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(start.elapsed() < Duration::from_secs(20), "window never opened");
        std::thread::sleep(Duration::from_millis(100));
    }
    let host = format!("127.0.0.1:{port}");
    let page = http(port, &format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n"));
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains("<h1>Space Hunter</h1>") && page.contains("Stop window"), "{page}");
    assert!(page.contains("space-hunter back 1") && page.contains("old copy waiting"), "{page}");
    assert!(
        page.contains("Rust build output") && page.contains("space-hunter move &#39;"),
        "{page}"
    );
    let other = http(port, &format!("GET / HTTP/1.1\r\nHost: evil.example:{port}\r\n\r\n"));
    assert!(other.starts_with("HTTP/1.1 403"), "{other}");
    let stop = http(
        port,
        &format!("POST /stop HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\r\n"),
    );
    assert!(stop.starts_with("HTTP/1.1 200"), "{stop}");
    let start = Instant::now();
    loop {
        if let Some(code) = child.0.try_wait().unwrap() {
            assert!(code.success());
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "Stop did not end the window");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_junction_replaced_by_a_new_folder_gets_the_commands_to_move_it_again() {
    let Some(e) = env("replaced") else { return };
    let n = nuget(&e);
    let to = e.dest.to_str().unwrap();
    assert!(run(&e, &["move", n.to_str().unwrap(), "--to", to, "--yes"]).status.success());
    let s = run(&e, &["moves"]);
    assert_eq!(s.status.code(), Some(0), "{}", out(&s));
    assert!(out(&s).contains("The move is in place."), "{}", out(&s));

    // What `cargo clean` and a rebuild do: the link goes and a new folder takes its place.
    fs::remove_dir(&n).unwrap();
    write(&n.join("fresh.bin"), 1_000, 9);
    let copy = e.dest.join(n.to_str().unwrap().replacen(':', "", 1));
    let s = run(&e, &["moves"]);
    let t = out(&s);
    assert_eq!(s.status.code(), Some(5), "{t}");
    assert!(t.contains("no longer a junction"), "{t}");
    assert!(
        t.contains(&format!("copy no longer in use: Remove-Item -LiteralPath '{}'", copy.display())),
        "{t}"
    );
    assert!(
        t.contains(&format!("old copy waiting: Remove-Item -LiteralPath '{}'", old(&n).display())),
        "{t}"
    );
    let again = format!("space-hunter move '{}' --to '{to}'", n.display());
    assert!(
        t.contains(&format!("move the new folder again (after the delete commands above): {again}")),
        "{t}"
    );
    assert!(t.find("copy no longer").unwrap() < t.find("old copy waiting").unwrap(), "{t}");
    assert!(t.find("old copy waiting").unwrap() < t.find("move the new folder").unwrap(), "{t}");
    assert!(t.contains("1 of 1 move is not in place."), "{t}");
    assert!(n.join("fresh.bin").is_file(), "status changes nothing");

    // The person runs the two deletes, then the printed move.
    fs::remove_dir_all(&copy).unwrap();
    fs::remove_dir_all(old(&n)).unwrap();
    let m = run(&e, &["move", n.to_str().unwrap(), "--to", to, "--yes"]);
    assert!(m.status.success(), "{}{}", out(&m), err(&m));
    assert!(is_junction(&n) && n.join("fresh.bin").is_file());
    let s = run(&e, &["moves"]);
    assert_eq!(s.status.code(), Some(0), "{}", out(&s));
    assert!(out(&s).contains("All 2 moves are in place."), "{}", out(&s));
}

#[test]
fn a_copy_gone_from_a_connected_drive_is_not_in_place() {
    let Some(e) = env("gone") else { return };
    let n = nuget(&e);
    assert!(run(&e, &["move", n.to_str().unwrap(), "--to", e.dest.to_str().unwrap(), "--yes"])
        .status
        .success());
    let copy = e.dest.join(n.to_str().unwrap().replacen(':', "", 1));
    let aside = PathBuf::from(format!("{}.aside", copy.display()));
    fs::rename(&copy, &aside).unwrap();
    let s = run(&e, &["moves"]);
    let t = out(&s);
    assert_eq!(s.status.code(), Some(5), "{t}");
    let dl = e.dest.to_string_lossy().chars().next().unwrap().to_ascii_uppercase();
    assert!(
        t.contains(&format!("which cannot be reached: {dl}: is connected, but the copy is not there.")),
        "{t}"
    );
    assert!(t.contains("puts the old copy back: space-hunter back 1"), "{t}");
    // The undo it names works from here.
    let b = run(&e, &["back", "1", "--yes"]);
    assert!(b.status.success(), "{}{}", out(&b), err(&b));
    assert!(!is_junction(&n) && n.join("serilog.nupkg.metadata").is_file());
    let s = run(&e, &["moves"]);
    assert_eq!(s.status.code(), Some(0), "{}", out(&s));
}

#[test]
fn folders_space_hunter_skips_are_never_listed_or_moved() {
    let Some(e) = env("shskip") else { return };
    let n = nuget(&e);
    let proj = e.home.join(r"Dev\app");
    let target = proj.join("target");
    write(&target.join(".rustc_info.json"), 10, 1);
    write(&target.join(r"debug\big.rlib"), 2_000_000, 1);
    let to = e.dest.to_str().unwrap();
    let list = |e: &Env| out(&run(e, &["caches", e.home.to_str().unwrap(), "--min-mb", "0"]));
    let t = list(&e);
    assert!(
        t.contains(&target.display().to_string()) && t.contains(&n.display().to_string()),
        "{t}"
    );

    // Spelled in another case, as a person might type it.
    fs::create_dir_all(e.home.join(".space-hunter")).unwrap();
    let skip = target.display().to_string().to_uppercase();
    fs::write(e.home.join(r".space-hunter\config.toml"), format!("skip = {skip}\n")).unwrap();
    let t = list(&e);
    assert!(
        !t.contains(&target.display().to_string()) && t.contains(&n.display().to_string()),
        "{t}"
    );

    let o = run(&e, &["move", target.to_str().unwrap(), "--to", to]);
    assert_eq!(o.status.code(), Some(3), "{}", out(&o));
    assert!(
        out(&o).contains(&format!("is under `skip = {skip}` in the settings")),
        "{}",
        out(&o)
    );
    let o = run(&e, &["move", proj.to_str().unwrap(), "--to", to, "--any"]);
    assert_eq!(o.status.code(), Some(3), "{}", out(&o));
    assert!(out(&o).contains(&format!("holds {skip}, which `skip`")), "{}", out(&o));
    // A folder beside it still moves.
    assert!(run(&e, &["move", n.to_str().unwrap(), "--to", to, "--yes"]).status.success());
    assert!(!is_junction(&target) && target.join(r"debug\big.rlib").is_file());
}

/// Moves made with cache-mover before the two tools became one are found on their own.
#[test]
fn moves_made_with_cache_mover_are_shown_and_can_be_undone() {
    let Some(e) = env("earlier") else { return };
    let n = nuget(&e);
    let before = contents(&n);
    let earlier = e.home.join(".cache-mover");
    fs::rename(&e.cm, &earlier).unwrap();
    let go = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_space-hunter"))
            .args(args)
            .env("USERPROFILE", &e.home)
            .env("LOCALAPPDATA", e.home.join(r"AppData\Local"))
            .env_remove("CACHE_MOVER_HOME")
            .env_remove("SPACE_HUNTER_HOME")
            .output()
            .unwrap()
    };
    assert!(go(&["move", n.to_str().unwrap(), "--to", e.dest.to_str().unwrap(), "--yes"])
        .status
        .success());
    assert!(earlier.join("moves.tsv").is_file(), "the earlier record is the one in use");
    assert!(out(&go(&["moves"])).contains("The move is in place."));
    assert!(go(&["back", "1", "--yes"]).status.success());
    assert_eq!(contents(&n), before);
    // Without one, everything is in space-hunter's folder.
    fs::rename(&earlier, e.home.join("aside")).unwrap();
    fs::create_dir_all(e.home.join(".space-hunter")).unwrap();
    let o = go(&["moves"]);
    assert!(out(&o).contains(r"\.space-hunter\moves.tsv"), "{}", out(&o));
}
