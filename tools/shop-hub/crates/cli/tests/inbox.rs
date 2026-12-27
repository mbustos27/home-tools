//! Deadlines from email: the window and `shop inbox` work on Inbox Ledger's own file. One test, since the folder is
//! named by an environment variable the whole process shares.

mod common;

use std::sync::Arc;

use common::*;
use shop_hub::backend::LiveBackend;
use shop_hub::config::Config;
use shop_track::{Deps, FakeHttp, Keys, MemoryLedger, Trackers};
use shop_ui::{Backend, MailChange};

const ROWS: &str = r#"[
 {"source":"gmail:a1","kind":"bill","merchant":"Power Co","amount":84.10,"event_date":"BASE","deadline":"BASE"},
 {"source":"gmail:a2","kind":"return","merchant":"Example.com","what":"lamp","event_date":"BASE","deadline":"LATER"},
 {"source":"gmail:a3","kind":"trial","merchant":"Video Co","event_date":"BASE","deadline":"LATER"}
]"#;

#[test]
fn the_window_and_the_command_share_one_ledger() {
    let dir = tempdir("inbox");
    let home = dir.join("inbox-ledger");
    std::env::set_var("INBOX_LEDGER_HOME", &home);
    let clock = Arc::new(TestClock::at(T0));
    let today = shop_hub::show::local_day(T0 as i64);
    let later = shop_core::date::add_days(&today, 20).unwrap();
    std::env::set_var("INBOX_LEDGER_TODAY", &today);
    let shop = |args: &[&str]| {
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_shop")).env("SHOP_HUB_DATA_DIR", &dir).args(args).output().unwrap();
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let file = dir.join("rows.json");
    std::fs::write(&file, ROWS.replace("BASE", &today).replace("LATER", &later)).unwrap();
    shop(&["inbox", "ingest", file.to_str().unwrap()]);
    let help = shop(&["inbox", "--help"]);
    assert!(help.contains("shop inbox snooze"), "{help}");

    let trackers = Arc::new(Trackers::new(
        &Keys::default(),
        Deps::new(Arc::new(FakeHttp::new()), Arc::new(shop_track::FakeClock::at(T0 as i64)), Arc::new(MemoryLedger::new())),
    ));
    let b = LiveBackend::new(dir.join("shop.db"), Arc::new(FakeWeb::default()), clock, trackers, vec![], Config::default()).unwrap();
    let ids = |away: bool| -> Vec<u32> {
        let m = b.mail_rows().unwrap();
        if away { m.away } else { m.open }.iter().map(|r| r.id).collect()
    };
    let m = b.mail_rows().unwrap();
    assert_eq!(m.open[0].group, "Now");
    assert!(m.open[0].text.contains("Power Co $84.10: bill due today"), "{}", m.open[0].text);
    assert!(m.open.iter().all(|r| !r.in_orders));
    let order = format!(
        r#"{{"version":1,"source":"gmail-scan","orders":[{{"merchant":"Example","merchant_host":"www.example.com","order_no":"1","ordered_on":"{today}","total_cents":4999,"currency":"USD","items":[{{"title":"Desk lamp","qty":1,"price_cents":4999}}],"return_days":20,"return_from_delivery":false}}]}}"#
    );
    std::fs::write(&file, order).unwrap();
    shop(&["orders", "ingest", file.to_str().unwrap()]);
    let twice: Vec<u32> = b.mail_rows().unwrap().open.iter().filter(|r| r.in_orders).map(|r| r.id).collect();
    assert_eq!(twice, [2], "the lamp's return is also an order's deadline");

    b.mail_change(1, &MailChange::Done).unwrap();
    assert!(!shop(&["inbox", "list"]).contains("Power Co"));
    assert_eq!(ids(true), [1]);
    shop(&["inbox", "dismiss", "3"]);
    assert_eq!((ids(false), ids(true)), (vec![2], vec![3, 1]));
    b.mail_change(1, &MailChange::Reopen).unwrap();
    assert_eq!(ids(false), [1, 2]);

    let past = shop_core::date::add_days(&later, 1).unwrap();
    let e = b.mail_change(2, &MailChange::Snooze { until: past }).unwrap_err();
    assert!(e.contains(&later) && !e.contains("--"), "{e}");
    b.mail_change(2, &MailChange::Snooze { until: later.clone() }).unwrap();
    assert_eq!(b.mail_rows().unwrap().away.iter().find(|r| r.id == 2).unwrap().away.as_deref(), Some(format!("hidden until {later}").as_str()));

    std::fs::write(home.join("ledger.json"), "{").unwrap();
    assert!(b.mail_rows().is_err(), "a damaged file is an error, not an empty list");
    let _ = std::fs::remove_dir_all(&dir);
}
