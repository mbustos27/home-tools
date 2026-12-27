//! For a live check: makes a data folder with one placeholder medication ("Med A") due one minute ago.
//! `cargo run --example seed_due -- DIR`, then `hs-meds --data DIR`. Refuses a folder that already holds data.
use hs_meds::domain::{MedInfo, Schedule, add_secs, local_date};
use hs_meds::shell::tz;
use hs_meds::store::crypto::Dpapi;
use hs_meds::store::{Opened, Settings, Store};
use jiff::Timestamp;
use std::path::PathBuf;

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("usage: seed_due DIR"));
    let path = dir.join("meds.db");
    if path.exists() {
        eprintln!("{} already exists; pick an empty folder", path.display());
        std::process::exit(2);
    }
    let Ok(Opened::Ready { store, .. }) = Store::open(&path, &Dpapi) else { panic!("could not create {}", path.display()) };
    let tz = tz::local();
    let now = Timestamp::now();
    let due = tz.to_datetime(add_secs(now, -60)).time();
    let created = add_secs(hs_meds::domain::local(&tz, local_date(&tz, now), jiff::civil::time(0, 0, 0, 0)), 0);
    store
        .add_med(
            &MedInfo {
                name: "Med A".into(),
                dose: "1 tablet".into(),
                schedule: Schedule::Times(vec![jiff::civil::time(due.hour(), due.minute(), 0, 0)]),
                note: "Live check".into(),
                ..Default::default()
            },
            created,
        )
        .unwrap();
    store.save_settings(&Settings { recovery_saved: true, ..Settings::default() }).unwrap();
    println!("seeded {} with Med A due {}", path.display(), hs_meds::domain::timeparse::fmt_time(due));
}
