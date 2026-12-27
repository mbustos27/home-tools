//! `library fetch` end to end, against a small HTTP server on this machine (never the internet): what it downloads, how it resumes, what it refuses, and above all what it leaves behind when something goes wrong.
use assert_cmd::Command;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Clone)]
enum Route {
    /// Serves the bytes and honours `Range: bytes=N-`.
    File(Vec<u8>),
    /// Serves the whole file with 200 whatever the request asks.
    FileNoRange(Vec<u8>),
    Redirect(String),
    Status(u16),
    /// Promises all the bytes, sends only the first `n`, and hangs up.
    Short(Vec<u8>, usize),
}

/// The ETag the test server gives a file: a function of its bytes, so a changed file has another one.
fn etag(data: &[u8]) -> String {
    format!("\"v{}\"", data.iter().map(|b| u64::from(*b)).sum::<u64>())
}

type Log = Arc<Mutex<Vec<(String, Option<String>)>>>;

struct Server {
    addr: String,
    routes: Arc<Mutex<HashMap<String, Route>>>,
    log: Log,
    /// The `If-Range` header of every request, in order.
    if_ranges: Arc<Mutex<Vec<Option<String>>>>,
}

impl Server {
    fn start() -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let routes: Arc<Mutex<HashMap<String, Route>>> = Arc::default();
        let log: Log = Arc::default();
        let if_ranges: Arc<Mutex<Vec<Option<String>>>> = Arc::default();
        let (r, l, a, i) = (routes.clone(), log.clone(), addr.clone(), if_ranges.clone());
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (r, l, a, i) = (r.clone(), l.clone(), a.clone(), i.clone());
                thread::spawn(move || handle(stream, &r, &l, &i, &a));
            }
        });
        Server { addr, routes, log, if_ranges }
    }
    fn if_ranges(&self) -> Vec<Option<String>> {
        self.if_ranges.lock().unwrap().clone()
    }
    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }
    fn set(&self, path: &str, route: Route) {
        self.routes.lock().unwrap().insert(path.to_string(), route);
    }
    fn requests(&self) -> Vec<(String, Option<String>)> {
        self.log.lock().unwrap().clone()
    }
    fn asked_for(&self, path: &str) -> usize {
        self.requests().iter().filter(|(p, _)| p == path).count()
    }
}

fn handle(mut stream: TcpStream, routes: &Mutex<HashMap<String, Route>>, log: &Log, if_ranges: &Mutex<Vec<Option<String>>>, addr: &str) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut first = String::new();
    if reader.read_line(&mut first).unwrap_or(0) == 0 {
        return;
    }
    let path = first.split_whitespace().nth(1).unwrap_or("/").to_string();
    let mut range = None;
    let mut if_range = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("range") {
                range = Some(value.trim().to_string());
            } else if name.eq_ignore_ascii_case("if-range") {
                if_range = Some(value.trim().to_string());
            }
        }
    }
    log.lock().unwrap().push((path.clone(), range.clone()));
    if_ranges.lock().unwrap().push(if_range.clone());
    let route = routes.lock().unwrap().get(&path).cloned();
    let send = |stream: &mut TcpStream, head: String, body: &[u8]| {
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
        let _ = stream.flush();
        // Closing at once can cost the client the last bytes on a busy machine, so wait until it has hung up.
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
        let _ = std::io::copy(&mut (&*stream), &mut std::io::sink());
    };
    match route {
        None => send(&mut stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(), b""),
        Some(Route::Status(code)) => {
            let extra = if code == 429 { "Retry-After: 120\r\n" } else { "" };
            send(&mut stream, format!("HTTP/1.1 {code} X\r\n{extra}Content-Length: 0\r\nConnection: close\r\n\r\n"), b"");
        }
        Some(Route::Redirect(to)) => {
            send(&mut stream, format!("HTTP/1.1 302 Found\r\nLocation: http://{addr}{to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"), b"")
        }
        Some(Route::FileNoRange(data)) => send(&mut stream, format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len()), &data),
        Some(Route::Short(data, n)) => {
            send(&mut stream, format!("HTTP/1.1 200 OK\r\nETag: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", etag(&data), data.len()), &data[..n])
        }
        Some(Route::File(data)) => {
            let tag = etag(&data);
            // a range request whose If-Range names another file than the one served now gets the whole file, as HTTP says
            let wanted = range.as_deref().filter(|_| if_range.as_deref().is_none_or(|v| v == tag));
            let start = wanted.and_then(|r| r.strip_prefix("bytes=")).and_then(|r| r.strip_suffix('-')).and_then(|r| r.parse::<usize>().ok());
            match start {
                None => send(&mut stream, format!("HTTP/1.1 200 OK\r\nETag: {tag}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len()), &data),
                Some(n) if n >= data.len() => send(
                    &mut stream,
                    format!("HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", data.len()),
                    b"",
                ),
                Some(n) => send(
                    &mut stream,
                    format!(
                        "HTTP/1.1 206 Partial Content\r\nETag: {tag}\r\nContent-Range: bytes {n}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        data.len() - 1,
                        data.len(),
                        data.len() - n
                    ),
                    &data[n..],
                ),
            }
        }
    }
}

struct Fx {
    dir: tempfile::TempDir,
    server: Server,
}

const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const ABC_MD5: &str = "900150983cd24fb0d6963f7d28e17f72";
const HEADER: &str = "id,shelf,name,method,url,bytes,basis,note,dest,sum\n";

impl Fx {
    fn new() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("lib")).unwrap();
        Fx { dir, server: Server::start() }
    }
    fn root(&self) -> PathBuf {
        self.dir.path().join("lib")
    }
    fn manifest(&self) -> String {
        fs::read_to_string(self.root().join("manifest.csv")).unwrap_or_default()
    }
    /// A `download` row on shelf `core` fetching `path` from the test server into `zim/<id>.zim`.
    fn row(&self, id: &str, path: &str, sum: &str) -> String {
        let sum = if sum.is_empty() { String::new() } else { self.server.url(sum) };
        format!("{id},core,Item {id},download,{},,cc0,a note,zim/{id}.zim,{sum}\n", self.server.url(path))
    }
    fn shelves(&self, rows: &[String]) -> PathBuf {
        let path = self.dir.path().join("shelves.csv");
        fs::write(&path, format!("{HEADER}{}", rows.concat())).unwrap();
        path
    }
    fn fetch(&self, shelves: &Path, extra: &[&str]) -> (i32, String, String) {
        self.fetch_env(shelves, extra, &[])
    }
    fn fetch_env(&self, shelves: &Path, extra: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
        let mut cmd = Command::cargo_bin("library").unwrap();
        cmd.env_remove("LIBRARY_ROOT")
            .env("LIBRARY_ALLOW_HTTP", "1")
            .env("LIBRARY_FREE_BYTES", (1u64 << 40).to_string())
            .args(["fetch", "--pause-secs", "0", "--shelves"])
            .arg(shelves)
            .args(extra)
            .arg("--root")
            .arg(self.root());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = cmd.output().unwrap();
        (out.status.code().unwrap(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
    }
    fn verify(&self) -> (i32, String) {
        let out = Command::cargo_bin("library").unwrap().env_remove("LIBRARY_ROOT").arg("verify").arg("--root").arg(self.root()).output().unwrap();
        (out.status.code().unwrap(), String::from_utf8_lossy(&out.stdout).into_owned())
    }
    fn zim(&self, id: &str) -> PathBuf {
        self.root().join("zim").join(format!("{id}.zim"))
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
fn a_preview_uses_no_network_and_writes_nothing() {
    let fx = Fx::new();
    fx.server.set("/a", Route::File(b"abc".to_vec()));
    let shelves = fx.shelves(&[fx.row("a", "/a", "")]);
    let before = tree(fx.dir.path());
    let (code, out, err) = fx.fetch(&shelves, &["--shelf", "core"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("fetch  a") && out.contains("Nothing written and no network used"), "{out}");
    assert!(fx.server.requests().is_empty());
    assert_eq!(tree(fx.dir.path()), before);
    assert!(!fx.root().join("zim").exists(), "the preview must not even create folders");
}

#[test]
fn http_addresses_are_refused_without_the_test_hook() {
    let fx = Fx::new();
    let shelves = fx.shelves(&[fx.row("a", "/a", "")]);
    let out = Command::cargo_bin("library")
        .unwrap()
        .env_remove("LIBRARY_ROOT")
        .env_remove("LIBRARY_ALLOW_HTTP")
        .env("LIBRARY_FREE_BYTES", "1099511627776")
        .args(["fetch", "--shelf", "core", "--shelves"])
        .arg(&shelves)
        .arg("--root")
        .arg(fx.root())
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("https only"));
    assert!(fx.server.requests().is_empty());
}

#[test]
fn apply_needs_a_named_batch() {
    let fx = Fx::new();
    let shelves = fx.shelves(&[fx.row("a", "/a", "")]);
    let (code, _, err) = fx.fetch(&shelves, &["--apply"]);
    assert_eq!(code, 2);
    assert!(err.contains("--shelf or --only"), "{err}");
    assert!(fx.server.requests().is_empty());
}

#[test]
fn a_batch_is_downloaded_recorded_and_verifies_clean() {
    let fx = Fx::new();
    fx.server.set("/a", Route::File(b"abc".to_vec()));
    let shelves = fx.shelves(&[fx.row("a", "/a", "")]);
    let (code, out, err) = fx.fetch(&shelves, &["--only", "a", "--apply"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(fs::read(fx.zim("a")).unwrap(), b"abc");
    let manifest = fx.manifest();
    assert!(manifest.contains(&format!("zim/a.zim,{ABC_SHA256},3,{}", fx.server.url("/a"))), "{manifest}");
    assert!(manifest.contains(",cc0,a note,"), "{manifest}");
    assert_eq!(fx.verify().0, 0);
    assert!(!fx.root().join("zim/a.zim.library-part").exists());
    assert!(!fx.root().join("manifest.csv.library-lock").exists(), "the lock must be released");
}

#[test]
fn a_matching_sha256_file_is_accepted_and_a_wrong_one_sets_the_file_aside() {
    let fx = Fx::new();
    fx.server.set("/a", Route::File(b"abc".to_vec()));
    fx.server.set("/a.sha256", Route::File(format!("{ABC_SHA256}  a.zim\n").into_bytes()));
    let shelves = fx.shelves(&[fx.row("a", "/a", "/a.sha256")]);
    let (code, out, _) = fx.fetch(&shelves, &["--only", "a", "--apply"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("checksum matches"), "{out}");

    let fx = Fx::new();
    fx.server.set("/a", Route::File(b"abc".to_vec()));
    fx.server.set("/a.sha256", Route::File(format!("{}  a.zim\n", "0".repeat(64)).into_bytes()));
    let shelves = fx.shelves(&[fx.row("a", "/a", "/a.sha256")]);
    let (code, _, err) = fx.fetch(&shelves, &["--only", "a", "--apply"]);
    assert_eq!(code, 1);
    assert!(err.contains("CHECKSUM MISMATCH"), "{err}");
    assert!(!fx.zim("a").exists());
    assert!(fx.root().join("zim/a.zim.library-bad").exists());
    assert!(!fx.manifest().contains("zim/a.zim"), "a failed download must never be recorded");
    let (code, out) = fx.verify();
    assert_eq!(code, 4, "no manifest at all is could-not-determine: {out}");
}

#[test]
fn an_md5_file_is_accepted_for_the_check() {
    let fx = Fx::new();
    fx.server.set("/a", Route::File(b"abc".to_vec()));
    fx.server.set("/a.md5", Route::File(format!("{ABC_MD5}  a.zim\n").into_bytes()));
    let shelves = fx.shelves(&[fx.row("a", "/a", "/a.md5")]);
    let (code, out, err) = fx.fetch(&shelves, &["--only", "a", "--apply"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("checksum matches"), "{out}");
    assert!(fx.manifest().contains(ABC_SHA256), "the manifest records SHA-256 even when the site published MD5");
}

#[test]
fn a_redirect_is_followed() {
    let fx = Fx::new();
    fx.server.set("/old", Route::Redirect("/new".into()));
    fx.server.set("/new", Route::File(b"abc".to_vec()));
    let shelves = fx.shelves(&[fx.row("a", "/old", "")]);
    assert_eq!(fx.fetch(&shelves, &["--only", "a", "--apply"]).0, 0);
    assert_eq!(fs::read(fx.zim("a")).unwrap(), b"abc");
}

#[test]
fn a_partial_file_is_continued_not_started_over() {
    let fx = Fx::new();
    fx.server.set("/a", Route::File(b"abcdefghij".to_vec()));
    fs::create_dir_all(fx.root().join("zim")).unwrap();
    fs::write(fx.root().join("zim/a.zim.library-part"), b"abc").unwrap();
    fs::write(fx.root().join("zim/a.zim.library-meta"), etag(b"abcdefghij")).unwrap();
    let shelves = fx.shelves(&[fx.row("a", "/a", "")]);
    let (code, out, err) = fx.fetch(&shelves, &["--only", "a", "--apply"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(fx.server.requests(), vec![("/a".to_string(), Some("bytes=3-".to_string()))]);
    assert_eq!(fx.server.if_ranges(), vec![Some(etag(b"abcdefghij"))], "the resume asks the server to vouch for the file");
    assert!(!fx.root().join("zim/a.zim.library-meta").exists(), "the note goes when the file is in place");
    assert_eq!(fs::read(fx.zim("a")).unwrap(), b"abcdefghij");
    assert!(out.contains("continued from 3 B"), "{out}");
    assert_eq!(fx.verify().0, 0, "the hash covers the old part and the new bytes together");
}

#[test]
fn a_server_that_ignores_the_range_gets_a_clean_restart() {
    let fx = Fx::new();
    fx.server.set("/a", Route::FileNoRange(b"abcdefghij".to_vec()));
    fs::create_dir_all(fx.root().join("zim")).unwrap();
    fs::write(fx.root().join("zim/a.zim.library-part"), b"XXXX").unwrap();
    fs::write(fx.root().join("zim/a.zim.library-meta"), "\"some-validator\"").unwrap();
    let shelves = fx.shelves(&[fx.row("a", "/a", "")]);
    assert_eq!(fx.fetch(&shelves, &["--only", "a", "--apply"]).0, 0);
    assert_eq!(fs::read(fx.zim("a")).unwrap(), b"abcdefghij");
    assert_eq!(fx.verify().0, 0);
}

#[test]
fn a_connection_that_drops_keeps_the_partial_file_and_the_next_run_finishes_it() {
    let fx = Fx::new();
    fx.server.set("/a", Route::Short(b"abcdefghij".to_vec(), 4));
    let shelves = fx.shelves(&[fx.row("a", "/a", "")]);
    let (code, _, err) = fx.fetch(&shelves, &["--only", "a", "--apply"]);
    assert_eq!(code, 1);
    assert!(err.contains("partial file is kept"), "{err}");
    assert_eq!(fs::read(fx.root().join("zim/a.zim.library-part")).unwrap(), b"abcd");
    assert!(!fx.zim("a").exists() && !fx.manifest().contains("zim/a.zim"));
    fx.server.set("/a", Route::File(b"abcdefghij".to_vec()));
    assert_eq!(fx.fetch(&shelves, &["--only", "a", "--apply"]).0, 0);
    assert_eq!(fs::read(fx.zim("a")).unwrap(), b"abcdefghij");
    assert_eq!(fx.verify().0, 0);
}

#[test]
fn one_item_failing_does_not_stop_the_others_but_does_end_at_attention() {
    let fx = Fx::new();
    fx.server.set("/b", Route::File(b"abc".to_vec()));
    let shelves = fx.shelves(&[fx.row("a", "/missing", ""), fx.row("b", "/b", "")]);
    let (code, out, err) = fx.fetch(&shelves, &["--shelf", "core", "--apply"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("the server answered 404"), "{err}");
    assert!(out.contains("Fetched 1, failed 1"), "{out}");
    assert!(fx.zim("b").exists() && !fx.zim("a").exists());
    assert!(fx.manifest().contains("zim/b.zim") && !fx.manifest().contains("zim/a.zim"));
}

#[test]
fn a_slow_down_from_the_server_ends_the_run_without_trying_the_rest() {
    let fx = Fx::new();
    fx.server.set("/a", Route::File(b"abc".to_vec()));
    fx.server.set("/b", Route::Status(429));
    fx.server.set("/c", Route::File(b"abc".to_vec()));
    let shelves = fx.shelves(&[fx.row("a", "/a", ""), fx.row("b", "/b", ""), fx.row("c", "/c", "")]);
    let (code, out, err) = fx.fetch(&shelves, &["--shelf", "core", "--apply"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("Retry-After: 120") && err.contains("try again later"), "{err}");
    assert_eq!(fx.server.asked_for("/c"), 0, "the third item must not be tried");
    assert!(out.contains("1 not tried"), "{out}");
    assert!(fx.zim("a").exists());
}

#[test]
fn what_the_manifest_already_holds_is_not_fetched_again() {
    let fx = Fx::new();
    fx.server.set("/a", Route::File(b"abc".to_vec()));
    let shelves = fx.shelves(&[fx.row("a", "/a", "")]);
    assert_eq!(fx.fetch(&shelves, &["--only", "a", "--apply"]).0, 0);
    let asked = fx.server.requests().len();
    let (code, out, _) = fx.fetch(&shelves, &["--only", "a", "--apply"]);
    assert_eq!(code, 0);
    assert!(out.contains("have   a") && out.contains("Fetched 0, failed 0"), "{out}");
    assert_eq!(fx.server.requests().len(), asked);
}

#[test]
fn a_file_already_at_the_destination_is_never_overwritten() {
    let fx = Fx::new();
    fx.server.set("/a", Route::File(b"abc".to_vec()));
    fs::create_dir_all(fx.root().join("zim")).unwrap();
    fs::write(fx.zim("a"), b"precious").unwrap();
    let shelves = fx.shelves(&[fx.row("a", "/a", "")]);
    let (code, out, _) = fx.fetch(&shelves, &["--shelf", "core", "--apply"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("not overwritten"), "{out}");
    assert_eq!(fs::read(fx.zim("a")).unwrap(), b"precious");
    assert!(fx.server.requests().is_empty());
    assert_eq!(fx.fetch(&shelves, &["--only", "a", "--apply"]).0, 1, "naming an item that was refused is attention");
}

#[test]
fn not_enough_free_space_refuses_before_a_single_byte_is_written() {
    let fx = Fx::new();
    fx.server.set("/a", Route::File(b"abcdefghij".to_vec()));
    let shelves = fx.shelves(&[fx.row("a", "/a", "")]);
    let (code, out, err) = fx.fetch_env(&shelves, &["--only", "a", "--apply", "--keep-free-gb", "0"], &[("LIBRARY_FREE_BYTES", "5")]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("not enough free space"), "{err}");
    assert!(!fx.zim("a").exists() && !fx.root().join("zim/a.zim.library-part").exists());
    assert!(!fx.manifest().contains("zim/a.zim"));
}

#[test]
fn a_batch_that_the_list_says_cannot_fit_is_not_started() {
    let fx = Fx::new();
    let shelves = fx.dir.path().join("shelves.csv");
    fs::write(&shelves, format!("{HEADER}big,core,Big,download,{},999999999999,cc0,,zim/big.zim,\n", fx.server.url("/big"))).unwrap();
    let (code, out, _) = fx.fetch_env(&shelves, &["--only", "big", "--apply", "--keep-free-gb", "0"], &[("LIBRARY_FREE_BYTES", "1000")]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Not starting: the batch does not fit"), "{out}");
    assert!(fx.server.requests().is_empty());
}

#[test]
fn rsync_mirror_and_manual_items_are_skipped_with_a_reason() {
    let fx = Fx::new();
    let shelves = fx.dir.path().join("shelves.csv");
    fs::write(
        &shelves,
        format!("{HEADER}r,core,R,rsync,rsync://x.org/r,,cc0,,books/r,\nm,core,M,mirror,https://x.org/m,,cc0,,books/m,\nu,core,U,manual,,,unknown,,books/u,\n"),
    )
    .unwrap();
    let (code, out, _) = fx.fetch(&shelves, &["--shelf", "core"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("rsync items are not in this version") && out.contains("mirror items are not in this version") && out.contains("needs a look first"),
        "{out}"
    );
    assert_eq!(fx.fetch(&shelves, &["--only", "r"]).0, 1);
}

#[test]
fn an_unknown_shelf_or_id_is_could_not_determine() {
    let fx = Fx::new();
    let shelves = fx.shelves(&[fx.row("a", "/a", "")]);
    assert_eq!(fx.fetch(&shelves, &["--shelf", "nope"]).0, 4);
    assert_eq!(fx.fetch(&shelves, &["--only", "nope"]).0, 4);
}

#[test]
fn another_run_holding_the_manifest_lock_stops_a_fetch_before_it_starts() {
    let fx = Fx::new();
    fx.server.set("/a", Route::File(b"abc".to_vec()));
    fs::write(fx.root().join("manifest.csv.library-lock"), "held by process 1\n").unwrap();
    let shelves = fx.shelves(&[fx.row("a", "/a", "")]);
    let (code, _, err) = fx.fetch(&shelves, &["--only", "a", "--apply"]);
    assert_eq!(code, 4);
    assert!(err.contains("another run") && err.contains("delete that file"), "{err}");
    assert!(fx.server.requests().is_empty());
    assert!(fx.root().join("manifest.csv.library-lock").exists(), "a lock this run did not take must not be removed");
}

#[test]
fn a_checksum_file_that_cannot_be_read_keeps_the_finished_download_for_a_retry() {
    let fx = Fx::new();
    fx.server.set("/a", Route::File(b"abc".to_vec()));
    let shelves = fx.shelves(&[fx.row("a", "/a", "/a.sha256")]);
    let (code, _, err) = fx.fetch(&shelves, &["--only", "a", "--apply"]);
    assert_eq!(code, 1);
    assert!(err.contains("checksum file could not be read"), "{err}");
    assert_eq!(fs::read(fx.root().join("zim/a.zim.library-part")).unwrap(), b"abc");
    assert!(!fx.zim("a").exists() && !fx.manifest().contains("zim/a.zim"));
    fx.server.set("/a.sha256", Route::File(format!("{ABC_SHA256}\n").into_bytes()));
    let (code, out, err) = fx.fetch(&shelves, &["--only", "a", "--apply"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("checksum matches"), "{out}");
    assert_eq!(fx.verify().0, 0);
}

#[test]
fn the_tools_working_files_are_not_unlisted_and_add_never_records_them() {
    let fx = Fx::new();
    fs::write(fx.root().join("book.txt"), b"x").unwrap();
    fs::write(fx.root().join("book.txt.library-part"), b"half").unwrap();
    let out = Command::cargo_bin("library")
        .unwrap()
        .env_remove("LIBRARY_ROOT")
        .args(["add", ".", "--source", "local", "--basis", "cc0", "--apply", "--root"])
        .arg(fx.root())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(fx.manifest().contains("book.txt,") && !fx.manifest().contains("library-part"), "{}", fx.manifest());
    let (code, out) = fx.verify();
    assert_eq!(code, 0, "{out}");
}

#[test]
fn a_file_that_changed_on_the_server_is_never_joined_to_the_old_partial_file() {
    let fx = Fx::new();
    let shelves = fx.shelves(&[fx.row("a", "/a", "")]);
    fx.server.set("/a", Route::Short(b"OLD-edition!".to_vec(), 4));
    assert_eq!(fx.fetch(&shelves, &["--only", "a", "--apply"]).0, 1, "the connection drops after 4 bytes");
    assert_eq!(fs::read(fx.root().join("zim/a.zim.library-part")).unwrap(), b"OLD-");
    // the same address now serves a different edition
    fx.server.set("/a", Route::File(b"new-edition-with-other-bytes".to_vec()));
    let (code, out, err) = fx.fetch(&shelves, &["--only", "a", "--apply"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(fs::read(fx.zim("a")).unwrap(), b"new-edition-with-other-bytes", "no bytes of the old edition");
    assert_eq!(fx.server.if_ranges().last().unwrap().as_deref(), Some(etag(b"OLD-edition!").as_str()), "the resume asked the server to vouch for the old file");
    assert!(!out.contains("continued from"), "{out}");
    assert_eq!(fx.verify().0, 0);
}

#[test]
fn a_partial_file_with_no_note_of_where_it_came_from_is_started_over() {
    let fx = Fx::new();
    fx.server.set("/a", Route::File(b"abcdefghij".to_vec()));
    fs::create_dir_all(fx.root().join("zim")).unwrap();
    fs::write(fx.root().join("zim/a.zim.library-part"), b"abc").unwrap();
    let shelves = fx.shelves(&[fx.row("a", "/a", "")]);
    let (code, out, err) = fx.fetch(&shelves, &["--only", "a", "--apply"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(fx.server.requests(), vec![("/a".to_string(), None)], "no Range: nothing vouches for the 3 bytes on disk");
    assert_eq!(fs::read(fx.zim("a")).unwrap(), b"abcdefghij");
}

#[test]
fn a_download_that_failed_its_checksum_is_never_recorded_by_add() {
    let fx = Fx::new();
    fs::create_dir_all(fx.root().join("zim")).unwrap();
    fs::write(fx.root().join("zim/a.zim.library-bad"), b"wrong bytes").unwrap();
    fs::write(fx.root().join("book.txt"), b"a book").unwrap();
    let out = Command::cargo_bin("library")
        .unwrap()
        .env_remove("LIBRARY_ROOT")
        .args(["add", ".", "--source", "local", "--basis", "cc0", "--apply", "--root"])
        .arg(fx.root())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("failed its checksum"));
    assert!(!fx.root().join("manifest.csv").exists(), "nothing was written, not even the book");
}

#[cfg(windows)]
#[test]
fn a_folder_that_leads_outside_the_library_is_not_written_into() {
    let fx = Fx::new();
    fx.server.set("/a", Route::File(b"abc".to_vec()));
    let outside = fx.dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(fx.root().join("zim")).arg(&outside).output().unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stdout));
    let shelves = fx.shelves(&[fx.row("a", "/a", "")]);
    let (code, out, err) = fx.fetch(&shelves, &["--only", "a", "--apply"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("leads outside the library folder"), "{err}");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0, "nothing landed outside");
    assert_eq!(fx.server.asked_for("/a"), 0, "and nothing was downloaded");
}

#[test]
fn a_set_aside_name_that_the_manifest_lists_is_never_removed_by_a_later_failed_download() {
    let fx = Fx::new();
    fs::create_dir_all(fx.root().join("zim")).unwrap();
    fs::write(fx.root().join("zim/a.zim.library-bad"), b"listed bytes").unwrap();
    // a manifest that lists that exact name (written by hand: `add` refuses to record such a file)
    fs::write(
        fx.root().join("manifest.csv"),
        format!("path,sha256,bytes,source,basis,note,checked,added\nzim/a.zim.library-bad,{},12,local,cc0,,2026-10-30,2026-10-30\n", "1".repeat(64)),
    )
    .unwrap();
    fx.server.set("/a", Route::File(b"abc".to_vec()));
    fx.server.set("/a.sha256", Route::File(format!("{}  a.zim\n", "0".repeat(64)).into_bytes()));
    let shelves = fx.shelves(&[fx.row("a", "/a", "/a.sha256")]);
    let (code, _, err) = fx.fetch(&shelves, &["--only", "a", "--apply"]);
    assert_eq!(code, 1, "{err}");
    assert_eq!(fs::read(fx.root().join("zim/a.zim.library-bad")).unwrap(), b"listed bytes", "the listed file is untouched");
    assert!(err.contains("left as the partial file"), "{err}");
    assert!(!fx.zim("a").exists());
}
