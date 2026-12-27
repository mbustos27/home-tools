//! What a person sees: run the real binary against a temp copy of a CLAUDE.md.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

static N: AtomicU32 = AtomicU32::new(0);

struct Tmp {
    dir: PathBuf,
}

impl Tmp {
    fn new(content: Option<&str>) -> Tmp {
        let dir = std::env::temp_dir().join(format!("broadcast-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let t = Tmp { dir };
        if let Some(c) = content {
            std::fs::write(t.file(), c).unwrap();
        }
        t
    }
    fn file(&self) -> PathBuf {
        self.dir.join("CLAUDE.md")
    }
    fn read(&self) -> String {
        std::fs::read_to_string(self.file()).unwrap()
    }
    /// Runs with the file given by BROADCAST_FILE and a fixed today, stdin closed so nothing can wait for input.
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_broadcast"))
            .args(args)
            .env("BROADCAST_FILE", self.file())
            .env("BROADCAST_TODAY", "2026-12-16")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}
fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

const MINE: &str = "# My rules\r\n\r\n- Use US English.\r\n";

#[test]
fn first_add_appends_block_keeps_own_text_and_makes_backup() {
    let t = Tmp::new(Some(MINE));
    let o = t.run(&["add", "Freeze", "releases", "this", "week", "--until", "12/20/2026"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(out(&o).contains("Added n1 to"));
    let f = t.read();
    assert!(f.starts_with(MINE));
    assert!(f.contains("- [n1 · Dec 16, 2026 · until Dec 20, 2026] Freeze releases this week\r\n"));
    assert_eq!(std::fs::read_to_string(t.dir.join("CLAUDE.md.broadcast-backup")).unwrap(), MINE);
    let l = out(&t.run(&[]));
    assert!(l.starts_with("1 note live in"), "{l}");
    assert!(l.contains("n1   Dec 16, 2026  Freeze releases this week  (until Dec 20, 2026)"), "{l}");
}

#[test]
fn missing_file_is_created_with_just_the_block() {
    let t = Tmp::new(None);
    assert!(out(&t.run(&["where"])).contains("does not exist yet"));
    assert!(t.run(&["add", "hello"]).status.success());
    assert!(t.read().starts_with("<!-- broadcast:start"));
    assert!(!t.dir.join("CLAUDE.md.broadcast-backup").exists());
}

#[test]
fn flags_work_before_or_after_the_text_and_file_before_or_after_the_command() {
    for args in [["add", "--until", "2026-12-31", "a note"], ["add", "a note", "--until", "2026-12-31"]] {
        let t = Tmp::new(Some(MINE));
        assert!(t.run(&args).status.success());
        assert!(t.read().contains("until Dec 31, 2026] a note"));
    }
    let t = Tmp::new(Some(MINE));
    let other = t.dir.join("other.md");
    let p = other.to_str().unwrap();
    assert!(t.run(&["--file", p, "add", "x"]).status.success());
    assert!(t.run(&["add", "y", "--file", p]).status.success());
    assert!(std::fs::read_to_string(&other).unwrap().contains("[n2 · Dec 16, 2026] y"));
    assert_eq!(t.read(), MINE, "the default file was touched");
}

#[test]
fn edit_text_and_until_in_either_order_then_clear_until() {
    let t = Tmp::new(Some(MINE));
    t.run(&["add", "old text"]);
    assert!(t.run(&["edit", "--until", "Dec 31, 2026", "n1", "new", "text"]).status.success());
    assert!(t.read().contains("- [n1 · Dec 16, 2026 · until Dec 31, 2026] new text"));
    assert!(t.run(&["edit", "1", "--no-until"]).status.success());
    assert!(t.read().contains("- [n1 · Dec 16, 2026] new text"));
    let o = t.run(&["edit", "n1"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("nothing to change"));
}

#[test]
fn dry_run_shows_diff_and_writes_nothing() {
    let t = Tmp::new(Some(MINE));
    let o = t.run(&["add", "--dry-run", "try me"]);
    assert!(o.status.success());
    assert!(out(&o).contains("dry run, nothing written"));
    assert!(out(&o).contains("+ - [n1 · Dec 16, 2026] try me"));
    assert_eq!(t.read(), MINE);
}

#[test]
fn remove_by_id_and_expired_and_unknown_id() {
    let t = Tmp::new(Some(MINE));
    std::fs::write(
        t.file(),
        format!(
            "{MINE}\r\n<!-- broadcast:start -->\r\n- [n1 · Dec 1, 2026 · until Dec 2, 2026] gone\r\n- [n2 · Dec 1, 2026] stays\r\n<!-- broadcast:end -->\r\n"
        ),
    )
    .unwrap();
    let l = out(&t.run(&["list"]));
    assert!(l.contains("1 note live") && l.contains("1 expired") && l.contains("(expired Dec 2, 2026)"), "{l}");
    assert!(!out(&t.run(&["paste"])).contains("gone"));
    let o = t.run(&["remove", "--expired"]);
    assert!(out(&o).contains("Removed n1"), "{}", err(&o));
    let o = t.run(&["remove", "n9"]);
    assert_eq!(o.status.code(), Some(3));
    assert!(err(&o).contains("no note n9"));
    assert!(t.run(&["rm", "n2"]).status.success());
    assert!(t.read().contains("(No notes.)"));
    assert!(t.read().starts_with(MINE));
    assert!(out(&t.run(&[])).contains("No notes. Add one"));
}

#[test]
fn damaged_block_is_refused_and_file_left_alone() {
    let broken = format!("{MINE}<!-- broadcast:start -->\r\n- [n1 · Dec 1, 2026] x\r\n");
    let t = Tmp::new(Some(&broken));
    let o = t.run(&["add", "y"]);
    assert_eq!(o.status.code(), Some(6));
    assert!(err(&o).contains("start marker has no end marker"));
    assert_eq!(t.read(), broken);
    let hand = format!("{MINE}<!-- broadcast:start -->\r\nmy own line\r\n<!-- broadcast:end -->\r\n");
    let t = Tmp::new(Some(&hand));
    let o = t.run(&["list"]);
    assert_eq!(o.status.code(), Some(6));
    assert!(err(&o).contains("\"my own line\""));
}

#[test]
fn bad_input_is_explained() {
    let t = Tmp::new(Some(MINE));
    let o = t.run(&["add", "x", "--until", "tomorrow"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("is not a date"));
    let o = t.run(&["add", "x", "--until", "2026-01-01"]);
    assert!(err(&o).contains("in the past"));
    let o = t.run(&["add", "   "]);
    assert!(err(&o).contains("the note is empty"));
    let o = t.run(&["edit", "abc", "x"]);
    assert!(err(&o).contains("is not a note id"));
    assert_eq!(t.read(), MINE);
}

#[test]
fn paste_prints_plain_text_without_markers() {
    let t = Tmp::new(Some(MINE));
    t.run(&["add", "one"]);
    let p = out(&t.run(&["paste"]));
    assert!(p.starts_with("## Notes for every project\n"));
    assert!(p.contains("- [n1 · Dec 16, 2026] one\n"));
    assert!(!p.contains("<!--"));
}

#[test]
fn help_and_version_exit() {
    let t = Tmp::new(None);
    for a in ["--help", "--version", "help"] {
        assert!(t.run(&[a]).status.success(), "{a}");
    }
    assert_eq!(t.run(&["nonsense"]).status.code(), Some(2));
}

// ---- The hub registry: --to <project> and status ----

/// A Dev folder with hub\hub.toml, two folders of project "tx" (one with its own CRLF text), a worktree of the
/// first, a folder of another project, and the user-level file beside them.
struct Dev {
    t: Tmp,
}

impl Dev {
    fn new() -> Dev {
        let t = Tmp::new(Some(MINE));
        let root = &t.dir;
        for f in ["hub", "alpha", "beta", "alpha-wt/feature", "other"] {
            std::fs::create_dir_all(root.join(f)).unwrap();
        }
        std::fs::write(root.join("alpha-wt/feature/.git"), "gitdir: elsewhere\n").unwrap();
        std::fs::write(root.join("alpha-wt/feature/CLAUDE.md"), "worktree copy\n").unwrap();
        std::fs::write(root.join("alpha/CLAUDE.md"), "# Alpha rules\r\n\r\nKeep tests green.\r\n").unwrap();
        std::fs::write(root.join("alpha/HANDOFF-2026-12.md"), "x").unwrap();
        std::fs::write(
            root.join("hub/hub.toml"),
            "model = \"claude-sonnet-5-5\"\n[project.tx]\nclaude_ai = \"Local Office\"\nfolders = [\"alpha\", \"beta\"]\n\n[project.other]\nclaude_ai = \"Other\"\nfolders = [\"other\"]\n",
        )
        .unwrap();
        Dev { t }
    }
    fn path(&self, rel: &str) -> PathBuf {
        self.t.dir.join(rel)
    }
    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path(rel)).unwrap()
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_broadcast"))
            .args(args)
            .env("BROADCAST_FILE", self.t.file())
            .env("BROADCAST_HUB", self.path("hub/hub.toml"))
            .env("BROADCAST_TODAY", "2026-12-16")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}

#[test]
fn add_to_a_project_writes_every_folder_with_one_id_and_leaves_the_rest_alone() {
    let d = Dev::new();
    assert!(d.run(&["add", "--to", "tx", "first"]).status.success());
    let o = d.run(&["add", "Freeze", "intake", "--to", "Local Office", "--until", "12/20/2026"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(out(&o).contains("Added n2 to tx (Local Office): 2 of 2 folders."), "{}", out(&o));
    let a = d.read("alpha/CLAUDE.md");
    assert!(a.starts_with("# Alpha rules\r\n\r\nKeep tests green.\r\n\r\n<!-- broadcast:start"), "{a}");
    assert!(a.contains("## Notes for the Local Office project\r\n"));
    assert!(a.contains("- [n2 · Dec 16, 2026 · until Dec 20, 2026] Freeze intake\r\n"));
    assert!(!a.replace("\r\n", "").contains('\n'), "mixed line endings");
    assert_eq!(d.read("alpha/CLAUDE.md.broadcast-backup").matches("[n1").count(), 1, "backup holds the file before the second add");
    let b = d.read("beta/CLAUDE.md");
    assert!(b.starts_with("<!-- broadcast:start") && b.contains("- [n2 · Dec 16, 2026 · until Dec 20, 2026] Freeze intake\n"));
    assert_eq!(d.read("alpha-wt/feature/CLAUDE.md"), "worktree copy\n", "worktrees are never written");
    assert!(!d.path("other/CLAUDE.md").exists(), "another project's folder was written");
    assert_eq!(d.t.read(), MINE, "the user-level file was written");
    // The same id is edited and removed in both folders.
    assert!(d.run(&["edit", "n2", "Freeze", "all", "intake", "--to", "tx"]).status.success());
    assert!(d.read("beta/CLAUDE.md").contains("] Freeze all intake"));
    assert!(d.read("alpha/CLAUDE.md").contains("] Freeze all intake"));
    assert!(d.run(&["rm", "n1", "--to", "tx"]).status.success());
    assert!(!d.read("alpha/CLAUDE.md").contains("] first") && !d.read("beta/CLAUDE.md").contains("] first"));
    let o = d.run(&["rm", "n9", "--to", "tx"]);
    assert_eq!(o.status.code(), Some(3), "{}", err(&o));
}

#[test]
fn paste_to_a_project_gives_global_then_project_notes_without_expired_ones() {
    let d = Dev::new();
    std::fs::write(
        d.t.file(),
        format!("{MINE}\r\n<!-- broadcast:start -->\r\n- [n1 · Dec 1, 2026 · until Dec 2, 2026] old global\r\n- [n2 · Dec 1, 2026] live global\r\n<!-- broadcast:end -->\r\n"),
    )
    .unwrap();
    let block = "<!-- broadcast:start -->\n- [n1 · Dec 1, 2026 · until Dec 3, 2026] old project\n- [n2 · Dec 1, 2026] live project\n<!-- broadcast:end -->\n";
    std::fs::write(d.path("beta/CLAUDE.md"), block).unwrap();
    let o = d.run(&["paste", "--to", "tx"]);
    assert!(o.status.success(), "{}", err(&o));
    let p = out(&o);
    assert!(p.starts_with("## Notes for every project\n"), "{p}");
    let (global, project) = p.split_once("## Notes for the Local Office project\n").expect("project section");
    assert!(global.contains("] live global") && project.contains("] live project"), "{p}");
    assert!(!p.contains("old global") && !p.contains("old project"), "an expired note was pasted: {p}");
    assert!(!p.contains("<!--"));
    let l = out(&d.run(&["list", "--to", "tx"]));
    assert!(l.contains("(expired Dec 3, 2026)") && l.contains("out of step, missing n1, n2"), "{l}");
}

#[test]
fn a_damaged_block_in_one_folder_stops_only_that_folders_write() {
    let d = Dev::new();
    let broken = "# Beta\n<!-- broadcast:start -->\n- [n1 · Dec 1, 2026] x\n";
    std::fs::write(d.path("beta/CLAUDE.md"), broken).unwrap();
    let o = d.run(&["add", "still goes to alpha", "--to", "tx"]);
    assert_eq!(o.status.code(), Some(6));
    assert!(out(&o).contains("1 of 2 folders"), "{}", out(&o));
    assert!(err(&o).contains("skipped beta: the notes block in the file is damaged: the start marker has no end marker"), "{}", err(&o));
    assert!(d.read("alpha/CLAUDE.md").contains("] still goes to alpha"));
    assert_eq!(d.read("beta/CLAUDE.md"), broken);
    assert!(!d.path("beta/CLAUDE.md.broadcast-backup").exists());
    // A folder that does not exist is skipped the same way, and nothing is created for it.
    std::fs::write(d.path("hub/hub.toml"), "[project.tx]\nclaude_ai = \"T\"\nfolders = [\"alpha\", \"gone\"]\n").unwrap();
    let o = d.run(&["add", "y", "--to", "tx"]);
    assert_eq!(o.status.code(), Some(6));
    assert!(err(&o).contains("skipped gone: the folder does not exist"));
    assert!(!d.path("gone").exists());
}

#[test]
fn unknown_project_or_registry_is_explained_and_nothing_is_written() {
    let d = Dev::new();
    let o = d.run(&["add", "x", "--to", "nope"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("no project \"nope\"") && err(&o).contains("Projects: other, tx"), "{}", err(&o));
    let o = d.run(&["add", "x", "--to", "tx", "--hub", d.path("missing.toml").to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(6));
    assert!(err(&o).contains("cannot read the hub registry"));
    assert!(!d.path("alpha/CLAUDE.md").exists() || !d.read("alpha/CLAUDE.md").contains("broadcast:start"));
}

#[test]
fn status_has_one_row_per_repo_including_worktrees_and_changes_nothing() {
    let d = Dev::new();
    d.run(&["add", "n", "--to", "tx"]);
    let before = (d.read("alpha/CLAUDE.md"), d.read("beta/CLAUDE.md"));
    let o = d.run(&["status"]);
    assert!(o.status.success(), "{}", err(&o));
    let s = out(&o);
    assert!(s.contains("Project sessions (builders, reviewers) run on: claude-sonnet-5-5"), "{s}");
    let row = |name: &str| s.lines().find(|l| l.split_whitespace().nth(1) == Some(name)).unwrap_or_else(|| panic!("no row {name}: {s}")).to_string();
    let alpha = row("alpha");
    assert!(alpha.starts_with("tx") && alpha.contains("(no git)") && alpha.contains("HANDOFF-2026-12.md") && alpha.trim_end().ends_with('1'), "{alpha}");
    let wt = s.lines().find(|l| l.contains("(worktree)")).expect("worktree row");
    assert!(wt.contains("feature") && wt.trim_end().ends_with('-'), "{wt}");
    assert!(row("other").starts_with("other"));
    assert_eq!((d.read("alpha/CLAUDE.md"), d.read("beta/CLAUDE.md")), before);
    let only = out(&d.run(&["status", "--to", "other"]));
    assert!(only.contains("other") && !only.contains("alpha"), "{only}");
}

#[test]
fn status_reads_branch_uncommitted_count_and_last_commit_from_git() {
    let d = Dev::new();
    let repo = d.path("other");
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_DATE", "2026-12-01T10:00:00")
            .output()
    };
    if git(&["init", "-q", "-b", "main"]).map(|o| !o.status.success()).unwrap_or(true) {
        eprintln!("git is not available; skipping");
        return;
    }
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    git(&["add", "a.txt"]).unwrap();
    assert!(git(&["commit", "-q", "-m", "one"]).unwrap().status.success());
    std::fs::write(repo.join("b.txt"), "b").unwrap();
    std::fs::write(repo.join("a.txt"), "changed").unwrap();
    let s = out(&d.run(&["status", "--to", "other"]));
    let row: Vec<&str> = s.lines().last().unwrap().split_whitespace().collect();
    assert_eq!(row[..5], ["other", "other", "main", "2", "2026-12-01"], "{s}");
    // The newest edit is the files' own date (real time, so only its shape is fixed); the last commit's subject follows.
    assert!(row[5].len() == 10 && row[5].starts_with("20") && row[5].matches('-').count() == 2, "{s}");
    assert_eq!(row[6], "one", "{s}");
    assert!(s.contains("NEWEST EDIT") && s.contains("LAST WORK"), "{s}");
    // A clean repo has no newest edit, and a long subject is cut to one short line.
    git(&["add", "-A"]).unwrap();
    let long = "A very long commit subject that goes on and on past any sensible width for a table";
    assert!(git(&["commit", "-q", "-m", long]).unwrap().status.success());
    let s = out(&d.run(&["status", "--to", "other"]));
    let line = s.lines().last().unwrap();
    assert!(line.contains("A very long commit subject that goes on and o...") && !line.contains("sensible"), "{s}");
    let row: Vec<&str> = line.split_whitespace().collect();
    assert_eq!(row[..6], ["other", "other", "main", "0", "2026-12-01", "A"], "{s}");
}

#[test]
fn a_tracked_claude_md_is_never_written_the_note_goes_to_an_ignored_local_file() {
    let d = Dev::new();
    let repo = d.path("alpha");
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
    };
    if git(&["init", "-q", "-b", "main"]).map(|o| !o.status.success()).unwrap_or(true) {
        eprintln!("git is not available; skipping");
        return;
    }
    git(&["add", "CLAUDE.md"]).unwrap();
    assert!(git(&["commit", "-q", "-m", "rules"]).unwrap().status.success());
    let committed = d.read("alpha/CLAUDE.md");
    let o = d.run(&["add", "private", "to", "me", "--to", "tx"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(d.read("alpha/CLAUDE.md"), committed, "a committed file was edited");
    assert!(d.read("alpha/CLAUDE.local.md").contains("] private to me"));
    assert!(d.read("beta/CLAUDE.md").contains("] private to me"), "an untracked folder keeps using CLAUDE.md");
    let st = String::from_utf8_lossy(&git(&["status", "--porcelain"]).unwrap().stdout).into_owned();
    assert!(!st.contains("CLAUDE"), "git sees the local file or its backup: {st}");
    // A second change keeps working, and `where` names the file that is really used.
    assert!(d.run(&["add", "again", "--to", "tx"]).status.success());
    assert!(d.read("alpha/CLAUDE.local.md").contains("] again"));
    assert!(out(&d.run(&["where", "--to", "tx"])).contains("CLAUDE.local.md  has the notes block"));
}

/// Asks a running `broadcast ui` for one address over a plain socket; returns the whole answer text.
fn http_get(port: u16, path: &str, host: &str, marker: bool) -> Option<String> {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).ok()?;
    s.set_read_timeout(Some(std::time::Duration::from_secs(10))).ok()?;
    let extra = if marker { "X-Broadcast: 1\r\n" } else { "" };
    write!(s, "GET {path} HTTP/1.1\r\nHost: {host}\r\n{extra}Connection: close\r\n\r\n").ok()?;
    let mut out = String::new();
    s.read_to_string(&mut out).ok()?;
    Some(out)
}

#[test]
fn ui_serves_the_status_rows_read_only_on_this_machine_and_changes_nothing() {
    let d = Dev::new();
    d.run(&["add", "n", "--to", "tx"]);
    let before = (d.read("alpha/CLAUDE.md"), d.read("beta/CLAUDE.md"), d.read("CLAUDE.md"));
    // Put together here so this file holds no key-shaped text.
    let planted = format!("ghp_{}", "aB3dE5fG7h".repeat(4).split_at(36).0);
    std::fs::write(d.path("alpha/planted.txt"), format!("token {planted}\n")).unwrap();
    std::fs::create_dir_all(d.path("ledger")).unwrap();
    std::fs::write(d.path("ledger/a.json"), r#"{"version":2,"session_id":"s","project":"night run","updated":"2026-12-01T02:00:00-08:00"}"#).unwrap();
    std::fs::write(d.path("ledger/broken.json"), "{").unwrap();
    let port = {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        l.local_addr().unwrap().port()
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_broadcast"))
        .args(["ui", "--no-open", "--port", &port.to_string()])
        .env("BROADCAST_FILE", d.t.file())
        .env("BROADCAST_HUB", d.path("hub/hub.toml"))
        .env("BROADCAST_TODAY", "2026-12-16")
        .env("BROADCAST_WORK_LEDGER", d.path("ledger"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let host = format!("127.0.0.1:{port}");
    let mut up = false;
    for _ in 0..50 {
        if http_get(port, "/", &host, false).is_some_and(|r| r.starts_with("HTTP/1.1 200")) {
            up = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let result = std::panic::catch_unwind(|| {
        assert!(up, "the window never answered");
        let page = http_get(port, "/", &host, false).unwrap();
        assert!(page.contains("Content-Security-Policy") && page.contains("<title>broadcast status</title>"), "{page}");
        let api = http_get(port, "/api/status", &host, true).unwrap();
        assert!(api.starts_with("HTTP/1.1 200"), "{api}");
        let body = api.split("\r\n\r\n").nth(1).unwrap();
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(v["today"], "2026-12-16");
        assert_eq!(v["model"], "claude-sonnet-5-5");
        assert_eq!(v["notes"].as_array().unwrap().len(), 0, "{v}");
        let tx = v["projects"].as_array().unwrap().iter().find(|p| p["key"] == "tx").unwrap();
        assert_eq!(tx["name"], "Local Office");
        let alpha = tx["folders"].as_array().unwrap().iter().find(|f| f["name"] == "alpha").unwrap();
        assert_eq!(alpha["handoffs"][0], "HANDOFF-2026-12.md");
        assert_eq!(alpha["notes"], 1);
        assert!(tx["folders"].as_array().unwrap().iter().any(|f| f["worktree"] == true));
        // A release check of one listed folder finds the planted key and never shows it whole; other folders are refused.
        let json = |path: &str| -> serde_json::Value {
            let r = http_get(port, path, &host, true).unwrap();
            serde_json::from_str(r.split("\r\n\r\n").nth(1).unwrap()).unwrap()
        };
        let v = json("/api/check?folder=alpha");
        assert!(v["findings"].as_array().unwrap().iter().any(|f| f["path"] == "planted.txt" && f["severity"] == "high"), "{v}");
        assert!(!v.to_string().contains(&planted), "{v}");
        assert!(json("/api/check?folder=..%2F")["error"].is_string());
        let w = json("/api/watchdog");
        assert_eq!(w["sessions"].as_array().unwrap().len(), 2, "{w}");
        assert_eq!((w["sessions"][0]["project"].as_str(), w["sessions"][1]["file"].as_str()), (Some("night run"), Some("broken.json")), "{w}");
        // Only requests addressed to this machine, and only from the page's own script, get data.
        assert!(http_get(port, "/api/status", &host, false).unwrap().starts_with("HTTP/1.1 403"));
        assert!(http_get(port, "/api/status", "evil.example", true).unwrap().starts_with("HTTP/1.1 403"));
    });
    let _ = child.kill();
    let _ = child.wait();
    result.unwrap();
    assert_eq!((d.read("alpha/CLAUDE.md"), d.read("beta/CLAUDE.md"), d.read("CLAUDE.md")), before);
}

/// Someone new has no registry file yet; the window opens anyway and says where the file goes.
#[test]
fn the_window_opens_before_there_is_a_registry() {
    let t = Tmp::new(None);
    let port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    let mut child = Command::new(env!("CARGO_BIN_EXE_broadcast"))
        .args(["ui", "--no-open", "--port", &port.to_string()])
        .env("BROADCAST_FILE", t.file())
        .env("BROADCAST_HUB", t.dir.join("none.toml"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let host = format!("127.0.0.1:{port}");
    let mut got = None;
    for _ in 0..50 {
        got = http_get(port, "/api/status", &host, true).filter(|r| r.starts_with("HTTP/1.1 200"));
        if got.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    let got = got.expect("the window never answered");
    assert!(got.contains("\"projects\":[]") && got.contains("none.toml"), "{got}");
}
