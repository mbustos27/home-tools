//! The drop ledger's rules against a recorded incident of 2026-11-01 to 2026-11-12: the USB dock dropping as a whole, the dock-side events that were not drops, and the one-drive burst
//! of 2026-11-12 15:25 on R. `tests-data/incident-2026-11/events.json` is the storage-relevant part of the Windows System and Kernel-PnP logs from 2026-10-28 on, exported unelevated (744 events);
//! `tests-data/incident-2026-10-22/events.json` is the Ntfs failures of 2026-10-22 17:29 (a letter and a volume number of an earlier dock). The drive list below is the one this PC had on
//! 2026-11-12: four drives behind the dock, which all report the bridge serial 0000000012AB, and the archive drive on the old dock, which reports that dock's bridge serial.
use std::collections::BTreeMap;

use jbod_core::clock::parse_local;
use jbod_core::drops::*;
use jbod_core::types::{Code, Drive, GuardSet, LiveVolume, Previous, Smart};

const EVENTS: &str = include_str!("../../../tests-data/incident-2026-11/events.json");
const EVENTS_1022: &str = include_str!("../../../tests-data/incident-2026-10-22/events.json");
const BRIDGE: &str = "0000000012AB";
/// The old dock's bridge serial: what Windows reports for a disk in it, not an identity of any disk.
const OLD_BRIDGE: &str = "0000000000000";

fn at(t: &str) -> i64 {
    parse_local(t).unwrap()
}

fn load(json: &str) -> Vec<LedgerEvent> {
    let list: Vec<serde_json::Value> = serde_json::from_str(json).unwrap();
    list.iter()
        .map(|v| LedgerEvent {
            v: 1,
            chan: v["Chan"].as_str().unwrap().to_string(),
            rid: v["Rid"].as_i64().unwrap(),
            epoch: at(v["Time"].as_str().unwrap()),
            t: v["Time"].as_str().unwrap().to_string(),
            provider: v["Provider"].as_str().unwrap().to_string(),
            id: v["Id"].as_u64().unwrap() as u32,
            data: v["Data"].as_array().unwrap().iter().map(|d| d.as_str().unwrap().to_string()).collect(),
            ..Default::default()
        })
        .collect()
}

/// The fixture events as the ledger would hold them before anyone tied them to a drive (`captured` 0).
fn fixture() -> Vec<LedgerEvent> {
    load(EVENTS)
}

/// One synthetic event.
fn ev(rid: i64, t: &str, provider: &str, id: u32, data: &[&str]) -> LedgerEvent {
    LedgerEvent {
        v: 1,
        chan: if provider == "Microsoft-Windows-Kernel-PnP" { CHAN_PNP_DEVICES } else { CHAN_SYSTEM }.to_string(),
        rid,
        epoch: at(t),
        t: t.replace(' ', "T"),
        provider: provider.to_string(),
        id,
        data: data.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
}

const HUB3: &str = r"USB\VID_05E3&PID_0625\9&01000001&0&1";
const FRONT: &str = r"USB\VID_1DA0&PID_2188\8&01000005&0&10";
const OTHER_HUB: &str = r"USB\VID_05E3&PID_0625\5&01000003&0&2";

fn pnp(rid: i64, t: &str, device: &str) -> LedgerEvent {
    ev(rid, t, "Microsoft-Windows-Kernel-PnP", 1010, &[device])
}
fn reenum(rid: i64, t: &str, disk: i64) -> LedgerEvent {
    ev(rid, t, "disk", 158, &[&format!(r"\Device\Harddisk{disk}\DR{disk}")])
}
fn boot(rid: i64, t: &str) -> LedgerEvent {
    ev(rid, t, "Microsoft-Windows-Kernel-General", 12, &["10", "0"])
}

fn with_model(d: Drive, model: &str) -> Drive {
    Drive { model: model.to_string(), ..d }
}

#[allow(clippy::too_many_arguments)]
fn drive(name: &str, id: &str, letters: &[&str], serial: &str, expected: &str, hours_now: Option<(i64, &str)>, hours_before: Option<(i64, &str)>) -> Drive {
    let summary = |h: Option<(i64, &str)>| h.map(|(n, _)| format!("realloc 0, CRC 0, hours {n}")).unwrap_or_default();
    Drive {
        name: name.to_string(),
        letters: letters.iter().map(|l| l.to_string()).collect(),
        model: "Samsung SSD 850 PRO 1TB".to_string(),
        serial: serial.to_string(),
        kind_text: "SATA SSD".to_string(),
        bus: "USB".to_string(),
        role: String::new(),
        bay: None,
        bay_confirmed: false,
        expected: expected.to_string(),
        connected: true,
        connected_basis: "live".to_string(),
        kind: "ssd".to_string(),
        size_gb: Some(931.5),
        used_gb: Some(100.0),
        free_gb: Some(800.0),
        used_percent: Some(10.0),
        limit_percent: Some(85.0),
        bitlocker: "off".to_string(),
        smart: Smart {
            health: "PASSED".to_string(),
            summary: summary(hours_now),
            counters: hours_now.map(|(n, _)| BTreeMap::from([("hours".to_string(), n)])).unwrap_or_default(),
            date: hours_now.map(|(_, d)| d.to_string()).unwrap_or_default(),
            age_hours: Some(1.0),
            stale: false,
        },
        previous: Previous { summary: summary(hours_before), date: hours_before.map(|(_, d)| d.to_string()).unwrap_or_default() },
        verdict: "OK".to_string(),
        doctor_verdict: String::new(),
        notes: String::new(),
        findings: Vec::new(),
        identity: id.to_string(),
        baseline: BTreeMap::new(),
    }
}

/// The recorded PC on 2026-11-12: R, J, H and L behind the dock (Windows reports the shared bridge serial for all four disks), M on the old dock (Windows reports that dock's bridge serial for it), C inside the PC.
fn pc() -> Vec<Drive> {
    let (now, then) = ("2026-11-12 15:32", "2026-10-26 19:04");
    vec![
        with_model(
            drive("Boot SSD", "boot", &["C"], "S62TEST0000001D", "online", Some((22230, "2026-11-12 15:31")), Some((22230, "2026-11-12 15:28"))),
            "Samsung SSD 970 EVO Plus 500GB",
        ),
        drive("Media SSD", "g", &["R"], "S59TEST0000002E", "online", Some((13372, now)), Some((13004, then))),
        drive("Games SSD", "j", &["J"], "S59TEST0000003B", "online", Some((10882, now)), Some((10514, then))),
        with_model(drive("Backup HDD", "l", &["E", "L"], "95TEST0AT", "offline", Some((682, now)), Some((314, then))), "TOSHIBA HDWD110"),
        with_model(drive("Archive and Games SSD", "h", &["D", "H"], "S3ZTEST5", "online", Some((16880, now)), Some((16512, then))), "Samsung SSD 840 EVO 500GB"),
        with_model(drive("Archive HDD", "k", &["M"], "WD-WXTEST00004U", "any", Some((424, "2026-11-12 15:31")), Some((19, then))), "WDC WD10EZEX"),
    ]
}

fn live() -> Vec<LiveVolume> {
    let v = |l: &str, n: i64, serial: &str| LiveVolume { letter: l.to_string(), disk_number: Some(n), serial: Some(serial.to_string()), ..Default::default() };
    vec![
        v("C", 0, "S62TEST0000001D"),
        v("M", 2, OLD_BRIDGE),
        v("R", 3, BRIDGE),
        v("D", 4, BRIDGE),
        v("H", 4, BRIDGE),
        v("E", 5, BRIDGE),
        v("L", 5, BRIDGE),
        v("J", 6, BRIDGE),
    ]
}

fn dock() -> DockSpec {
    let hub = "VID_05E3&PID_0625\\9&01000001".to_string();
    DockSpec { devices: vec![hub.clone(), "VID_05E3&PID_0610\\9&1000002".into(), "VID_1DA0".into()], data: vec![hub] }
}

fn state(last_capture: &str, now: i64) -> LedgerStatus {
    LedgerStatus::Present(LedgerState {
        v: 1,
        first_capture_epoch: now - 20 * 86_400,
        last_capture_epoch: at(last_capture),
        last_capture_at: last_capture.replace(' ', "T"),
        covered_from_epoch: Some(at("2026-10-28 00:00")),
        covered_from_at: "2026-10-28T00:00:00".to_string(),
        log_oldest_epoch: Some(at("2026-10-28 00:00")),
        channels: Vec::new(),
        query_version: QUERY_VERSION,
        gaps: Vec::new(),
    })
}

fn read_live() -> LiveStatus {
    let channel = |n: &str| ChannelNote::new(n, "read", "");
    LiveStatus::Read {
        log_oldest_epoch: Some(at("2026-10-28 00:00")),
        log_oldest_at: "2026-10-28T00:00:00".to_string(),
        channels: vec![channel(CHAN_SYSTEM), channel(CHAN_PNP_CONFIG), channel(CHAN_PNP_DEVICES)],
    }
}

struct World {
    events: Vec<LedgerEvent>,
    drives: Vec<Drive>,
    dir: Directory,
    now: i64,
}

fn world() -> World {
    let drives = pc();
    let dir = Directory::build(&drives, &live());
    World { events: fixture(), drives, dir, now: at("2026-11-12 16:10") }
}

fn view(w: &World, ledger: LedgerStatus, live: LiveStatus, copies: &[VerifiedCopy]) -> DropsView {
    analyze(&Inputs {
        events: &w.events,
        ledger,
        live,
        now: w.now,
        directory: &w.dir,
        drives: &w.drives,
        copies,
        dock: &dock(),
        list_days: 14.0,
        list_max: 100,
        bad_lines: 0,
    })
}

fn kept_view(w: &World) -> DropsView {
    view(w, state("2026-11-12 12:00", w.now), read_live(), &[])
}

fn incident_at<'a>(all: &'a [Incident], t: &str) -> &'a Incident {
    let e = at(t);
    all.iter().find(|i| i.start_epoch - 120 <= e && e <= i.end_epoch + 120).unwrap_or_else(|| panic!("no incident covers {t}"))
}

fn code_of(v: &DropsView, c: Code) -> Vec<&DropFinding> {
    v.findings.iter().filter(|f| f.code == c).collect()
}

/// The eight times Windows logged the dock's hub or front end going away and the disks behind it logging it (the person had read them from the log by hand).
const THE_EIGHT: [&str; 8] = [
    "2026-11-01 12:24:43",
    "2026-11-01 13:10:21",
    "2026-11-03 15:17:17",
    "2026-11-09 20:49:03",
    "2026-11-09 21:39:35",
    "2026-11-10 03:58:59",
    "2026-11-10 18:22:01",
    "2026-11-10 19:57:44",
];

/// Dock side removals with no disk event at all: the disks stayed up.
const DOCK_SIDE_ONLY: [&str; 9] = [
    "2026-11-09 20:02:19",
    "2026-11-09 20:59:12",
    "2026-11-10 00:13:09",
    "2026-11-10 01:18:51",
    "2026-11-10 13:54:32",
    "2026-11-10 20:30:07",
    "2026-11-10 21:44:12",
    "2026-11-10 21:50:49",
    "2026-11-11 00:11:47",
];

#[test]
fn the_fixture_is_the_real_log_and_every_event_in_it_means_something() {
    let ev = fixture();
    assert_eq!(ev.len(), 744);
    assert!(ev.iter().all(|e| e.kind().is_some()), "an exported event with no meaning would be a hole in the table");
    assert!(ev.iter().any(|e| e.chan == CHAN_PNP_DEVICES), "the hub removals come from the Device Management log");
}

#[test]
fn exactly_the_eight_drops_the_person_listed_are_whole_dock_drops() {
    let w = world();
    let all = incidents(&w.events, &w.dir, &dock(), w.now);
    for t in THE_EIGHT {
        let i = incident_at(&all, t);
        assert_eq!(i.scope, Scope::WholeEnclosure, "{t}: {i:?}");
        assert!(!i.enclosure_removed.is_empty(), "{t}: the evidence is the dock's own device being removed");
    }
    let whole: Vec<&Incident> = all.iter().filter(|i| i.scope == Scope::WholeEnclosure).collect();
    assert_eq!(whole.len(), 8, "no more than the eight: {:#?}", whole.iter().map(|i| (&i.start, &i.basis)).collect::<Vec<_>>());
}

#[test]
fn eleven_03_rests_on_the_hub_every_disk_hangs_behind_and_not_on_a_disk_event() {
    // the only disk 158 events near that incident are the start's (Kernel-General 12 at 15:11:46, its 158 at 15:12:01): the incident has no disk event of its own, and its first event
    // (15:15:41) comes 235 s after the start, long after the start's own enumeration of the dock was done
    let w = world();
    let all = incidents(&w.events, &w.dir, &dock(), w.now);
    let i = incident_at(&all, "2026-11-03 15:17:17");
    assert_eq!(i.scope, Scope::WholeEnclosure);
    assert!(i.basis.contains("USB3 hub") && i.basis.contains("no disk event was logged with it"), "{}", i.basis);
    // with the rule that a removed data hub is evidence on its own switched off it is a dock side event, like the nine
    let no_data = DockSpec { data: Vec::new(), ..dock() };
    let all = incidents(&w.events, &w.dir, &no_data, w.now);
    assert_eq!(incident_at(&all, "2026-11-03 15:17:17").scope, Scope::DockSide);
    assert_eq!(all.iter().filter(|i| i.scope == Scope::WholeEnclosure).count(), 7);
}

#[test]
fn a_lone_dock_side_removal_is_its_own_lesser_kind_and_not_a_drop() {
    let w = world();
    let all = incidents(&w.events, &w.dir, &dock(), w.now);
    for t in DOCK_SIDE_ONLY {
        let i = incident_at(&all, t);
        assert_eq!(i.scope, Scope::DockSide, "{t}: {i:?}");
        assert!(!i.scope.is_drop());
        assert!(i.basis.contains("no disk event was logged with it"), "{}", i.basis);
        assert!(i.drives.is_empty(), "no drive was named by anything: {i:?}");
    }
    assert_eq!(all.iter().filter(|i| i.scope == Scope::DockSide).count(), 9);
}

#[test]
fn three_disks_coming_back_with_no_removal_and_no_error_is_the_dock_switched_on_and_not_a_drop() {
    let w = world();
    let all = incidents(&w.events, &w.dir, &dock(), w.now);
    // 2026-11-08 16:17: three 158 and nothing else, no start near
    let i = incident_at(&all, "2026-11-08 16:17:43");
    assert_eq!(i.scope, Scope::DockReturn, "{i:?}");
    assert!(!i.scope.is_drop() && i.basis.contains("switched on or reseated"), "{}", i.basis);
    assert_eq!(all.iter().filter(|i| i.scope == Scope::DockReturn).count(), 1, "every other return in the fixture follows a start");
}

#[test]
fn the_fixture_has_eight_drops_one_burst_nine_dock_side_events_and_one_return_and_nothing_else_storage() {
    let w = world();
    let all = incidents(&w.events, &w.dir, &dock(), w.now);
    let mut n: BTreeMap<&str, usize> = BTreeMap::new();
    for i in &all {
        *n.entry(i.scope.name()).or_default() += 1;
    }
    // the one unattributed incident is 2026-10-30 06:40: 18 disk 51 on a disk number from before a renumbering
    assert_eq!(
        n,
        BTreeMap::from([("whole-enclosure", 8), ("single-drive", 1), ("dock-side", 9), ("dock-return", 1), ("unattributed", 1), ("host-power", 7)]),
        "{n:?}"
    );
}

#[test]
fn a_dock_device_is_matched_by_its_instance_path_and_not_by_a_generic_hub_id() {
    let w = world();
    let other = vec![pnp(1, "2026-11-10 12:00:00", OTHER_HUB), ev(2, "2026-11-10 12:00:03", "disk", 7, &[r"\Device\Harddisk3\DR3"])];
    let all = incidents(&other, &w.dir, &dock(), w.now);
    assert!(all.iter().all(|i| i.enclosure_removed.is_empty() && i.scope != Scope::WholeEnclosure), "another Genesys hub is not the dock: {all:?}");
    let ours = vec![pnp(1, "2026-11-10 12:00:00", HUB3), ev(2, "2026-11-10 12:00:03", "disk", 7, &[r"\Device\Harddisk3\DR3"])];
    assert_eq!(incidents(&ours, &w.dir, &dock(), w.now)[0].scope, Scope::WholeEnclosure);
}

#[test]
fn the_g_only_burst_of_today_is_one_drive_unconfirmed_and_right_after_a_start() {
    let w = world();
    let all = incidents(&w.events, &w.dir, &dock(), w.now);
    let i = incident_at(&all, "2026-11-12 15:25:02");
    assert_eq!(i.scope, Scope::SingleDrive, "{i:?}");
    assert!(i.scope.is_drop());
    assert_eq!(i.drives.len(), 1);
    assert_eq!((i.drives[0].name.as_str(), i.drives[0].by.as_str(), i.drives[0].serial.as_str()), ("Media SSD", "disk 3", "S59TEST0000002E"));
    assert!(!i.drives[0].confirmed, "read 40 minutes after the event: a disk number may have changed meanwhile");
    assert_eq!((i.counts["UASPStor 129"], i.counts["disk 153"]), (13, 10));
    assert_eq!(i.resets, 23);
    assert!(i.enclosure_removed.is_empty());
    assert!(i.around.as_deref().is_some_and(|a| a.contains("after a start at 15:24")), "{:?}", i.around);
}

#[test]
fn a_re_enumeration_that_follows_a_start_is_the_start() {
    let w = world();
    let all = incidents(&w.events, &w.dir, &dock(), w.now);
    // 2026-11-01 10:32 and every other boot log disk 158 three times: not a drop
    assert!(!all.iter().any(|i| i.start.starts_with("2026-11-01T10:32")), "a start is not a drop");
    // 2026-11-01 12:24:51: three disks came back, the dock's front end was removed and the PC had not restarted
    let back = incident_at(&all, "2026-11-01 12:24:52");
    assert_eq!(back.scope, Scope::WholeEnclosure);
    assert!(back.counts.contains_key("disk 158"));
}

#[test]
fn a_disk_number_from_before_a_renumbering_is_never_resolved_to_a_drive() {
    let w = world();
    // 2026-11-10 19:57:42: disk 51 on Harddisk3 and Harddisk6, then disk 158 at 19:57:54 renumbered everything: the numbers meant other disks then
    let e = w.events.iter().find(|e| e.rid == 101_939).expect("a real disk 51 event");
    let ctx = Ctx::new(&w.events);
    assert!(attribute(e, &w.dir, &ctx, w.now).who.is_empty());
    // a letter is looked up as it is, and labelled unconfirmed because it was read long after
    let ntfs = w.events.iter().find(|e| e.provider == "Ntfs" && e.letter().as_deref() == Some("R")).unwrap();
    let who = attribute(ntfs, &w.dir, &ctx, w.now).who;
    assert_eq!((who.len(), who[0].name.as_str(), who[0].confirmed), (1, "Media SSD", false));
}

#[test]
fn an_event_read_within_minutes_with_no_renumbering_since_is_confirmed() {
    let dir = world().dir;
    let e = ev(5, "2026-11-12 15:25:02", "disk", 153, &[r"\Device\Harddisk3\DR3"]);
    let soon = attribute(&e, &dir, &Ctx::new(&[]), at("2026-11-12 15:29:00")).who;
    assert_eq!((soon.len(), soon[0].confirmed, soon[0].by.as_str()), (1, true, "disk 3"));
    let late = attribute(&e, &dir, &Ctx::new(&[]), at("2026-11-12 16:10:00")).who;
    assert!(!late[0].confirmed, "forty minutes is too long to vouch for a disk number");
    let renumbered = attribute(&e, &dir, &Ctx::with_marks(&[at("2026-11-12 15:26:00")]), at("2026-11-12 15:29:00")).who;
    assert!(renumbered.is_empty(), "a renumbering between the event and the read: the number means nothing");
}

// ------------------------------------------------------------------------------------------------------------------------------------------- the boundaries

#[test]
fn events_300_seconds_apart_are_one_incident_and_301_are_two() {
    let w = world();
    let burst = |gap: i64| {
        let a = ev(1, "2026-11-10 12:00:00", "disk", 7, &[r"\Device\Harddisk3\DR3"]);
        let mut b = ev(2, "2026-11-10 12:00:00", "disk", 7, &[r"\Device\Harddisk3\DR3"]);
        b.epoch += gap;
        incidents(&[a, b], &w.dir, &dock(), w.now).len()
    };
    assert_eq!((burst(300), burst(301)), (1, 2));
}

#[test]
fn a_return_300_seconds_after_a_start_is_the_start_and_301_is_not() {
    let w = world();
    let case = |secs: i64| {
        let mut ev158 = vec![reenum(2, "2026-11-10 12:05:00", 4), reenum(3, "2026-11-10 12:05:01", 5)];
        for e in &mut ev158 {
            e.epoch += secs - 300;
        }
        let mut all = vec![boot(1, "2026-11-10 12:00:00")];
        all.extend(ev158);
        incidents(&all, &w.dir, &dock(), w.now)
    };
    assert!(case(300).is_empty(), "300 s after a start: the start's own re-enumeration");
    let late = case(301);
    assert_eq!(late.len(), 1, "301 s after: two disks came back");
    assert_eq!(late[0].scope, Scope::DockReturn, "...and with a start 5 minutes earlier it is the dock, not the start, that brought them");
}

#[test]
fn a_tie_is_confirmed_at_600_seconds_and_not_at_601() {
    let dir = world().dir;
    let e = ev(5, "2026-11-12 15:00:00", "disk", 153, &[r"\Device\Harddisk3\DR3"]);
    let read = |secs: i64| attribute(&e, &dir, &Ctx::new(&[]), e.epoch + secs).who[0].confirmed;
    assert_eq!((read(600), read(601)), (true, false));
}

#[test]
fn a_drop_24_hours_old_is_recent_and_one_second_older_is_not() {
    let w = world();
    let g = |t: &str| ev(1, t, "disk", 7, &[r"\Device\Harddisk3\DR3"]);
    let recent = |at_t: &str| {
        let w = World { events: vec![g(at_t)], now: at("2026-11-12 16:10:00"), drives: pc(), dir: w.dir.clone() };
        kept_view(&w).incidents_24h
    };
    assert_eq!((recent("2026-11-11 16:10:00"), recent("2026-11-11 16:09:59")), (1, 0));
}

#[test]
fn a_drop_14_days_old_counts_toward_a_pattern_and_one_second_older_does_not() {
    let w = world();
    let day = |t: &str| vec![pnp(1, t, HUB3), ev(2, t, "disk", 7, &[r"\Device\Harddisk3\DR3"])];
    let count = |first: &str| {
        let mut events = day(first);
        let mut second = day("2026-11-12 10:00:00");
        for e in &mut second {
            e.rid += 10;
        }
        events.extend(second);
        let w = World { events, now: at("2026-11-12 16:10:00"), drives: pc(), dir: w.dir.clone() };
        kept_view(&w).whole_14d
    };
    // the window is measured from the end of the incident
    assert_eq!((count("2026-10-29 16:10:00"), count("2026-10-29 16:09:59")), (2, 1));
}

#[test]
fn a_dst_change_inside_an_incident_does_not_split_it_or_reorder_it() {
    // 2026-11-01: the local clock goes from 01:59:50 (PDT) back to 01:00:05 (PST) fifteen seconds later; the epochs are real seconds, the text is the wall clock
    let w = world();
    let mut a = ev(1, "2026-11-01 01:59:50", "disk", 7, &[r"\Device\Harddisk3\DR3"]);
    let mut b = ev(2, "2026-11-01 01:59:50", "disk", 7, &[r"\Device\Harddisk3\DR3"]);
    b.epoch += 15;
    b.t = "2026-11-01T01:00:05".to_string();
    a.captured = 0;
    let found = incidents(&[a.clone(), b], &w.dir, &dock(), w.now);
    assert_eq!(found.len(), 1, "fifteen real seconds apart is one incident whatever the wall clock says");
    assert_eq!((found[0].start_epoch, found[0].end_epoch), (a.epoch, a.epoch + 15));
    assert_eq!((found[0].start.as_str(), found[0].end.as_str()), ("2026-11-01T01:59:50", "2026-11-01T01:00:05"));
}

// ------------------------------------------------------------------------------------------------------------------------------------------- start, sleep, resume and shutdown

#[test]
fn a_dock_removal_right_after_a_resume_is_labelled_and_not_counted_as_a_drop() {
    let w = world();
    let events = vec![
        ev(1, "2026-11-10 09:00:00", "Microsoft-Windows-Kernel-Power", 107, &[]),
        pnp(2, "2026-11-10 09:00:20", HUB3),
        ev(3, "2026-11-10 09:00:21", "disk", 7, &[r"\Device\Harddisk3\DR3"]),
    ];
    let all = incidents(&events, &w.dir, &dock(), w.now);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].scope, Scope::PowerTransition, "{:?}", all[0]);
    assert!(all[0].around.as_deref().is_some_and(|a| a.contains("20 s after a resume at 09:00")), "{:?}", all[0].around);
    assert!(!all[0].scope.is_drop());
}

#[test]
fn a_dock_removal_just_before_a_sleep_or_a_shutdown_is_labelled_and_not_counted_as_a_drop() {
    let w = world();
    for (id, provider, word) in
        [(42, "Microsoft-Windows-Kernel-Power", "a sleep"), (1074, "User32", "a shutdown"), (13, "Microsoft-Windows-Kernel-General", "a shutdown")]
    {
        let events = vec![
            pnp(1, "2026-11-10 23:00:00", HUB3),
            ev(2, "2026-11-10 23:00:01", "disk", 7, &[r"\Device\Harddisk3\DR3"]),
            ev(3, "2026-11-10 23:01:00", provider, id, &[]),
        ];
        let all = incidents(&events, &w.dir, &dock(), w.now);
        assert_eq!(all.len(), 1, "{provider} {id}");
        assert_eq!(all[0].scope, Scope::PowerTransition, "{provider} {id}: {:?}", all[0]);
        assert!(all[0].around.as_deref().is_some_and(|a| a.contains(word)), "{:?}", all[0].around);
    }
    // two minutes is next to it and two minutes and a second is not
    let case = |secs: i64| {
        let mut sleep = ev(3, "2026-11-10 23:00:01", "Microsoft-Windows-Kernel-Power", 42, &[]);
        sleep.epoch += secs;
        let events = vec![pnp(1, "2026-11-10 23:00:00", HUB3), ev(2, "2026-11-10 23:00:01", "disk", 7, &[r"\Device\Harddisk3\DR3"]), sleep];
        incidents(&events, &w.dir, &dock(), w.now)[0].scope
    };
    assert_eq!((case(120), case(121)), (Scope::PowerTransition, Scope::WholeEnclosure));
}

#[test]
fn a_drive_that_resets_right_after_a_start_is_still_a_drive_incident_and_says_so() {
    let w = world();
    let events = vec![
        boot(1, "2026-11-12 15:30:00"),
        ev(2, "2026-11-12 15:30:56", "UASPStor", 129, &[r"\Device\RaidPort3"]),
        ev(3, "2026-11-12 15:30:57", "disk", 153, &[r"\Device\Harddisk3\DR3"]),
    ];
    let all = incidents(&events, &w.dir, &dock(), w.now);
    assert_eq!(all[0].scope, Scope::SingleDrive);
    assert!(all[0].around.as_deref().is_some_and(|a| a.contains("56 s after a start at 15:30")), "{:?}", all[0].around);
    let v = view(&World { events, ..world() }, state("2026-11-12 12:00", w.now), read_live(), &[]);
    let t = &code_of(&v, Code::DropRecent)[0].text;
    assert!(t.contains("2 reset or retry events in one burst") && t.contains("56 s after a start"), "{t}");
}

// ------------------------------------------------------------------------------------------------------------------------------------------- the rules

#[test]
fn the_rules_fire_on_the_real_incident() {
    let w = world();
    let v = kept_view(&w);
    // (a) a drop in the last 24 hours: the burst on R, which is the only drop of the day
    let recent = code_of(&v, Code::DropRecent);
    assert_eq!(recent.len(), 1);
    assert_eq!((recent[0].value, v.incidents_24h), (Some(1.0), 1));
    assert!(recent[0].text.contains("one drive, Media SSD") && recent[0].text.contains("one burst"), "{}", recent[0].text);
    // (b) the dock again and again: the eight, with the power losses named as a co-suspect and the lesser events listed and not counted
    let dock_f = code_of(&v, Code::DockDropsRepeated);
    assert_eq!(dock_f.len(), 1);
    assert!(dock_f[0].text.contains("dock, its cable, its USB port or its power, not at one drive"), "{}", dock_f[0].text);
    assert!(dock_f[0].text.contains("dropped as a whole 8 times"), "{}", dock_f[0].text);
    assert!(dock_f[0].text.contains("unexpected power loss(es) (Kernel-Power 41)") && dock_f[0].text.contains("co-suspect"), "{}", dock_f[0].text);
    assert!(dock_f[0].text.contains("10 other dock side event(s) are listed and not counted"), "{}", dock_f[0].text);
    assert_eq!(dock_f[0].value, Some(8.0));
    assert_eq!((v.incidents_14d, v.whole_14d, v.lesser_14d), (10, 8, 10), "{:?}", v.by_scope_14d);
    // (c) one drive alone: a single burst is one burst, not a pattern
    assert!(code_of(&v, Code::DriveResetsRepeated).is_empty(), "{:?}", code_of(&v, Code::DriveResetsRepeated));
    // (d) failed writes on R, J, L and H, which Windows logged by letter
    let writes = code_of(&v, Code::FailedWrites);
    let names: Vec<&str> = writes.iter().map(|f| f.drive.as_str()).collect();
    for n in ["Media SSD", "Games SSD", "Backup HDD", "Archive and Games SSD"] {
        assert!(names.contains(&n), "{n} not in {names:?}");
    }
    assert!(writes[0].text.contains("may be incomplete; copies on this volume need re-verifying"), "{}", writes[0].text);
    assert!(writes[0].text.contains("outside Copy Guardian's sets are not covered by any verification"), "{}", writes[0].text);
    // (e) the backup drive is on, expected off, and an event tied it to a real drop (2026-11-10 18:22, Ntfs 140 on L:)
    let backup = code_of(&v, Code::OfflineDriveOnWhileDropping);
    assert_eq!(backup.len(), 1);
    assert_eq!(backup[0].drive, "Backup HDD");
    assert!(backup[0].text.contains("tied to it by an event"), "{}", backup[0].text);
    // the history itself is fine
    assert_eq!(v.state, "kept");
    assert!(code_of(&v, Code::DropHistoryUnavailable).is_empty(), "{:?}", v.findings);
}

#[test]
fn a_drive_listed_only_as_a_member_of_the_dock_does_not_count_as_hit() {
    let w = world();
    // a whole-dock drop whose events name nobody: every drive in the dock is listed as a member, none was tied by an event
    let events = vec![pnp(1, "2026-11-12 12:00:00", HUB3), reenum(2, "2026-11-12 12:00:02", 4), reenum(3, "2026-11-12 12:00:03", 5)];
    let all = incidents(&events, &w.dir, &dock(), w.now);
    assert_eq!(all[0].scope, Scope::WholeEnclosure);
    assert!(all[0].drives.iter().any(|a| a.name == "Backup HDD" && a.inferred), "{:?}", all[0].drives);
    let v = view(&World { events, ..world() }, state("2026-11-12 12:00", w.now), read_live(), &[]);
    assert!(code_of(&v, Code::OfflineDriveOnWhileDropping).is_empty(), "membership as listed now is not a tie: {:?}", v.findings);
}

#[test]
fn a_lone_dock_side_removal_is_not_counted_toward_the_pattern() {
    let w = world();
    let events: Vec<LedgerEvent> = (0..5).map(|n| pnp(n + 1, &format!("2026-11-1{n} 12:00:00"), FRONT)).collect();
    let v = view(&World { events, ..world() }, state("2026-11-12 12:00", w.now), read_live(), &[]);
    assert_eq!((v.incidents_14d, v.whole_14d, v.lesser_14d), (0, 0, 5));
    assert!(v.findings.iter().all(|f| f.code == Code::PowerHoursLag && f.level == "info"), "{:?}", v.findings);
    assert_eq!(v.incidents.len(), 5, "listed");
}

#[test]
fn one_drive_in_two_separate_incidents_is_a_pattern_and_one_burst_is_not() {
    let w = world();
    let burst = |rid: i64, t: &str| vec![ev(rid, t, "UASPStor", 129, &[r"\Device\RaidPort3"]), ev(rid + 1, t, "disk", 153, &[r"\Device\Harddisk3\DR3"])];
    let mut a = burst(1, "2026-11-12 08:00:00");
    let one = view(&World { events: a.clone(), ..world() }, state("2026-11-12 12:00", w.now), read_live(), &[]);
    assert!(code_of(&one, Code::DriveResetsRepeated).is_empty());
    assert_eq!(one.incidents_24h, 1);
    a.extend(burst(10, "2026-11-12 11:00:00"));
    let two = view(&World { events: a, ..world() }, state("2026-11-12 12:00", w.now), read_live(), &[]);
    let f = code_of(&two, Code::DriveResetsRepeated);
    assert_eq!(f.len(), 1);
    assert!(f[0].text.contains("2 separate incidents"), "{}", f[0].text);
}

#[test]
fn a_ledger_that_was_never_kept_says_unavailable_and_never_no_drops() {
    let w = world();
    let v = view(&w, LedgerStatus::Missing, read_live(), &[]);
    assert_eq!(v.state, "not-kept");
    let f = code_of(&v, Code::DropHistoryUnavailable);
    assert_eq!(f.len(), 1);
    assert!(f[0].text.contains("unavailable") && f[0].text.contains("\"no drops\" cannot be said"), "{}", f[0].text);
    // and the same for a quiet PC: no events at all, no ledger
    let quiet = World { events: Vec::new(), ..world() };
    let q = view(&quiet, LedgerStatus::Missing, read_live(), &[]);
    assert_eq!((q.state.as_str(), q.incidents.len()), ("not-kept", 0));
    assert!(!code_of(&q, Code::DropHistoryUnavailable).is_empty(), "zero incidents with no ledger is still not 'no drops'");
}

#[test]
fn an_unreadable_ledger_and_an_unreadable_log_are_unavailable_too() {
    let w = world();
    let v = view(&w, LedgerStatus::Unreadable("drops-state.json is damaged".to_string()), read_live(), &[]);
    assert_eq!(v.state, "unreadable");
    assert!(v.findings.iter().any(|f| f.code == Code::DropHistoryUnavailable && f.text.contains("damaged")));
    // a ledger that is 20 hours old and a log that cannot be read now: what happened since is not known
    let stale = view(&w, state("2026-11-11 20:00", w.now), LiveStatus::NotRead("access denied".to_string()), &[]);
    assert_eq!(stale.state, "stale");
    let f = code_of(&stale, Code::DropHistoryUnavailable);
    let f = f.first().expect("stale and blind is unavailable");
    assert!(f.text.contains("20 h") && f.text.contains("access denied"), "{}", f.text);
}

#[test]
fn a_log_that_has_rolled_past_the_ledger_is_a_gap_whatever_the_age_of_the_ledger() {
    let w = world();
    let rolled = |t: &str| LiveStatus::Read { log_oldest_epoch: Some(at(t)), log_oldest_at: t.replace(' ', "T"), channels: Vec::new() };
    // a stale ledger and a fresh one: both are told
    for last in ["2026-11-11 20:00", "2026-11-12 15:30"] {
        let v = view(&w, state(last, w.now), rolled("2026-11-12 16:00"), &[]);
        assert!(v.findings.iter().any(|f| f.code == Code::DropHistoryUnavailable && f.subject == "gap"), "{last}: {:?}", v.findings);
    }
    // a log that still reaches back past the last update loses nothing
    let fine = view(&w, state("2026-11-11 20:00", w.now), read_live(), &[]);
    assert!(code_of(&fine, Code::DropHistoryUnavailable).is_empty(), "{:?}", fine.findings);
}

#[test]
fn a_log_channel_that_could_not_be_read_in_full_is_named_not_skipped() {
    let w = world();
    let blind = LiveStatus::Read {
        log_oldest_epoch: Some(at("2026-10-28 00:00")),
        log_oldest_at: "2026-10-28T00:00:00".to_string(),
        channels: vec![ChannelNote::new(CHAN_PNP_DEVICES, "unavailable", "access was refused")],
    };
    let v = view(&w, state("2026-11-12 12:00", w.now), blind, &[]);
    let f = code_of(&v, Code::DropHistoryUnavailable);
    assert!(f[0].subject.starts_with("channel:") && f[0].text.contains("access was refused"), "{f:?}");
}

#[test]
fn holes_found_at_capture_and_events_that_could_not_be_read_are_findings() {
    let w = world();
    let mut s = match state("2026-11-12 12:00", w.now) {
        LedgerStatus::Present(s) => s,
        _ => unreachable!(),
    };
    s.gaps.push(GapNote {
        chan: CHAN_SYSTEM.into(),
        at_epoch: at("2026-11-12 12:00"),
        at: "2026-11-12T12:00:00".into(),
        kind: "reset".into(),
        detail: "the log was cleared".into(),
    });
    s.gaps.push(GapNote {
        chan: CHAN_SYSTEM.into(),
        at_epoch: at("2026-10-01 12:00"),
        at: "2026-10-01T12:00:00".into(),
        kind: "gap".into(),
        detail: "old".into(),
    });
    let events = vec![LedgerEvent::unparsed(CHAN_SYSTEM, 777, at("2026-11-12 12:00"), "2026-11-12T12:00:00", "the event's XML could not be read")];
    let v = view(&World { events, ..world() }, LedgerStatus::Present(s), read_live(), &[]);
    let f = code_of(&v, Code::DropHistoryUnavailable);
    assert_eq!(f.len(), 2, "the reset of today and the unread event; the hole of six weeks ago is out of the window: {f:?}");
    assert!(f.iter().any(|f| f.text.contains("reset in System") && f.text.contains("the log was cleared")));
    assert!(f.iter().any(|f| f.text.contains("1 event(s) of System could not be read (record id 777)")));
}

// ------------------------------------------------------------------------------------------------------------------------------------------- failed writes: which drive, and what clears it

fn copy(letter: &str, hashed: bool, started: Option<i64>, ended: Option<i64>) -> VerifiedCopy {
    VerifiedCopy { letter: letter.to_string(), rehash_started_epoch: started, rehashed_epoch: ended, hashed, good: true }
}

/// When the last failed write on R was logged, as the ledger ties it.
fn latest_g(w: &World) -> i64 {
    let ctx = Ctx::new(&w.events);
    w.events
        .iter()
        .filter(|e| {
            matches!(e.kind(), Some(Kind::FailedWrite)) && attribute(e, &w.dir, &ctx, w.now).who.first().is_some_and(|x| x.name == "Media SSD")
        })
        .map(|e| e.last_epoch())
        .max()
        .unwrap()
}

fn has_g(v: &DropsView) -> bool {
    v.findings.iter().any(|f| f.code == Code::FailedWrites && f.drive == "Media SSD")
}

#[test]
fn only_a_full_rehash_that_began_after_the_failed_write_clears_it() {
    let w = world();
    let g = latest_g(&w);
    let run = |c: &[VerifiedCopy]| has_g(&view(&w, state("2026-11-12 12:00", w.now), read_live(), c));
    assert!(run(&[]), "no copy at all: only an acknowledgement clears it");
    assert!(run(&[copy("R", true, None, None)]), "a plain scan stamps a new scan time and reads nothing: no rehash time, nothing cleared");
    assert!(run(&[copy("R", true, Some(g - 3_600), Some(g - 60))]), "a rehash from before the failed write proves nothing about it");
    assert!(!run(&[copy("R", true, Some(g + 60), Some(g + 1_860))]), "a full rehash that began after the last failed write clears it");
}

#[test]
fn a_drop_during_a_rehash_is_not_proven_by_the_rehash_ending_after_it() {
    let w = world();
    let g = latest_g(&w);
    // the rehash began before the failed write and ended after it: the files read first may have been read before the write failed
    let during = copy("R", true, Some(g - 900), Some(g + 900));
    assert!(has_g(&view(&w, state("2026-11-12 12:00", w.now), read_live(), &[during])), "started before the event: not cleared, whatever it ended");
    // began exactly at the event: not after it
    let same = copy("R", true, Some(g), Some(g + 1_800));
    assert!(has_g(&view(&w, state("2026-11-12 12:00", w.now), read_live(), &[same])));
}

#[test]
fn every_copy_on_the_drive_must_have_been_rehashed_and_a_single_copy_tier_never_clears() {
    let w = world();
    let g = latest_g(&w);
    let late = |hashed: bool| copy("R", hashed, Some(g + 60), Some(g + 600));
    let run = |c: &[VerifiedCopy]| has_g(&view(&w, state("2026-11-12 12:00", w.now), read_live(), c));
    assert!(run(&[late(true), copy("R", true, None, None)]), "one of two copies never rehashed");
    assert!(!run(&[late(true), late(true)]));
    assert!(run(&[late(false)]), "a tier that is not hashed has nothing to prove it with");
    let bad = VerifiedCopy { good: false, ..late(true) };
    assert!(run(&[bad]), "a copy that did not verify clears nothing");
    let f = view(&w, state("2026-11-12 12:00", w.now), read_live(), &[copy("R", true, None, None)]);
    let t = &f.findings.iter().find(|f| f.code == Code::FailedWrites && f.drive == "Media SSD").unwrap().text;
    assert!(t.contains("full rehash") && t.contains("a plain scan does not count"), "{t}");
}

#[test]
fn guard_copies_become_rehash_times_and_a_missing_one_stays_missing() {
    let set: GuardSet = serde_json::from_str(
        r#"{"name":"A","wanted":2,"copies":[{"drive":{"letter":"r"},"scannedAt":1.0,"rehashStartedAt":1000.5,"rehashedAt":2800.0,"good":true},{"drive":{"letter":"j"},"scannedAt":5,"rehashStartedAt":null,"good":true},{"drive":null,"ageDays":"x"},"junk"]}"#,
    )
    .unwrap();
    let single: GuardSet = serde_json::from_str(r#"{"name":"B","wanted":1,"copies":[{"drive":{"letter":"m"},"rehashStartedAt":9,"good":true}]}"#).unwrap();
    let c = verified_copies(&[set, single]);
    assert_eq!(c.len(), 3, "a copy that cannot be understood is left out, the set is kept");
    assert_eq!((c[0].letter.as_str(), c[0].rehash_started_epoch, c[0].rehashed_epoch, c[0].hashed), ("R", Some(1000), Some(2800), true));
    assert_eq!((c[1].letter.as_str(), c[1].rehash_started_epoch, c[1].rehashed_epoch), ("J", None, None), "scannedAt is not a rehash");
    assert!(!c[2].hashed, "a set that wants one copy is not hashed");
}

#[test]
fn disk_51_is_worded_as_a_paging_error_and_never_as_a_failed_write_on_its_own() {
    let w = world();
    // disk 51 alone, tied to R by a disk number read at once: no failed write, so no failed-writes finding
    let mut e = ev(1, "2026-11-12 16:05:00", "disk", 51, &[r"\Device\Harddisk3\DR3"]);
    attribute_new(std::slice::from_mut(&mut e), &[], &w.dir, at("2026-11-12 16:06:00"));
    let v = view(&World { events: vec![e.clone()], ..world() }, state("2026-11-12 12:00", w.now), read_live(), &[]);
    assert!(code_of(&v, Code::FailedWrites).is_empty(), "{:?}", v.findings);
    // with a failed write on R in the same ledger the paging errors are named for what they are
    let mut f = ev(2, "2026-11-12 16:05:01", "Ntfs", 50, &[r"R:\$Mft"]);
    attribute_new(std::slice::from_mut(&mut f), &[], &w.dir, at("2026-11-12 16:06:00"));
    let v = view(&World { events: vec![e, f], ..world() }, state("2026-11-12 12:00", w.now), read_live(), &[]);
    let t = &code_of(&v, Code::FailedWrites)[0].text;
    assert!(t.contains("Also 1 paging error(s) (disk 51: an error on a read or a write)") && t.contains("(1 event(s): Ntfs 50;"), "{t}");
}

// ------------------------------------------------------------------------------------------------------------------------------------------- letters are not trusted across time

fn w_1022() -> World {
    World { events: load(EVENTS_1022), now: at("2026-11-12 16:10"), ..world() }
}

#[test]
fn the_ntfs_140_of_2026_10_22_names_the_drive_it_names_and_the_serial_in_it_is_the_old_docks() {
    // the payload says TOSHIBA HDWD110 with serial 0000000000000. The model is the Backup HDD's (L:), M: is a WDC WD10EZEX; the serial is the old dock's bridge serial, which Windows reports for every disk
    // in that dock (the drive inventory lists it as a bridge serial), so it names the dock and no drive.
    let w = w_1022();
    let ctx = Ctx::new(&w.events);
    let e140: Vec<&LedgerEvent> = w.events.iter().filter(|e| e.id == 140).collect();
    assert_eq!(e140.len(), 3);
    assert_eq!(e140[0].device_model(), Some(("TOSHIBA".to_string(), "HDWD110".to_string())));
    for e in &e140 {
        let a = attribute(e, &w.dir, &ctx, w.now);
        assert_eq!(a.who.len(), 1, "{a:?}");
        assert_eq!((a.who[0].name.as_str(), a.who[0].id.as_str()), ("Backup HDD", "l"));
        assert!(a.who[0].by.contains("volume L: and the model the event names (TOSHIBA HDWD110)"), "{}", a.who[0].by);
        assert!(!a.who[0].confirmed, "read three weeks later");
    }
    let v = view(&w, state("2026-11-12 12:00", w.now), read_live(), &[]);
    let names: Vec<&str> = code_of(&v, Code::FailedWrites).iter().map(|f| f.drive.as_str()).collect();
    assert_eq!(names, ["Backup HDD"], "and no other drive");
}

#[test]
fn a_drive_whose_serial_is_the_old_docks_bridge_serial_is_not_chosen_by_it() {
    let mut w = w_1022();
    w.drives.push(drive("Decoy", "decoy", &["Q"], OLD_BRIDGE, "online", None, None));
    w.dir = Directory::build(&w.drives, &live());
    let ctx = Ctx::new(&w.events);
    let e = w.events.iter().find(|e| e.id == 140).unwrap();
    assert_eq!(
        attribute(e, &w.dir, &ctx, w.now).who[0].name,
        "Backup HDD",
        "the model and the letter agree; a serial that a bridge reports for every disk decides nothing"
    );
}

#[test]
fn a_failed_write_that_names_only_a_volume_number_is_joined_to_a_letter_by_the_same_start() {
    let w = w_1022();
    let ctx = Ctx::new(&w.events);
    let e50: Vec<&LedgerEvent> = w.events.iter().filter(|e| e.id == 50).collect();
    assert_eq!(e50.len(), 6);
    assert!(e50.iter().all(|e| e.letter().is_none() && e.volume() == Some(63)));
    for e in e50 {
        let a = attribute(e, &w.dir, &ctx, w.now);
        assert_eq!(a.who.len(), 1, "{a:?}");
        assert_eq!(a.who[0].name, "Backup HDD");
        assert!(a.who[0].by.contains("joined through \\Device\\HarddiskVolume63"), "{}", a.who[0].by);
    }
    let v = view(&w, state("2026-11-12 12:00", w.now), read_live(), &[]);
    let f = &code_of(&v, Code::FailedWrites)[0];
    assert!(f.text.contains("9 event(s): Microsoft-Windows-Ntfs 140, Ntfs 50"), "{}", f.text);
}

#[test]
fn a_volume_number_is_not_joined_across_a_start_or_after_ten_minutes() {
    let w = w_1022();
    let mut events = w.events.clone();
    // a start between the Ntfs 140 and a later Ntfs 50 of the same number: the number means another volume
    let later = |t: &str, rid: i64| ev(rid, t, "Ntfs", 50, &[r"\Device\HarddiskVolume63\x"]);
    events.push(boot(900_001, "2026-10-22 17:35:00"));
    events.push(later("2026-10-22 17:36:00", 900_002));
    let ctx = Ctx::new(&events);
    let a = attribute(events.last().unwrap(), &w.dir, &ctx, w.now);
    assert!(a.who.is_empty() && a.unresolved.as_ref().is_some_and(|u| u.volume == "\\Device\\HarddiskVolume63"), "{a:?}");
    // the same session but eleven minutes later than any Ntfs 140
    let mut events = w.events.clone();
    events.push(later("2026-10-22 17:40:44", 900_003));
    let ctx = Ctx::new(&events);
    assert!(attribute(events.last().unwrap(), &w.dir, &ctx, w.now).who.is_empty());
}

#[test]
fn failed_writes_on_a_volume_that_cannot_be_tied_to_a_drive_are_a_finding_and_not_skipped() {
    let w = w_1022();
    // only the Ntfs 50 events: nothing says which letter the volume had
    let events: Vec<LedgerEvent> = w.events.iter().filter(|e| e.id == 50).cloned().collect();
    let v = view(&World { events, ..w_1022() }, state("2026-11-12 12:00", w.now), read_live(), &[]);
    let f = code_of(&v, Code::FailedWrites);
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].drive_id.is_empty() && f[0].subject.starts_with("failed-writes:"), "{:?}", f[0]);
    assert!(f[0].text.contains("on a volume that could not be tied to a drive") && f[0].text.contains("only an acknowledgement clears this"), "{}", f[0].text);
    assert!(f[0].text.contains("6 event(s)"), "{}", f[0].text);
}

#[test]
fn a_letter_that_the_event_contradicts_is_voided_and_never_carried_over() {
    // L: is held by the archive drive now, and the Ntfs 140 says it was a TOSHIBA HDWD110: the Backup HDD, which is connected under another letter
    let mut w = w_1022();
    w.drives = vec![
        with_model(drive("Backup HDD", "l", &["E"], "95TEST0AT", "offline", None, None), "TOSHIBA HDWD110"),
        with_model(drive("Archive HDD", "k", &["L"], "WD-WXTEST00004U", "any", None, None), "WDC WD10EZEX"),
    ];
    w.dir = Directory::build(&w.drives, &[]);
    let ctx = Ctx::new(&w.events);
    let e = w.events.iter().find(|e| e.id == 140).unwrap();
    let a = attribute(e, &w.dir, &ctx, w.now);
    assert_eq!(a.who.len(), 1);
    assert_eq!(a.who[0].name, "Backup HDD", "by the model the event names");
    assert!(a.who[0].by.contains("L: is held by another drive now") && !a.who[0].confirmed, "{:?}", a.who[0]);
    // and with no drive of that model connected at all, the letter's present holder is not blamed: it is unresolved
    w.drives.remove(0);
    w.dir = Directory::build(&w.drives, &[]);
    let a = attribute(e, &w.dir, &ctx, w.now);
    assert!(a.who.is_empty(), "{a:?}");
    let u = a.unresolved.expect("said as such");
    assert!(u.volume.starts_with("L: (TOSHIBA HDWD110)") && u.why.contains("WDC WD10EZEX"), "{u:?}");
    let v = view(&w, state("2026-11-12 12:00", w.now), read_live(), &[]);
    let f = code_of(&v, Code::FailedWrites);
    assert!(f.iter().all(|f| f.drive != "Archive HDD"), "the letter's present holder is not blamed: {f:?}");
    assert!(f.iter().any(|f| f.text.contains("could not be tied to a drive")), "{f:?}");
}

#[test]
fn a_tie_stored_when_the_letter_meant_another_drive_does_not_stand_at_read_time() {
    // a ledger line frozen at capture: the letter then named the archive drive; derived again from the raw event against the drives now, it is the Backup HDD
    let w = w_1022();
    let mut stored = w.events.iter().find(|e| e.id == 140).unwrap().clone();
    stored.captured = stored.epoch + 30;
    stored.who = vec![Who { id: "k".into(), name: "Archive HDD".into(), by: "volume L:".into(), confirmed: true }];
    let v = view(&World { events: vec![stored], ..w_1022() }, state("2026-11-12 12:00", w.now), read_live(), &[]);
    let f = code_of(&v, Code::FailedWrites);
    assert_eq!(f.iter().map(|f| f.drive.as_str()).collect::<Vec<_>>(), ["Backup HDD"]);
    // a stored tie that agrees keeps its confirmation
    let mut agrees = w.events.iter().find(|e| e.id == 140).unwrap().clone();
    agrees.captured = agrees.epoch + 30;
    agrees.who = vec![Who { id: "l".into(), name: "Backup HDD".into(), by: "volume L:".into(), confirmed: true }];
    let v = view(&World { events: vec![agrees], ..w_1022() }, state("2026-11-12 12:00", w.now), read_live(), &[]);
    assert!(code_of(&v, Code::FailedWrites)[0].text.contains("confirmed"), "{}", code_of(&v, Code::FailedWrites)[0].text);
}

/// The drives of `pc()` with R and M swapped between the Media SSD and the Archive HDD.
fn swapped_world(events: Vec<LedgerEvent>) -> World {
    let mut drives = pc();
    for d in drives.iter_mut() {
        match d.name.as_str() {
            "Media SSD" => d.letters = vec!["M".to_string()],
            "Archive HDD" => d.letters = vec!["R".to_string()],
            _ => {}
        }
    }
    let dir = Directory::build(&drives, &[]);
    World { events, drives, dir, now: at("2026-11-12 16:10") }
}

/// An Ntfs 50 on R: (a letter and nothing else about the device), kept by a capture `after` seconds later with the tie made then.
fn kept_failed_write_on_r(after: i64) -> LedgerEvent {
    let mut e = ev(900, "2026-11-12 15:00:00", "Ntfs", 50, &[r"R:\$Mft"]);
    e.captured = e.epoch + after;
    let w = world();
    e.who = attribute(&e, &w.dir, &Ctx::new(std::slice::from_ref(&e)), e.captured).who;
    e
}

#[test]
fn a_confirmed_tie_of_a_letter_only_failed_write_stands_when_the_letters_move() {
    let e = kept_failed_write_on_r(30);
    assert_eq!((e.who[0].name.as_str(), e.who[0].confirmed), ("Media SSD", true), "{:?}", e.who);
    let w = swapped_world(vec![e]);
    let v = view(&w, state("2026-11-12 16:00", w.now), read_live(), &[]);
    let f = code_of(&v, Code::FailedWrites);
    assert_eq!(f.iter().map(|f| f.drive.as_str()).collect::<Vec<_>>(), ["Media SSD"], "the drive it was read on, not today's holder of R:: {f:?}");
    // so a rehash of what is on R: now (the Archive HDD) does not clear it, and one of the drive it happened on does
    let g = at("2026-11-12 15:00:00");
    let run = |c: &[VerifiedCopy]| {
        code_of(&view(&w, state("2026-11-12 16:00", w.now), read_live(), c), Code::FailedWrites).iter().any(|f| f.drive == "Media SSD")
    };
    assert!(run(&[copy("R", true, Some(g + 60), Some(g + 600))]), "a rehash of another drive's copies proves nothing about this one");
    assert!(!run(&[copy("M", true, Some(g + 60), Some(g + 600))]), "a rehash of the Media SSD's copies, now on M:, clears it");
}

#[test]
fn an_unconfirmed_tie_of_a_letter_only_failed_write_that_the_letter_now_contradicts_is_unresolved() {
    let e = kept_failed_write_on_r(3_600);
    assert_eq!((e.who[0].name.as_str(), e.who[0].confirmed), ("Media SSD", false), "{:?}", e.who);
    let w = swapped_world(vec![e.clone()]);
    let v = view(&w, state("2026-11-12 16:00", w.now), read_live(), &[]);
    let f = code_of(&v, Code::FailedWrites);
    assert!(f.iter().all(|f| f.drive.is_empty()), "neither the drive it was read on nor today's holder is blamed: {f:?}");
    assert!(f.iter().any(|f| f.text.contains("could not be tied to a drive")), "{f:?}");
    // while the letter still names the same drive, the unconfirmed tie stands as it was
    let same = World { events: vec![e], ..world() };
    let v = view(&same, state("2026-11-12 16:00", same.now), read_live(), &[]);
    assert!(code_of(&v, Code::FailedWrites).iter().any(|f| f.drive == "Media SSD"), "{:?}", v.findings);
}

// ------------------------------------------------------------------------------------------------------------------------------------------- power-on hours

#[test]
fn a_dock_that_gained_fewer_hours_than_a_drive_on_its_own_power_is_one_information_line_and_no_warning() {
    let w = world();
    let v = kept_view(&w);
    let lag = code_of(&v, Code::PowerHoursLag);
    assert_eq!(lag.len(), 1, "{lag:?}");
    assert_eq!((lag[0].level.as_str(), lag[0].subject.as_str()), ("info", "hours-enclosure"));
    assert!(lag[0].text.contains("at most 368 h") && lag[0].text.contains("Archive HDD (not in the dock) gained 405 h"), "{}", lag[0].text);
    assert_eq!(lag[0].value, Some(37.0));
}

#[test]
fn a_pc_that_was_off_slows_every_drive_alike_and_is_not_a_finding() {
    let mut w = world();
    let (now, then) = ("2026-11-12 15:32", "2026-10-26 19:04");
    w.drives = vec![
        drive("A", "a", &["R"], BRIDGE, "online", Some((1368, now)), Some((1000, then))),
        drive("B", "b", &["J"], BRIDGE, "online", Some((2368, now)), Some((2000, then))),
        drive("C", "c", &["C"], "X", "online", Some((3368, now)), Some((3000, then))),
    ];
    w.dir = Directory::build(&w.drives, &live());
    let v = kept_view(&w);
    assert!(!v.findings.iter().any(|f| f.code == Code::PowerHoursLag), "{:?}", v.findings);
}

#[test]
fn drives_in_one_dock_that_gained_different_hours_are_reported() {
    let mut w = world();
    let (now, then) = ("2026-11-12 15:32", "2026-10-26 19:04");
    w.drives = vec![
        drive("A", "a", &["R"], BRIDGE, "online", Some((1368, now)), Some((1000, then))),
        drive("B", "b", &["J"], BRIDGE, "online", Some((2404, now)), Some((2000, then))),
        drive("M", "k", &["M"], "own", "online", Some((3404, now)), Some((3000, then))),
    ];
    w.dir = Directory::build(&w.drives, &live());
    let v = kept_view(&w);
    let d = v.findings.iter().find(|f| f.subject == "hours-diverge").expect("A gained 368 and B 404 in the same dock");
    assert_eq!(d.level, "warn");
    assert!(d.text.contains("A 368 h") && d.text.contains("B 404 h"), "{}", d.text);
    assert!(!v.findings.iter().any(|f| f.subject == "hours-enclosure"), "the dock's best drive kept the clock as well as M did");
}

#[test]
fn a_quiet_log_with_a_kept_ledger_has_no_incident_and_says_since_when() {
    let mut w = World { events: Vec::new(), ..world() };
    w.drives = vec![drive("R", "g", &["R"], BRIDGE, "online", None, None)];
    w.dir = Directory::build(&w.drives, &live());
    let v = kept_view(&w);
    assert_eq!((v.state.as_str(), v.incidents_14d, v.incidents_24h), ("kept", 0, 0));
    assert!(v.findings.is_empty(), "{:?}", v.findings);
    assert!(v.covered_from.as_deref().is_some_and(|c| c.starts_with("2026-10-28")));
    // where the history begins is the System log's start; the shorter Kernel-PnP logs (whole dock or one drive) are said to begin later
    assert!(
        v.detail.contains("the start of the System log") && v.detail.contains("the Kernel-PnP logs") && v.detail.contains("may begin later"),
        "{}",
        v.detail
    );
}

#[test]
fn a_power_loss_is_listed_and_is_not_a_drop() {
    let w = world();
    let all = incidents(&w.events, &w.dir, &dock(), w.now);
    let p: Vec<&Incident> = all.iter().filter(|i| i.scope == Scope::HostPower).collect();
    assert_eq!(p.len(), 7, "Kernel-Power 41 seven times since 2026-10-28");
    let v = kept_view(&w);
    assert!(v.incidents.iter().all(|i| i.scope != Scope::HostPower), "the PC losing power is not the dock dropping");
}

#[test]
fn an_incident_never_lists_a_drive_as_hit_unless_an_event_named_it() {
    let w = world();
    let all = incidents(&w.events, &w.dir, &dock(), w.now);
    // 2026-11-09 21:39: events name R only, and the dock's front end was removed: the whole dock, with R named by letter and the others listed as "behind the removed dock"
    let i = incident_at(&all, "2026-11-09 21:39:35");
    let g = i.drives.iter().find(|a| a.name == "Media SSD").unwrap();
    assert!(g.by.contains("volume R:") && !g.inferred, "{g:?}");
    assert!(i.drives.iter().all(|a| a.name != "Archive HDD"), "the old dock's drive is not behind this dock");
    let j = i.drives.iter().find(|a| a.name == "Games SSD").unwrap();
    assert_eq!((j.by.as_str(), j.confirmed, j.inferred), ("membership of the removed dock as it is listed now", false, true));
}

#[test]
fn the_kernel_pnp_events_of_other_devices_are_not_kept() {
    assert!(!keeps("Microsoft-Windows-Kernel-PnP", 1010, &["SWD\\DAFUPnPProvider\\uuid:1".to_string()]));
    assert!(!keeps("disk", 999, &[]));
    assert!(keeps("disk", 153, &[]));
    assert!(keeps("User32", 1074, &[]) && keeps("Microsoft-Windows-Kernel-Power", 107, &[]), "sleep, resume and shutdown are kept");
}

#[test]
fn one_disk_showing_up_again_with_nothing_else_is_a_plug_in_and_two_are_the_dock_coming_back() {
    let w = world();
    let lone = vec![reenum(1, "2026-11-12 10:00:00", 5)];
    assert!(incidents(&lone, &w.dir, &dock(), w.now).is_empty(), "a plugged-in disk is not a drop");
    let two = vec![reenum(1, "2026-11-12 10:00:00", 5), reenum(2, "2026-11-12 10:00:02", 6)];
    let found = incidents(&two, &w.dir, &dock(), w.now);
    assert_eq!(
        (found.len(), found[0].scope),
        (1, Scope::DockReturn),
        "two disks coming back together without a restart: the dock came back, which is not a drop"
    );
}

#[test]
fn a_manual_dock_off_and_on_many_times_is_never_a_pattern() {
    let w = world();
    let mut events = Vec::new();
    for (n, day) in (1..=6).enumerate() {
        let t = |s: i64| format!("2026-11-{:02} 10:00:{:02}", 6 + day, s);
        events.push(reenum(10 * n as i64 + 1, &t(0), 4));
        events.push(reenum(10 * n as i64 + 2, &t(1), 5));
        events.push(reenum(10 * n as i64 + 3, &t(2), 6));
    }
    let v = view(&World { events, ..world() }, state("2026-11-12 12:00", w.now), read_live(), &[]);
    assert_eq!((v.incidents_14d, v.whole_14d), (0, 0));
    assert_eq!(v.by_scope_14d.get("dock-return"), Some(&6));
    assert!(code_of(&v, Code::DockDropsRepeated).is_empty() && code_of(&v, Code::DropRecent).is_empty(), "{:?}", v.findings);
}

// ------------------------------------------------------------------------------------------------------------------------------------------- reading the logs: where to start

fn plan(chan: &str, have: Option<Cursor>, bounds: Option<(i64, i64)>, current: bool) -> ReadPlan {
    plan_read(chan, have.as_ref(), bounds.map(|(oldest, newest)| Bounds { oldest, newest }), current, 1_000, "2026-11-12T16:00:00")
}

#[test]
fn a_log_that_was_cleared_is_read_again_from_its_start_and_says_so() {
    let c = Cursor { kept_max: 500, read_through: 520 };
    let p = plan("System", Some(c), Some((1, 40)), true);
    assert_eq!(p.after, None, "the cursor is ahead of the log: everything it holds is new");
    let n = p.note.expect("a reset is reported");
    assert_eq!((n.kind.as_str(), n.chan.as_str()), ("reset", "System"));
    assert!(n.detail.contains("newest record is 40") && n.detail.contains("record 520 had been read"), "{}", n.detail);
    // the same for the two Kernel-PnP logs, and for a log that is empty now
    for chan in [CHAN_PNP_CONFIG, CHAN_PNP_DEVICES] {
        assert_eq!(plan(chan, Some(c), Some((1, 9)), true).note.unwrap().kind, "reset");
        assert_eq!(plan(chan, Some(c), None, true).note.unwrap().kind, "reset");
    }
}

#[test]
fn an_empty_log_is_not_a_reset_when_nothing_was_ever_read_from_it() {
    let p = plan(CHAN_PNP_CONFIG, None, None, true);
    assert_eq!((p.after, p.note), (None, None));
    let p = plan(CHAN_PNP_CONFIG, Some(Cursor::default()), None, true);
    assert_eq!((p.after, p.note), (None, None));
}

#[test]
fn events_that_rolled_off_before_they_were_read_are_a_gap_for_every_log_and_whatever_the_age() {
    let c = Cursor { kept_max: 100, read_through: 150 };
    for chan in [CHAN_SYSTEM, CHAN_PNP_CONFIG, CHAN_PNP_DEVICES] {
        let p = plan(chan, Some(c), Some((200, 400)), true);
        assert_eq!(p.after, Some(150), "reading goes on after what was read through");
        let n = p.note.unwrap_or_else(|| panic!("{chan}: no gap said"));
        assert_eq!(n.kind, "gap");
        assert!(n.detail.contains("49 record(s) rolled off"), "{}", n.detail);
    }
    // the log reaching back to the next record: nothing lost; unknown read-through (a ledger from before the field): nothing claimed
    assert!(plan("System", Some(c), Some((151, 400)), true).note.is_none());
    assert!(plan("System", Some(Cursor { kept_max: 100, read_through: 0 }), Some((200, 400)), true).note.is_none());
}

#[test]
fn a_ledger_written_under_older_queries_is_read_from_the_start_once_without_a_complaint() {
    let c = Cursor { kept_max: 100, read_through: 150 };
    let p = plan("System", Some(c), Some((1, 400)), false);
    assert_eq!((p.after, p.note), (None, None));
    assert_eq!(plan("System", Some(c), Some((1, 400)), true).after, Some(150));
}

#[test]
fn the_cursors_come_from_what_was_kept_and_what_was_read_through() {
    let mut e = ev(7, "2026-11-12 10:00:00", "disk", 153, &[]);
    e.n = 30;
    e.end_rid = 90;
    let mut s = LedgerState::default();
    s.channels.push(ChannelNote { newest_rid: 120, ..ChannelNote::new(CHAN_SYSTEM, "read", "") });
    let c = cursors(&[e], Some(&s));
    assert_eq!(c[CHAN_SYSTEM], Cursor { kept_max: 90, read_through: 120 });
    assert_eq!(c[CHAN_SYSTEM].have(), 120);
}

#[test]
fn a_record_id_handed_out_again_by_a_cleared_log_is_a_new_event() {
    let a = ev(5, "2026-11-01 10:00:00", "disk", 153, &[]);
    let b = ev(5, "2026-11-12 10:00:00", "disk", 153, &[]);
    assert_ne!(a.key(), b.key(), "same log, same record id, another time");
    let ix = LedgerIndex::new(std::slice::from_ref(&a));
    assert!(ix.contains(&a) && !ix.contains(&b));
    let u1 = LedgerEvent::unparsed(CHAN_SYSTEM, 9, 100, "t", "x");
    let u2 = LedgerEvent::unparsed(CHAN_SYSTEM, 9, 900, "t", "x");
    assert_eq!(u1.key(), u2.key(), "an unread event is kept once however often it is found");
}

// ------------------------------------------------------------------------------------------------------------------------------------------- keeping the ledger small

#[test]
fn a_long_run_of_identical_events_collapses_to_its_first_a_counted_line_and_its_last() {
    let mut events: Vec<LedgerEvent> = (0..50).map(|n| ev(100 + n, "2026-11-12 10:00:00", "disk", 51, &[r"\Device\Harddisk7\DR12"])).collect();
    for (n, e) in events.iter_mut().enumerate() {
        e.epoch += n as i64;
    }
    let other = ev(200, "2026-11-12 10:00:30", "disk", 153, &[r"\Device\Harddisk3\DR3"]);
    events.push(other.clone());
    let (out, stats) = compact(events.clone());
    assert_eq!((stats.runs, stats.collapsed, stats.before, stats.after), (1, 48, 51, 4), "{stats:?}");
    assert_eq!((out[0].rid, out[0].n), (100, 0), "the first stays a raw event");
    assert_eq!((out[1].rid, out[1].n, out[1].end_rid), (101, 48, 148));
    assert_eq!((out[2].rid, out[2].n), (149, 0), "the last stays a raw event");
    assert!(out.contains(&other), "a different event is untouched");
    // the counts survive, in the incident
    let w = world();
    let before = incidents(&events, &w.dir, &dock(), w.now);
    let after = incidents(&out, &w.dir, &dock(), w.now);
    assert_eq!((before[0].counts.clone(), before[0].events), (after[0].counts.clone(), after[0].events));
    assert_eq!(after[0].counts["disk 51"], 50);
    // reading the logs again does not bring the collapsed events back
    let ix = LedgerIndex::new(&out);
    assert!(events.iter().all(|e| ix.contains(e)), "every event of the run is still known");
    assert!(!ix.contains(&ev(120, "2026-11-12 10:00:20", "disk", 51, &[r"\Device\Harddisk8\DR12"])), "a different device inside the stretch is not");
    // a run of less than the minimum is left alone, and compacting twice changes nothing more
    assert_eq!(compact(events[..10].to_vec()).1.runs, 0);
    assert_eq!(compact(out.clone()).1.runs, 0);
}

#[test]
fn counts_from_a_hand_damaged_line_saturate_and_never_overflow() {
    // two lines that each claim the largest count a line can hold: a failed write on G, and a compacted run of resets
    let mut a = ev(900, "2026-11-12 15:00:00", "Ntfs", 50, &[r"G:\$Mft"]);
    a.n = u32::MAX;
    let mut b = ev(901, "2026-11-12 15:00:01", "Ntfs", 50, &[r"G:\$Mft"]);
    b.n = u32::MAX;
    let mut c = ev(902, "2026-11-12 15:00:02", "disk", 153, &[r"\Device\Harddisk3\DR3"]);
    c.n = u32::MAX;
    let mut d = ev(903, "2026-11-12 15:00:03", "disk", 153, &[r"\Device\Harddisk3\DR3"]);
    d.n = u32::MAX;
    let w = World { events: vec![a.clone(), b.clone(), c, d], ..world() };
    let v = view(&w, state("2026-11-12 16:00", w.now), read_live(), &[]);
    let f = code_of(&v, Code::FailedWrites);
    assert!(f.iter().any(|f| f.text.contains(&format!("{} event(s)", u32::MAX))), "the count stops at the largest it can hold: {f:?}");
    let all = incidents(&w.events, &w.dir, &dock(), w.now);
    assert!(all.iter().any(|i| i.counts.values().any(|n| *n == u32::MAX)), "{all:?}");
    // compacting such lines does not overflow either
    let run: Vec<LedgerEvent> = (0..25)
        .map(|n| {
            let mut e = ev(1_000 + n, "2026-11-12 10:00:00", "disk", 51, &[r"\Device\Harddisk7\DR12"]);
            e.epoch += n;
            e.n = u32::MAX;
            e
        })
        .collect();
    let (out, _) = compact(run);
    assert_eq!(out[1].n, u32::MAX);
}

#[test]
fn after_a_log_clear_a_compacted_stretch_does_not_swallow_new_events_with_its_old_record_ids() {
    // 25 identical events, one a second, compacted to its first, a counted line for rid 101 to 123, and its last
    let events: Vec<LedgerEvent> = (0..25)
        .map(|n| {
            let mut e = ev(100 + n, "2026-11-01 10:00:00", "disk", 153, &[r"\Device\Harddisk3\DR3"]);
            e.epoch += n;
            e
        })
        .collect();
    let (out, stats) = compact(events.clone());
    assert_eq!(stats.runs, 1);
    let ix = LedgerIndex::new(&out);
    assert!(events.iter().all(|e| ix.contains(e)), "the stretch still knows every event it counts");
    // the log is cleared and starts over: record ids 105 and 106 are handed out again, eleven days later
    let new =
        [ev(105, "2026-11-12 10:00:00", "disk", 153, &[r"\Device\Harddisk3\DR3"]), ev(106, "2026-11-12 10:00:01", "disk", 153, &[r"\Device\Harddisk3\DR3"])];
    assert!(new.iter().all(|e| !ix.contains(e)), "an event from another time is a new event, whatever its record id");
}

#[test]
fn the_incident_of_the_real_dock_does_not_change_when_the_ledger_is_compacted() {
    let w = world();
    let (out, stats) = compact(w.events.clone());
    let a = incidents(&w.events, &w.dir, &dock(), w.now);
    let b = incidents(&out, &w.dir, &dock(), w.now);
    assert_eq!(a.len(), b.len(), "{stats:?}");
    for (x, y) in a.iter().zip(&b) {
        assert_eq!((x.scope, x.start_epoch, x.end_epoch, &x.counts, x.events), (y.scope, y.start_epoch, y.end_epoch, &y.counts, y.events));
    }
}
