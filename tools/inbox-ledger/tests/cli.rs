//! The binary end to end, in a temporary data folder, with a fixed "today" and the toast test hook (no real toast, no registry).
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

struct Env {
    dir: tempfile::TempDir,
}

impl Env {
    fn new() -> Self {
        Env { dir: tempfile::tempdir().unwrap() }
    }
    fn toast_file(&self) -> std::path::PathBuf {
        self.dir.path().join("toasts.jsonl")
    }
    fn run(&self, today: &str, args: &[&str], stdin: Option<&str>) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_deadlines"));
        c.args(args)
            .env("INBOX_LEDGER_HOME", self.dir.path().join("data"))
            .env("INBOX_LEDGER_TODAY", today)
            .env("INBOX_LEDGER_TOAST_FILE", self.toast_file())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        if let Some(s) = stdin {
            child.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
        } else {
            drop(child.stdin.take());
        }
        child.wait_with_output().unwrap()
    }
    fn ok(&self, today: &str, args: &[&str], stdin: Option<&str>) -> String {
        let o = self.run(today, args, stdin);
        assert!(o.status.success(), "{args:?} failed: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        String::from_utf8(o.stdout).unwrap()
    }
    fn ledger(&self) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(self.dir.path().join("data").join("ledger.json")).unwrap()).unwrap()
    }
}

fn item<'a>(l: &'a serde_json::Value, merchant: &str) -> &'a serde_json::Value {
    l["items"].as_array().unwrap().iter().find(|i| i["merchant"] == merchant).unwrap_or_else(|| panic!("no {merchant}"))
}

const BATCH: &str = r#"[
 {"source":"gmail:a1","kind":"return","merchant":"Best Buy","what":"order BBY01","amount":"$129.99","event_date":"2026-11-07","link":"https://mail.google.com/mail/#all/a1"},
 {"source":"gmail:a2","kind":"return","merchant":"Toy Corner","event_date":"2026-11-07"},
 {"source":"gmail:a3","kind":"bill","merchant":"Phone Data","amount":14.20,"event_date":"2026-11-08","deadline":"2026-11-13","link":"https://evil.example/x"},
 {"source":"gmail:a4","kind":"payment_failed","merchant":"Site Hosting","what":"invoice 1001","event_date":"2026-11-04"},
 {"source":"gmail:a5","kind":"return","merchant":"Target","event_date":"not a date"},
 {"source":"gmail:a6","kind":"teleport","merchant":"X","event_date":"2026-11-01"}
]"#;

#[test]
fn ingest_guesses_windows_refuses_bad_rows_and_is_idempotent() {
    let e = Env::new();
    let o = e.run("2026-11-08", &["ingest", "-"], Some(BATCH));
    assert_eq!(o.status.code(), Some(3), "refused rows must show in the exit code");
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("added 4, updated 0, unchanged 0, refused 2"), "{out}");
    assert!(out.contains("row 5 refused") && out.contains("row 6 refused"), "{out}");
    assert!(out.contains("link was dropped"), "{out}");
    let l = e.ledger();
    let bb = item(&l, "Best Buy");
    assert_eq!(bb["deadline"], "2027-01-15", "Best Buy: the holiday date, later than 15 days from the order");
    assert_eq!(bb["basis"], "policy");
    assert_eq!(bb["amount_cents"], 12999);
    assert_eq!(item(&l, "Toy Corner")["deadline"], serde_json::Value::Null, "an unknown store gets no guess");
    assert_eq!(item(&l, "Phone Data")["link"], "", "a non-Gmail link is never stored");

    let again = e.run("2026-11-08", &["ingest", "-"], Some(BATCH));
    assert!(String::from_utf8_lossy(&again.stdout).contains("added 0, updated 0, unchanged 4"));
}

#[test]
fn a_guess_never_replaces_a_stated_deadline_and_done_rows_stay_done() {
    let e = Env::new();
    e.ok("2026-11-08", &["ingest", "-"], Some(r#"[{"source":"s1","kind":"return","merchant":"Amazon","event_date":"2026-11-01","deadline":"2027-01-31"}]"#));
    e.ok("2026-11-08", &["ingest", "-"], Some(r#"[{"source":"s1","kind":"return","merchant":"Amazon","event_date":"2026-11-01"}]"#));
    assert_eq!(item(&e.ledger(), "Amazon")["deadline"], "2027-01-31");
    e.ok("2026-11-08", &["done", "1"], None);
    e.ok("2026-11-08", &["ingest", "-"], Some(r#"[{"source":"s1","kind":"return","merchant":"Amazon","event_date":"2026-11-01","deadline":"2027-02-28"}]"#));
    let l = e.ledger();
    assert_eq!(item(&l, "Amazon")["status"], "done");
    assert_eq!(item(&l, "Amazon")["deadline"], "2027-01-31");
    assert!(e.run("2026-11-08", &["done", "99"], None).status.code() == Some(1), "an unknown row is an error");
}

#[test]
fn price_increases_and_charges_after_a_cancellation_are_flagged() {
    let e = Env::new();
    let rows = r#"[
     {"source":"g1","kind":"renewal","merchant":"Snack Club","what":"monthly","amount":16.95,"event_date":"2026-09-30"},
     {"source":"g2","kind":"renewal","merchant":"Snack Club","what":"monthly","amount":17.95,"event_date":"2026-10-30"},
     {"source":"g3","kind":"cancel","merchant":"Google Play","event_date":"2026-10-15"},
     {"source":"g4","kind":"renewal","merchant":"Google Play","amount":1.99,"event_date":"2026-11-01"},
     {"source":"g5","kind":"renewal","merchant":"Google Play","amount":1.99,"event_date":"2026-10-15"}
    ]"#;
    e.ok("2026-11-08", &["ingest", "-"], Some(rows));
    let due = e.ok("2026-11-08", &["due"], None);
    assert!(due.contains("up from $16.95 to $17.95"), "{due}");
    assert!(due.contains("charged after the cancellation on 2026-10-15"), "{due}");
    // A charge on the cancellation day is the last one, not a charge after it.
    let l = e.ledger();
    let same_day = l["items"].as_array().unwrap().iter().find(|i| i["source"] == "g5").unwrap();
    assert_eq!(same_day["after_cancel"], serde_json::Value::Null);
}

#[test]
fn notify_tells_once_a_day_and_only_when_set_up() {
    let e = Env::new();
    e.ok(
        "2026-11-08",
        &["ingest", "-"],
        Some(r#"[{"source":"n1","kind":"bill","merchant":"Phone Data","amount":14.20,"event_date":"2026-11-08","deadline":"2026-11-09"}]"#),
    );
    let not_set_up = e.run("2026-11-08", &["notify"], None);
    assert_eq!(not_set_up.status.code(), Some(4));
    assert!(e.ledger()["items"][0]["told_on"].is_null(), "nothing is marked as told when no toast went out");
    assert!(!Path::new(&e.toast_file()).exists());

    e.ok("2026-11-08", &["notify", "--register"], None);
    e.ok("2026-11-08", &["notify"], None);
    let toasts = std::fs::read_to_string(e.toast_file()).unwrap();
    assert_eq!(toasts.lines().count(), 1);
    assert!(toasts.contains("Phone Data") && toasts.contains("tomorrow"), "{toasts}");
    assert!(e.ok("2026-11-08", &["notify"], None).contains("Nothing to tell"));
    e.ok("2026-11-09", &["notify"], None);
    assert_eq!(std::fs::read_to_string(e.toast_file()).unwrap().lines().count(), 2, "told again the next day while still open");
}

#[test]
fn snooze_hides_until_the_day_and_digest_is_saved() {
    let e = Env::new();
    e.ok("2026-11-08", &["ingest", "-"], Some(r#"[{"source":"z1","kind":"trial","merchant":"Hulu","event_date":"2026-11-01","deadline":"2026-11-10"}]"#));
    e.ok("2026-11-08", &["snooze", "1", "2026-11-09"], None);
    assert!(e.ok("2026-11-08", &["due"], None).contains("Nothing due"));
    assert!(e.ok("2026-11-09", &["due"], None).contains("Hulu"));
    let d = e.ok("2026-11-09", &["digest"], None);
    assert!(d.contains("## Needs action now") && d.contains("tomorrow"), "{d}");
    assert!(e.dir.path().join("data").join("digest.md").exists());
}

#[test]
fn passed_dates_stop_being_urgent_except_money_still_owed() {
    let e = Env::new();
    e.ok("2026-11-08", &["notify", "--register"], None);
    let rows = r#"[
     {"source":"p1","kind":"renewal","merchant":"Snack Club","what":"monthly","amount":16.95,"event_date":"2026-09-30","deadline":"2026-10-30"},
     {"source":"p2","kind":"trial","merchant":"Hulu","event_date":"2026-10-01","deadline":"2026-11-01"},
     {"source":"p3","kind":"bill","merchant":"Phone Data","amount":14.20,"event_date":"2026-10-20","deadline":"2026-11-01"},
     {"source":"p4","kind":"return","merchant":"Best Buy","event_date":"2026-10-01"}
    ]"#;
    e.ok("2026-11-08", &["ingest", "-"], Some(rows));
    let due = e.ok("2026-11-08", &["due"], None);
    assert!(due.contains("Phone Data") && !due.contains("Snack Club") && !due.contains("Hulu") && !due.contains("Best Buy"), "{due}");
    e.ok("2026-11-08", &["notify"], None);
    let toasts = std::fs::read_to_string(e.toast_file()).unwrap();
    assert!(toasts.contains("Phone Data") && !toasts.contains("Snack Club") && !toasts.contains("more"), "{toasts}");
    let digest = e.ok("2026-11-08", &["digest"], None);
    assert!(!digest.contains("Hulu") && digest.contains("1 open, 0 kept for the record, 3 closed by themselves"), "{digest}");
    let list = |all: &[&str]| e.ok("2026-11-08", &[&["list"], all].concat(), None);
    assert!(!list(&[]).contains("Hulu"));
    assert!(list(&["--all"]).contains("trial ends 7 days ago (Sun 11-01) (closed: the date passed)"), "{}", list(&["--all"]));

    // Reopening one keeps it open, on every later day, until it is done; reopening it again after that works too.
    e.ok("2026-11-08", &["reopen", "2"], None);
    assert!(e.ok("2026-11-20", &["list"], None).contains("Hulu"));
    assert!(e.ok("2026-11-20", &["digest"], None).contains("## Date passed, reopened"));
    e.ok("2026-11-20", &["done", "2"], None);
    assert!(!e.ok("2026-11-20", &["list"], None).contains("Hulu"));
    e.ok("2026-11-20", &["reopen", "2"], None);
    assert!(e.ok("2026-11-20", &["list"], None).contains("Hulu"));
}

#[test]
fn money_owed_closes_only_when_a_later_email_settles_it() {
    let e = Env::new();
    let row = |src: &str, kind: &str, shop: &str, what: &str, day: &str, due: &str| {
        let due = if due.is_empty() { String::new() } else { format!(r#","deadline":"{due}""#) };
        format!(r#"{{"source":"{src}","kind":"{kind}","merchant":"{shop}","what":"{what}","event_date":"{day}"{due}}}"#)
    };
    let rows = [
        row("a1", "bill", "Host Co", "Video plan", "2026-10-08", "2026-10-13"),            // 1: a charge 68 days later is not about it
        row("a2", "bill", "Host Co", "Video plan", "2026-12-08", "2026-12-13"),            // 2: charged a week later
        row("a3", "payment_failed", "Host Co", "video  plan", "2026-12-13", ""),          // 3: charged two days later
        row("a4", "renewal", "Host Co", "Video plan", "2026-12-15", ""),                  // 4
        row("b1", "payment_failed", "Movers", "balance", "2026-12-06", ""),                 // 5: failed again
        row("b2", "payment_failed", "Movers", "balance", "2026-12-27", ""),                 // 6: the newest stays
        row("c1", "payment_failed", "Apple", "News", "2026-12-10", ""),                   // 7: another thing from the same store
        row("c2", "renewal", "Apple", "Storage", "2026-12-12", ""),                       // 8
        row("d1", "payment_failed", "Films", "", "2026-12-01", ""),                       // 9: no "what" to compare
        row("d2", "renewal", "Films", "", "2026-12-02", ""),                              // 10
        row("e1", "bill", "Bank", "card statement", "2026-11-19", "2026-12-15"),          // 11: a newer statement pays nothing
        row("e2", "bill", "Bank", "card statement", "2026-12-19", "2027-01-15"),          // 12
    ];
    e.ok("2026-12-28", &["ingest", "-"], Some(&format!("[{}]", rows.join(","))));
    let all = e.ok("2026-12-28", &["list", "--all"], None);
    let closed: Vec<&str> = all.lines().filter(|l| l.contains("(closed: ")).map(|l| &l[..l.find(']').unwrap() + 1]).collect();
    assert_eq!(closed, ["[2]", "[3]", "[5]"], "{all}");
    assert!(all.contains("(closed: charged on 2026-12-15)") && all.contains("(closed: it failed again on 2026-12-27)"), "{all}");
    // Before the charge was made, the bill was open.
    assert!(e.ok("2026-12-14", &["list"], None).contains("[2]"));
}

#[test]
fn text_and_links_from_email_cannot_become_markdown_links() {
    let e = Env::new();
    let rows = r#"[
     {"source":"x1","kind":"bill","merchant":"[Pay now](https://evil.example/pay)","event_date":"2026-11-08","deadline":"2026-11-09",
      "note":"click ![x](https://evil.example/i.png)","link":"https://mail.google.com/)[Pay_now](https://evil.example/pay"}
    ]"#;
    let o = e.ok("2026-11-08", &["ingest", "-"], Some(rows));
    assert!(o.contains("link was dropped"), "{o}");
    let d = e.ok("2026-11-08", &["digest"], None);
    assert!(!d.contains("](https://evil") && !d.contains("](<https://evil"), "{d}");
    assert!(d.contains(r"\[Pay now\]\(https://evil.example/pay\)"), "{d}");
    // A real Gmail link still goes through, wrapped so nothing in it can end the link early.
    e.ok("2026-11-08", &["ingest", "-"], Some(r#"[{"source":"x2","kind":"bill","merchant":"A","event_date":"2026-11-08","deadline":"2026-11-10","link":"https://mail.google.com/mail/?authuser=a@b.com#all/thread-f:1|msg-f:1"}]"#));
    assert!(e.ok("2026-11-08", &["digest"], None).contains("([email](<https://mail.google.com/mail/?authuser=a@b.com#all/thread-f:1|msg-f:1>))"));
}

#[test]
fn a_return_with_no_known_window_is_shown_and_told_once() {
    let e = Env::new();
    e.ok("2026-11-08", &["notify", "--register"], None);
    e.ok("2026-11-08", &["ingest", "-"], Some(r#"[{"source":"u1","kind":"return","merchant":"Toy Corner","what":"plush","event_date":"2026-11-07"}]"#));
    assert!(e.ok("2026-11-08", &["due"], None).contains("Toy Corner"));
    e.ok("2026-11-08", &["notify"], None);
    assert!(e.ok("2026-11-09", &["notify"], None).contains("Nothing to tell"), "told once, not every day");
    assert_eq!(std::fs::read_to_string(e.toast_file()).unwrap().lines().count(), 1);
}

#[test]
fn a_cancellation_flags_only_the_product_it_names_and_not_when_dismissed() {
    let e = Env::new();
    let rows = r#"[
     {"source":"c1","kind":"cancel","merchant":"Google Play","what":"Language App","event_date":"2026-10-15"},
     {"source":"c2","kind":"renewal","merchant":"Google Play","what":"Cloud Storage 100 GB","amount":1.99,"event_date":"2026-11-01"},
     {"source":"c3","kind":"renewal","merchant":"Google Play","what":"Language App","amount":12.99,"event_date":"2026-11-01"}
    ]"#;
    e.ok("2026-11-08", &["ingest", "-"], Some(rows));
    let due = e.ok("2026-11-08", &["due"], None);
    assert!(due.contains("Language App) $12.99") && due.contains("charged after the cancellation"), "{due}");
    assert!(!due.contains("Cloud Storage 100 GB) $1.99: renewal no date — charged"), "{due}");
    let l = e.ledger();
    let one = l["items"].as_array().unwrap().iter().find(|i| i["source"] == "c2").unwrap();
    assert!(one["after_cancel"].is_null());
    e.ok("2026-11-08", &["dismiss", "1"], None);
    e.ok(
        "2026-11-08",
        &["ingest", "-"],
        Some(r#"[{"source":"c4","kind":"renewal","merchant":"Google Play","what":"Language App","amount":12.99,"event_date":"2026-12-01"}]"#),
    );
    let l = e.ledger();
    let later = l["items"].as_array().unwrap().iter().find(|i| i["source"] == "c4").unwrap();
    assert!(later["after_cancel"].is_null(), "a dismissed cancellation flags nothing");
}

#[test]
fn unnamed_or_free_charges_are_never_price_compared() {
    let e = Env::new();
    let rows = r#"[
     {"source":"q1","kind":"renewal","merchant":"Google Play","amount":1.99,"event_date":"2026-10-01"},
     {"source":"q2","kind":"renewal","merchant":"Google Play","amount":9.99,"event_date":"2026-10-02"},
     {"source":"q3","kind":"renewal","merchant":"Hulu","what":"basic","amount":0,"event_date":"2026-10-01"},
     {"source":"q4","kind":"renewal","merchant":"Hulu","what":"basic","amount":9.99,"event_date":"2026-11-01"}
    ]"#;
    e.ok("2026-11-08", &["ingest", "-"], Some(rows));
    assert!(!e.ok("2026-11-08", &["list"], None).contains("up from"));
}

#[test]
fn snooze_past_the_deadline_needs_a_flag_and_twins_are_warned() {
    let e = Env::new();
    let o = e.ok(
        "2026-11-08",
        &["ingest", "-"],
        Some(
            r#"[
      {"source":"order:bestbuy:1","kind":"return","merchant":"Best Buy","what":"monitor","event_date":"2026-11-07"},
      {"source":"gmail:zzz","kind":"return","merchant":"Best Buy","what":"monitor","event_date":"2026-11-07"}]"#,
        ),
    );
    assert!(o.contains("looks like row [1]"), "{o}");
    assert_eq!(e.run("2026-11-08", &["snooze", "1", "2027-02-01"], None).status.code(), Some(1));
    e.ok("2026-11-08", &["snooze", "1", "2027-02-01", "--past-deadline"], None);
    e.ok("2026-11-08", &["snooze", "2", "2026-11-20"], None);
}

#[test]
fn holiday_returns_use_the_later_date_and_exceptions_use_their_own() {
    let e = Env::new();
    let rows = r#"[
      {"source":"h1","kind":"return","merchant":"Best Buy","what":"monitor","event_date":"2026-11-30","note":"order 1"},
      {"source":"h2","kind":"return","merchant":"Amazon","what":"Apple AirPods","event_date":"2026-12-20"},
      {"source":"h3","kind":"return","merchant":"Walmart","what":"iPhone","event_date":"2026-12-20"},
      {"source":"h4","kind":"return","merchant":"Target","what":"ornaments","event_date":"2026-11-10"},
      {"source":"h5","kind":"return","merchant":"Best Buy Outlet","what":"tv","event_date":"2026-10-20"},
      {"source":"h6","kind":"return","merchant":"Amazon Fresh","what":"lamp","event_date":"2026-11-30","deadline":"2026-12-10"}]"#;
    e.ok("2026-12-26", &["ingest", "-"], Some(rows));
    let l = e.ledger();
    let due = |s: &str| l["items"].as_array().unwrap().iter().find(|i| i["source"] == s).unwrap()["deadline"].as_str().unwrap().to_string();
    assert_eq!(due("h1"), "2027-01-15");
    assert_eq!(due("h2"), "2027-01-15");
    assert_eq!(due("h3"), "2027-01-03", "phones: 14 days, not the 30-day window");
    assert_eq!(due("h4"), "2026-12-10", "decor keeps the usual window");
    assert_eq!(due("h5"), "2026-11-04", "bought before the holiday dates");
    assert_eq!(due("h6"), "2026-12-10", "a stated date wins");
    let list = e.ok("2026-12-26", &["list"], None);
    assert!(list.contains("in 20 days (Fri 01-15), guessed"), "{list}");
}

#[test]
fn a_users_own_longer_window_beats_the_holiday_date() {
    let e = Env::new();
    e.ok("2026-12-26", &["ingest", "-"], Some("[]"));
    std::fs::write(e.dir.path().join("data").join("policies.json"), r#"[{"merchant":"Best Buy","days":60}]"#).unwrap();
    e.ok("2026-12-26", &["ingest", "-"], Some(r#"[{"source":"u","kind":"return","merchant":"Best Buy","what":"tv","event_date":"2026-12-20"}]"#));
    assert_eq!(e.ledger()["items"][0]["deadline"], "2027-02-18");
}

#[test]
fn rows_guessed_before_the_holiday_dates_are_corrected_on_the_next_scan() {
    let e = Env::new();
    e.ok(
        "2026-12-26",
        &["ingest", "-"],
        Some(r#"[{"source":"o","kind":"return","merchant":"Amazon","what":"desk lamp","event_date":"2026-11-27","note":"order 7"}]"#),
    );
    let path = e.dir.path().join("data").join("ledger.json");
    let mut l = e.ledger();
    l["items"][0]["deadline"] = "2026-12-27".into();
    l["items"][0]["note"] = "order 7; usual 30-day window (most items; some sellers differ)".into();
    std::fs::write(&path, l.to_string()).unwrap();
    assert!(e.ok("2026-12-26", &["ingest", "-"], Some("[]")).contains("updated 1"));
    let l = e.ledger();
    assert_eq!(l["items"][0]["deadline"], "2027-01-31");
    assert_eq!(l["items"][0]["note"], "order 7; usual holiday return date (not for Apple products)");
    assert!(e.ok("2026-12-26", &["ingest", "-"], Some("[]")).contains("updated 0"));
}

#[test]
fn an_unreadable_ledger_is_never_overwritten() {
    let e = Env::new();
    let data = e.dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("ledger.json"), "garbage").unwrap();
    let o = e.run("2026-11-08", &["ingest", "-"], Some("[]"));
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(std::fs::read_to_string(data.join("ledger.json")).unwrap(), "garbage");
}

#[test]
fn today_is_the_three_soonest_without_amounts() {
    let e = Env::new();
    assert_eq!(e.ok("2026-11-08", &["today", "--json"], None).trim(), "[]");
    let rows = r#"[
     {"source":"t1","kind":"bill","merchant":"Water","amount":31.40,"event_date":"2026-11-01","deadline":"2026-11-14"},
     {"source":"t2","kind":"return","merchant":"Lamp Shop","what":"order 7","amount":20,"event_date":"2026-11-01","deadline":"2026-11-09","link":"https://mail.google.com/mail/#all/t2"},
     {"source":"t3","kind":"trial","merchant":"Hulu","event_date":"2026-11-01","deadline":"2026-11-12"},
     {"source":"t4","kind":"payment_failed","merchant":"Gym","amount":25,"event_date":"2026-11-07"},
     {"source":"t5","kind":"bill","merchant":"Later","amount":5,"event_date":"2026-11-01","deadline":"2026-11-30"},
     {"source":"t6","kind":"bill","merchant":"Long ago","amount":5,"event_date":"2026-09-01","deadline":"2026-09-20"},
     {"source":"t7","kind":"payment_failed","merchant":"Older","amount":5,"event_date":"2026-09-01"}
    ]"#;
    e.ok("2026-11-08", &["ingest", "-"], Some(rows));
    let out = e.ok("2026-11-08", &["today", "--json"], None);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let texts: Vec<_> = v.as_array().unwrap().iter().map(|r| r["text"].as_str().unwrap()).collect();
    assert_eq!(texts, ["Gym: payment failed", "Lamp Shop: return order 7", "Hulu: trial ends", "Water: bill due"], "a program gets the whole week");
    assert!(!e.ok("2026-11-08", &["today"], None).contains("Water"), "a person gets three");
    assert_eq!(v[0]["due"], "2026-11-07", "with no deadline, the day it happened");
    assert_eq!((&v[1]["due"], &v[1]["open"]), (&"2026-11-09".into(), &"https://mail.google.com/mail/#all/t2".into()));
    assert!(!out.contains('$') && !out.contains("25"), "{out}");
    e.ok("2026-11-08", &["done", "2"], None);
    assert!(e.ok("2026-11-08", &["today"], None).contains("Water: bill due, in 6 days"));
}
