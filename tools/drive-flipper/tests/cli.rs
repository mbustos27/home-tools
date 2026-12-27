//! The program end to end, on commands that never touch a disk: import SMART, certify, verify, catch an edit, seed the protect list, and refuse a wipe
//! that cannot identify its drive.
use std::path::Path;
use std::process::{Command, Output};

fn run(home: &Path, args: &[&str], extra_env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_drive-flipper"));
    c.args(args).env("DRIVE_FLIPPER_HOME", home).env("DRIVE_FLIPPER_SMARTCTL", home.join("no-smartctl-here.exe"));
    for (k, v) in extra_env {
        c.env(k, v);
    }
    c.output().unwrap()
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn fixture(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn import_certify_verify_and_catch_an_edit() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    let o = run(h, &["smart", "--from-json", &fixture("hdd-old-clean.json")], &[]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("grade if certified now: B"));

    let o = run(h, &["certify", "--serial", "WD-WCC6TEST0002"], &[]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("Grade B"));
    let dir = h.join("drives").join("WD-WCC6TEST0002");
    for f in ["certificate.json", "certificate.sha256", "certificate.html"] {
        assert!(dir.join(f).is_file(), "{f}");
    }

    let o = run(h, &["verify", dir.to_str().unwrap()], &[]);
    assert!(o.status.success() && text(&o).contains("OK"), "{}", text(&o));

    let card = dir.join("certificate.html");
    let original = std::fs::read_to_string(&card).unwrap();
    std::fs::write(&card, original.replace("<b>B</b>", "<b>A</b>")).unwrap();
    let o = run(h, &["verify", dir.to_str().unwrap()], &[]);
    assert!(!o.status.success() && text(&o).contains("DIFFERENT"), "an edited card must fail even with the right hash: {}", text(&o));
    std::fs::write(&card, original).unwrap();

    let json = dir.join("certificate.json");
    let edited = std::fs::read_to_string(&json).unwrap().replace("\"letter\": \"B\"", "\"letter\": \"A\"");
    std::fs::write(&json, edited).unwrap();
    let o = run(h, &["verify", json.to_str().unwrap()], &[]);
    assert!(!o.status.success() && text(&o).contains("MISMATCH"), "an edited certificate must fail: {}", text(&o));
}

#[test]
fn certify_without_records_says_what_to_run() {
    let home = tempfile::tempdir().unwrap();
    let o = run(home.path(), &["certify", "--serial", "NOPE"], &[]);
    assert!(!o.status.success());
    assert!(text(&o).contains("drive-flipper smart --serial NOPE"));
}

#[test]
fn protect_seed_previews_then_writes_and_never_removes() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    let devices = h.join("DEVICES.md");
    std::fs::write(&devices, "| Name | Drive | Serial | Verdict |\n|---|---|---|---|\n| Boot | Samsung SSD 850 EVO 500GB | S62TEST0000001D | ok |\n| x | Example SSD 1TB |  | Failing |\n").unwrap();
    let env = [("DRIVE_FLIPPER_DEVICES_MD", devices.to_str().unwrap())];
    std::fs::write(h.join("protect.txt"), "serial MINE123 # kept by hand\n").unwrap();

    let o = run(h, &["protect", "seed"], &env);
    assert!(o.status.success() && text(&o).contains("Preview only"), "{}", text(&o));
    assert_eq!(std::fs::read_to_string(h.join("protect.txt")).unwrap(), "serial MINE123 # kept by hand\n", "a preview writes nothing");

    let o = run(h, &["protect", "seed", "--apply"], &env);
    assert!(o.status.success(), "{}", text(&o));
    let after = std::fs::read_to_string(h.join("protect.txt")).unwrap();
    assert!(after.starts_with("serial MINE123 # kept by hand\n") && after.contains("S62TEST0000001D"));

    let o = run(h, &["protect"], &env);
    let t = text(&o);
    assert!(t.contains("MINE123") && t.contains("S62TEST0000001D") && t.contains("example ssd 1tb"), "{t}");
}

#[test]
fn a_wipe_that_cannot_identify_its_drive_refuses_before_anything_else() {
    let home = tempfile::tempdir().unwrap();
    let o = run(home.path(), &["wipe", "--serial", "ANY", "--apply"], &[]);
    assert!(!o.status.success());
    assert!(text(&o).contains("smartctl not found"), "{}", text(&o));
    let o = run(home.path(), &["wipe"], &[]);
    assert!(!o.status.success() && text(&o).contains("--serial"));
    let o = run(home.path(), &["wipe", "--serial"], &[]);
    assert!(!o.status.success() && text(&o).contains("needs a value"));
    let o = run(home.path(), &["wipe", "--serial", "X", "--force"], &[]);
    assert!(!o.status.success() && text(&o).contains("unknown option --force"), "there is no override flag");
}
