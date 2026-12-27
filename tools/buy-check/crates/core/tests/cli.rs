//! Runs the real commands against a temporary data folder. One test function, so the
//! BUY_CHECK_HOME environment variable is never shared between threads.

use buy_check_core::{cli, Edition};

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn end_to_end() {
    let home = std::env::temp_dir().join(format!("buy-check-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::env::set_var("BUY_CHECK_HOME", &home);
    let examples = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/items/");

    // No setup yet: a clear error, not a crash.
    let err = cli::run(Edition::Personal, &args(&["check", &format!("{examples}4-bay-enclosure.json")])).unwrap_err();
    assert!(err.contains("run `init`"), "{err}");

    // init creates once and then leaves the file alone.
    assert!(cli::run(Edition::Personal, &args(&["init"])).unwrap().starts_with("Created"));
    let setup = home.join("personal").join("setup.toml");
    std::fs::write(&setup, "[[gear]]\nname=\"PC\"\nkind=\"computer\"\nports=[\"usb-c-10gbps\"]\n\n[[gear]]\nname=\"A\"\nkind=\"drive\"\nform_factor=\"2.5\"\ninterface=\"sata\"\nqty=4\n").unwrap();
    assert!(cli::run(Edition::Personal, &args(&["init"])).unwrap().contains("left it alone"));
    assert!(std::fs::read_to_string(&setup).unwrap().contains("qty=4"));

    // Four 2.5" drives into 3.5" bays: four brackets.
    let item = format!("{examples}4-bay-enclosure.json");
    let md = cli::run(Edition::Personal, &args(&["check", &item, "--no-save"])).unwrap();
    assert!(md.contains("4 × 2.5\" to 3.5\" drive bracket"), "{md}");
    assert!(md.contains("https://www.amazon.com/dp/B000000000"));
    assert!(!home.join("personal").join("ledger.jsonl").exists(), "--no-save must not write");

    // Record brackets bought; the next check doesn't ask for them.
    cli::run(Edition::Personal, &args(&["bought", "drive brackets", "--kind", "bracket-2.5-to-3.5", "--qty", "4", "--price", "17.99"])).unwrap();
    let md = cli::run(Edition::Personal, &args(&["check", &item])).unwrap();
    assert!(!md.contains("## Also buy"), "{md}");
    assert!(md.contains("4 of 4"));
    // A second saved check of the same item keeps the first report.
    cli::run(Edition::Personal, &args(&["check", &item])).unwrap();
    let reports: Vec<_> = std::fs::read_dir(home.join("personal").join("reports")).unwrap().collect();
    assert_eq!(reports.len(), 2);

    // Brackets fitted elsewhere stop counting as spare.
    let used = cli::run(Edition::Personal, &args(&["used", "brackets", "--kind", "bracket-2.5-to-3.5", "--qty", "4"])).unwrap();
    assert!(used.starts_with("Recorded: used"));
    let md = cli::run(Edition::Personal, &args(&["check", &item, "--no-save"])).unwrap();
    assert!(md.contains("4 × 2.5\" to 3.5\" drive bracket"), "{md}");
    let typo = cli::run(Edition::Personal, &args(&["bought", "x", "--kind", "braket"])).unwrap();
    assert!(typo.contains("isn't an accessory kind"));

    // JSON output parses.
    let json = cli::run(Edition::Personal, &args(&["check", &item, "--json", "--no-save"])).unwrap();
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["edition"], "personal");
    assert_eq!(v["blocked"], false);

    // The business edition has its own folder and doesn't see the personal setup.
    let err = cli::run(Edition::Business, &args(&["owned"])).unwrap_err();
    assert!(err.contains("business"), "{err}");
    cli::run(Edition::Business, &args(&["init"])).unwrap();
    let md = cli::run(Edition::Business, &args(&["check", &format!("{examples}office-scanner.json"), "--no-save"])).unwrap();
    assert!(md.contains("Expense account: Office Equipment"), "{md}");
    assert!(md.contains("business invoice"), "{md}");
    assert!(cli::run(Edition::Business, &args(&["history"])).unwrap().contains("empty"));

    // Bad input is refused with a message.
    assert!(cli::run(Edition::Personal, &args(&["bought", "x", "--qty", "0"])).is_err());
    assert!(cli::run(Edition::Personal, &args(&["bought", "--qty", "2"])).is_err());
    assert!(cli::run(Edition::Personal, &args(&["nope"])).is_err());
    assert!(cli::run(Edition::Personal, &args(&["link", "https://amazon.com/dp/B0EXAMPL01?tag=x"])).unwrap().starts_with("https://amazon.com/dp/B0EXAMPL01"));
    assert!(cli::run(Edition::Personal, &args(&["sources"])).unwrap().contains("offerup"));

    let _ = std::fs::remove_dir_all(&home);
}
