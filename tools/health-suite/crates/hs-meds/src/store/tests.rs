use super::*;
use crate::domain::Schedule;
use crypto::Dpapi;
use jiff::civil::time;

/// A stand-in for "another Windows account": it locks with DPAPI but can never unlock.
pub struct OtherAccount;
impl KeyLock for OtherAccount {
    fn lock(&self, key: &[u8]) -> Result<Vec<u8>, CryptoError> {
        Dpapi.lock(key)
    }
    fn unlock(&self, _: &[u8]) -> Result<Vec<u8>, CryptoError> {
        Err(CryptoError::Dpapi("not this account".into()))
    }
}

pub fn info(name: &str) -> MedInfo {
    MedInfo { name: name.into(), dose: "1 tablet".into(), schedule: Schedule::Times(vec![time(8, 0, 0, 0)]), note: "with food".into(), ..Default::default() }
}

pub fn ready(o: Opened) -> (Store, Option<String>) {
    match o {
        Opened::Ready { store, new_code } => (store, new_code),
        Opened::Locked(_) => panic!("locked"),
    }
}

#[test]
fn a_new_file_gives_a_code_once_and_names_never_appear_in_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("meds.db");
    let now = Timestamp::from_second(1_800_000_000).unwrap();
    {
        let (s, code) = ready(Store::open(&path, &Dpapi).unwrap());
        assert!(code.is_some());
        let id = s.add_med(&info("Med Alpha"), now).unwrap();
        s.log(id, Kind::Taken, now, None, now).unwrap();
        assert_eq!(s.meds().unwrap()[0].info, info("Med Alpha"));
        let limit = crate::domain::Limit { ingredient: "ingredientzeta".into(), unit: "MG".into(), amount: 100.0 };
        s.save_limits(std::slice::from_ref(&limit)).unwrap();
        assert_eq!(s.limits(), [limit]);
    }
    let raw = std::fs::read(&path).unwrap();
    let wal = std::fs::read(dir.path().join("meds.db-wal")).unwrap_or_default();
    for bytes in [&raw, &wal] {
        assert!(!bytes.windows(9).any(|w| w == b"Med Alpha"), "the name is readable on disk");
        assert!(!bytes.windows(9).any(|w| w == b"with food"));
        assert!(!bytes.windows(14).any(|w| w == b"ingredientzeta"), "an ingredient limit is readable on disk");
    }
    let (s, code) = ready(Store::open(&path, &Dpapi).unwrap());
    assert_eq!(code, None, "the code is shown only when the file is made");
    assert_eq!(s.meds().unwrap()[0].info.name, "Med Alpha");
}

#[test]
fn another_account_needs_the_recovery_code_and_then_not_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("meds.db");
    let now = Timestamp::from_second(1_800_000_000).unwrap();
    let code = {
        let (s, code) = ready(Store::open(&path, &Dpapi).unwrap());
        s.add_med(&info("Med A"), now).unwrap();
        code.unwrap()
    };
    let Opened::Locked(locked) = Store::open(&path, &OtherAccount).unwrap() else { panic!("should be locked") };
    let (locked, e) = locked.unlock("0000-1111", &Dpapi).err().unwrap();
    assert_eq!(e.to_string(), "The recovery code does not open this data.");
    let wrong = crypto::recovery_code(&crypto::random());
    let (locked, _) = locked.unlock(&wrong, &Dpapi).err().unwrap();
    let s = locked.unlock(&code.to_lowercase(), &Dpapi).ok().unwrap();
    assert_eq!(s.meds().unwrap()[0].info.name, "Med A");
    drop(s);
    // re-locked to this account: opens without the code now
    let (s, _) = ready(Store::open(&path, &Dpapi).unwrap());
    assert_eq!(s.meds().unwrap().len(), 1);
}

#[test]
fn undo_hides_an_event_and_archive_keeps_history() {
    let (s, _) = ready(Store::open_in_memory(&Dpapi).unwrap());
    let now = Timestamp::from_second(1_800_000_000).unwrap();
    let a = s.add_med(&info("Med A"), now).unwrap();
    let b = s.add_med(&info("Med B"), now).unwrap();
    let e1 = s.log(a, Kind::Taken, now, Some(now), now).unwrap();
    s.log(b, Kind::Skipped, now, None, now).unwrap();
    assert!(s.void(e1, now).unwrap());
    assert!(!s.void(e1, now).unwrap(), "undoing twice changes nothing");
    let ev = s.events().unwrap();
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].kind, Kind::Skipped);
    s.archive_med(b, now).unwrap();
    assert_eq!(s.meds().unwrap().iter().map(|m| m.id).collect::<Vec<_>>(), [a]);
    assert_eq!(s.all_meds().unwrap().len(), 2);
    assert_eq!(s.events().unwrap().len(), 1);
}

#[test]
fn settings_have_defaults_and_persist() {
    let (s, _) = ready(Store::open_in_memory(&Dpapi).unwrap());
    assert_eq!(s.settings(), Settings::default());
    let changed = Settings { repeat_minutes: 5, max_repeats: 2, snooze_minutes: 15, recovery_saved: true };
    s.save_settings(&changed).unwrap();
    assert_eq!(s.settings(), changed);
}

#[test]
fn a_backup_copy_keeps_details_sealed_and_opens_with_the_code() {
    let dir = tempfile::tempdir().unwrap();
    let now = Timestamp::from_second(1_800_000_000).unwrap();
    let (s, code) = ready(Store::open(&dir.path().join("meds.db"), &Dpapi).unwrap());
    s.add_med(&info("Med Alpha"), now).unwrap();
    let copy = dir.path().join("copy.db");
    s.backup(&copy).unwrap();
    assert!(!std::fs::read(&copy).unwrap().windows(9).any(|w| w == b"Med Alpha"));
    let Opened::Locked(l) = Store::open(&copy, &OtherAccount).unwrap() else { panic!() };
    let restored = l.unlock(&code.unwrap(), &Dpapi).ok().unwrap();
    assert_eq!(restored.meds().unwrap()[0].info.name, "Med Alpha");
}
