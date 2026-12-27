//! The notification planner on a fixed clock: who is told, when, and what holds a telling back. Every rule has a test that fails when the rule is broken.
use jbod_core::notify::*;
use jbod_core::types::Code;

const H: i64 = 3_600;
const D: i64 = 86_400;
/// 10:00 on some day: after the 09:00 digest gate, with local time equal to real time so the tests read as wall-clock times.
const T0: i64 = 20_000 * D + 10 * H;

fn issue(code: Code, level: &str, subject: &str, drive: &str, value: Option<f64>) -> Issue {
    Issue::new(code, level, subject, drive, &format!("id-{drive}"), &format!("{code:?} of {drive}"), value)
}

fn t1(drive: &str) -> Issue {
    issue(Code::CounterRose, "warn", "crc", drive, Some(7.0))
}

fn t2(drive: &str) -> Issue {
    issue(Code::TemperatureHigh, "warn", "temp", drive, Some(61.0))
}

fn run(issues: &[Issue], acks: &Acks, state: &NotifyState, now: i64) -> Plan {
    plan(issues, acks, state, now, now)
}

/// Run every `step` seconds for `span` seconds, marking each toast and digest as delivered; returns the offsets (in seconds from the start) at which something was told.
fn told_at(issues: &[Issue], step: i64, span: i64) -> (Vec<i64>, Vec<i64>) {
    let (mut state, acks) = (NotifyState::default(), Acks::default());
    let (mut toasts, mut digests) = (Vec::new(), Vec::new());
    let mut t = 0;
    while t <= span {
        let p = run(issues, &acks, &state, T0 + t);
        state = p.next.clone();
        if !p.to_toast.is_empty() {
            toasts.push(t);
            mark_notified(&mut state, p.to_toast.iter().map(|i| i.key.clone()), T0 + t);
        }
        if !p.digest.is_empty() {
            digests.push(t);
            mark_notified(&mut state, p.digest.iter().map(|i| i.key.clone()), T0 + t);
            mark_digest(&mut state, T0 + t);
        }
        t += step;
    }
    (toasts, digests)
}

#[test]
fn a_tier_one_issue_is_told_at_once_after_4_h_then_daily_for_3_days_then_at_2_4_and_8_days_then_weekly() {
    let (toasts, digests) = told_at(&[t1("A")], H, 30 * D);
    let hours: Vec<i64> = toasts.iter().map(|t| t / H).collect();
    // 0, +4, +24, +24, +24, +48, +96, +168, +168 ...
    assert_eq!(&hours[..9], [0, 4, 28, 52, 76, 124, 220, 388, 556], "{hours:?}");
    assert!(digests.is_empty(), "a tier one issue never waits for a digest");
}

#[test]
fn a_tier_two_issue_waits_for_the_digest_and_its_reminders_thin_out_then_stop() {
    let (toasts, digests) = told_at(&[t2("A")], D, 200 * D);
    assert!(toasts.is_empty(), "tier two never toasts by itself");
    let days: Vec<i64> = digests.iter().map(|t| t / D).collect();
    assert_eq!(days, [0, 1, 3, 7, 15, 31, 63], "told on first sight, then at 1, 2, 4, 8, 16 and 32 days, then it stops interrupting");
}

#[test]
fn the_digest_waits_for_nine_in_the_morning_and_goes_once_a_day() {
    let day = 20_000 * D;
    let early = plan(&[t2("A")], &Acks::default(), &NotifyState::default(), day + 8 * H, day + 8 * H);
    assert!(early.digest.is_empty());
    assert_eq!(early.suppressed[0].1, Why::DigestNotDue);
    let open = plan(&[t2("A")], &Acks::default(), &NotifyState::default(), day + 9 * H, day + 9 * H);
    assert_eq!(open.digest.len(), 1, "09:00 sharp is open");
    // one digest took the first issue; a second issue that appears later the same day waits for tomorrow
    let mut state = open.next.clone();
    mark_notified(&mut state, [open.digest[0].key.clone()], day + 9 * H);
    mark_digest(&mut state, day + 9 * H);
    let later = plan(&[t2("A"), t2("B")], &Acks::default(), &state, day + 15 * H, day + 15 * H);
    assert!(later.digest.is_empty(), "already sent today");
    let next_day = plan(&[t2("A"), t2("B")], &Acks::default(), &state, day + D + 9 * H, day + D + 9 * H);
    let names: Vec<&str> = next_day.digest.iter().map(|i| i.drive.as_str()).collect();
    assert_eq!(names, ["A", "B"], "B is new, and A's first reminder is due exactly a day after it was told: both go in the one digest");
}

#[test]
fn several_tier_two_issues_share_one_digest() {
    let p = run(&[t2("A"), t2("B"), t2("C")], &Acks::default(), &NotifyState::default(), T0);
    assert_eq!(p.digest.len(), 3);
    assert!(p.to_toast.is_empty());
}

#[test]
fn a_standing_condition_is_never_told() {
    let standing = issue(Code::OverGuardrail, "warn", "", "A", Some(97.0));
    let (toasts, digests) = told_at(std::slice::from_ref(&standing), D, 30 * D);
    assert!(toasts.is_empty() && digests.is_empty());
    assert_eq!(run(&[standing], &Acks::default(), &NotifyState::default(), T0).suppressed[0].1, Why::Standing);
}

#[test]
fn a_failure_or_an_alert_is_tier_one_whatever_its_code() {
    assert_eq!(tier_of(Code::SmartStale, "warn"), Tier::T2);
    assert_eq!(tier_of(Code::SmartStale, "fail"), Tier::T1);
    assert_eq!(tier_of(Code::TemperatureHigh, "alert"), Tier::T1);
    assert_eq!(tier_of(Code::BadBlocks, "watch"), Tier::T3);
    assert_eq!(tier_of(Code::ExpectedOnlineMissing, "alert"), Tier::T1);
    assert_eq!(tier_of(Code::CounterRose, "warn"), Tier::T1, "a rising CRC count is told at once even as a warning");
}

#[test]
fn a_drive_expected_online_must_be_missing_in_two_runs_in_a_row_before_it_is_told() {
    let missing = issue(Code::ExpectedOnlineMissing, "alert", "", "A", None);
    let acks = Acks::default();
    let first = run(std::slice::from_ref(&missing), &acks, &NotifyState::default(), T0);
    assert!(first.to_toast.is_empty());
    assert_eq!(first.suppressed[0].1, Why::NotConfirmed);
    // it comes back for one run: the count of runs in a row starts again
    let back = run(&[], &acks, &first.next, T0 + 4 * H);
    let again = run(std::slice::from_ref(&missing), &acks, &back.next, T0 + 8 * H);
    assert!(again.to_toast.is_empty(), "one run again is still only one in a row");
    let second = run(&[missing], &acks, &again.next, T0 + 12 * H);
    assert_eq!(second.to_toast.len(), 1, "two in a row: told");
}

#[test]
fn a_condition_must_be_clear_for_two_runs_before_its_history_resets() {
    let (acks, a) = (Acks::default(), t1("A"));
    let first = run(std::slice::from_ref(&a), &acks, &NotifyState::default(), T0);
    let mut state = first.next.clone();
    mark_notified(&mut state, [a.key.clone()], T0);
    // clear for one run, then back: no fresh telling, it carries on with its own schedule
    let gone1 = run(&[], &acks, &state, T0 + H);
    assert!(gone1.resolved.is_empty());
    let back = run(std::slice::from_ref(&a), &acks, &gone1.next, T0 + 2 * H);
    assert!(back.to_toast.is_empty(), "a flap does not tell again straight away");
    assert_eq!(back.suppressed[0].1, Why::NotDue);
    // clear for two runs: resolved, and a later return is new
    let gone_a = run(&[], &acks, &back.next, T0 + 3 * H);
    let gone_b = run(&[], &acks, &gone_a.next, T0 + 4 * H);
    assert_eq!(gone_b.resolved, std::slice::from_ref(&a.key));
    assert!(gone_b.next.keys.is_empty());
    let fresh = run(&[a], &acks, &gone_b.next, T0 + 5 * H);
    assert_eq!(fresh.to_toast.len(), 1);
}

#[test]
fn only_what_a_channel_delivered_is_marked_so_a_failed_delivery_is_tried_again() {
    let (acks, a, b) = (Acks::default(), t1("A"), t1("B"));
    let p = run(&[a.clone(), b.clone()], &acks, &NotifyState::default(), T0);
    assert_eq!(p.to_toast.len(), 2);
    let mut state = p.next.clone();
    mark_notified(&mut state, [a.key.clone()], T0); // only A got through
    let later = run(&[a, b.clone()], &acks, &state, T0 + 15 * 60);
    let names: Vec<&str> = later.to_toast.iter().map(|i| i.drive.as_str()).collect();
    assert_eq!(names, ["B"], "B was not delivered, so it is due again at the next run; A waits for its 4 h");
}

fn ack_for(issue: &Issue, now: i64, seconds: i64) -> Ack {
    make_ack(issue, now, "now", "later", seconds, "known").unwrap()
}

#[test]
fn an_acknowledgement_holds_back_a_finding_until_it_expires_and_then_it_is_told() {
    let a = t1("A");
    let acks = Acks { acks: vec![ack_for(&a, T0, 7 * D)], ..Default::default() };
    let p = run(std::slice::from_ref(&a), &acks, &NotifyState::default(), T0 + H);
    assert!(p.to_toast.is_empty() && p.acknowledged.len() == 1, "{p:?}");
    let still = run(std::slice::from_ref(&a), &acks, &p.next, T0 + 7 * D - 1);
    assert_eq!(still.acknowledged.len(), 1);
    let expired = run(&[a], &acks, &still.next, T0 + 7 * D);
    assert!(expired.acknowledged.is_empty());
    assert_eq!(expired.to_toast.len(), 1, "an expired acknowledgement does not hide it any longer");
}

#[test]
fn an_acknowledgement_covers_one_finding_and_not_a_different_drive_or_counter() {
    let (a, other_drive) = (t1("A"), t1("B"));
    let other_counter = issue(Code::CounterRose, "warn", "pending", "A", Some(7.0));
    let acks = Acks { acks: vec![ack_for(&a, T0, D)], ..Default::default() };
    let p = run(&[other_drive, other_counter], &acks, &NotifyState::default(), T0);
    assert_eq!(p.to_toast.len(), 2);
    assert!(p.acknowledged.is_empty());
}

#[test]
fn an_acknowledgement_lapses_when_the_number_gets_worse_and_the_finding_is_told_again() {
    let at_seven = issue(Code::CounterRose, "warn", "crc", "A", Some(7.0));
    let acks = Acks { acks: vec![ack_for(&at_seven, T0, 7 * D)], ..Default::default() };
    let same = run(std::slice::from_ref(&at_seven), &acks, &NotifyState::default(), T0 + H);
    assert_eq!(same.acknowledged.len(), 1, "the same number stays acknowledged");
    let lower = issue(Code::CounterRose, "warn", "crc", "A", Some(5.0));
    assert_eq!(run(&[lower], &acks, &same.next, T0 + 2 * H).acknowledged.len(), 1, "a lower number is not worse");
    let worse = issue(Code::CounterRose, "warn", "crc", "A", Some(9.0));
    let mut told = same.next.clone();
    mark_notified(&mut told, [at_seven.key.clone()], T0); // it had been told once before the acknowledgement
    let p = run(std::slice::from_ref(&worse), &acks, &told, T0 + 3 * H);
    assert_eq!(p.to_toast.len(), 1, "a rise past the acknowledged value is told at once, whatever its schedule said");
    assert_eq!(p.reopened, std::slice::from_ref(&worse.key));
    // the caller removes the lapsed acknowledgement; the next run follows the normal schedule instead of reopening for ever
    let mut acks = acks;
    assert_eq!(drop_acks(&mut acks, &p.reopened, T0 + 3 * H), 1);
    let mut after = p.next.clone();
    mark_notified(&mut after, [worse.key.clone()], T0 + 3 * H);
    let next = run(&[worse], &acks, &after, T0 + 4 * H);
    assert!(next.to_toast.is_empty() && next.reopened.is_empty());
}

#[test]
fn a_failure_or_an_alert_cannot_be_acknowledged_and_an_acknowledgement_that_exists_is_ignored() {
    let alert = issue(Code::ExpectedOnlineMissing, "alert", "", "A", None);
    let fail = issue(Code::SmartHealth, "fail", "", "A", None);
    for i in [&alert, &fail] {
        let err = make_ack(i, T0, "now", "later", D, "").unwrap_err();
        assert!(err.contains("cannot be acknowledged"), "{err}");
    }
    // an acknowledgement written by hand into the file does not hide one either
    let forged = Ack { id: fail.id.clone(), key: fail.key.clone(), expires_at_epoch: T0 + D, ..Default::default() };
    let p = run(&[fail], &Acks { acks: vec![forged], ..Default::default() }, &NotifyState::default(), T0);
    assert_eq!(p.to_toast.len(), 1);
    assert!(p.acknowledged.is_empty());
}

#[test]
fn a_standing_condition_has_nothing_to_acknowledge() {
    let standing = issue(Code::BadBlocks, "watch", "realloc", "A", Some(2.0));
    assert!(make_ack(&standing, T0, "now", "later", D, "").unwrap_err().contains("standing condition"));
}

#[test]
fn how_long_an_acknowledgement_lasts_follows_the_caps() {
    assert_eq!(ack_duration(Code::CounterRose, None, false), (7 * D, None), "the default is 7 days");
    assert_eq!(ack_duration(Code::CounterRose, Some(2 * D), false), (2 * D, None));
    let (secs, note) = ack_duration(Code::SourceUnreadable, Some(7 * D), false);
    assert_eq!(secs, 3 * D, "a finding about not seeing is capped at 3 days");
    assert!(note.unwrap().contains("3 days"));
    assert_eq!(ack_duration(Code::SmartMissing, None, true).0, 3 * D, "forever is 3 days for blindness");
    assert_eq!(ack_duration(Code::SmartMissing, None, true).1, None, "asking for the most it allows is not a shortened request");
    assert_eq!(ack_duration(Code::CounterRose, None, true).1, None);
    assert_eq!(ack_duration(Code::CounterRose, None, true).0, 30 * D, "forever is 30 days otherwise");
    let (secs, note) = ack_duration(Code::CounterRose, Some(90 * D), false);
    assert_eq!(secs, 30 * D);
    assert!(note.unwrap().contains("30 days"));
    for blind in [
        Code::SourceUnreadable,
        Code::SourceSkipped,
        Code::SmartMissing,
        Code::SmartUnrecognised,
        Code::SmartUnchecked,
        Code::SmartDateUnusable,
        Code::SmartStale,
        Code::LiveEmpty,
        Code::NoDrives,
        Code::HeartbeatDamaged,
    ] {
        assert!(is_blindness(blind), "{blind:?}");
    }
    assert!(!is_blindness(Code::CounterRose) && !is_blindness(Code::TemperatureHigh));
}

fn snooze(scope: &str, drive: &str, kind: &str, until: i64) -> Snooze {
    Snooze { scope: scope.to_string(), drive: drive.to_string(), kind: kind.to_string(), until_epoch: until, ..Default::default() }
}

#[test]
fn a_snooze_covers_its_scope_for_maintenance_and_ends_on_time() {
    let (a, b, temp) = (t1("A"), t1("B"), t2("A"));
    let all = Acks { snoozes: vec![snooze("all", "", "", T0 + 4 * H)], ..Default::default() };
    let p = run(&[a.clone(), b.clone(), temp.clone()], &all, &NotifyState::default(), T0);
    assert!(p.to_toast.is_empty() && p.digest.is_empty());
    assert!(p.suppressed.iter().all(|(_, why)| *why == Why::Snoozed));
    let by_drive = Acks { snoozes: vec![snooze("drive", "a", "", T0 + 4 * H)], ..Default::default() };
    let p = run(&[a.clone(), b.clone()], &by_drive, &NotifyState::default(), T0);
    assert_eq!(p.to_toast.iter().map(|i| i.drive.as_str()).collect::<Vec<_>>(), ["B"], "the drive name matches without regard to case");
    let by_kind = Acks { snoozes: vec![snooze("kind", "", "temperature-high", T0 + 4 * H)], ..Default::default() };
    let p = run(&[a.clone(), temp.clone()], &by_kind, &NotifyState::default(), T0);
    assert_eq!((p.to_toast.len(), p.digest.len()), (1, 0), "only that kind is held back");
    // when it ends while the finding is still there, the finding is told
    let ended = run(&[a], &all, &p.next, T0 + 4 * H);
    assert_eq!(ended.to_toast.len(), 1);
}

#[test]
fn a_snooze_never_covers_a_failure_or_an_alert() {
    let alert = issue(Code::ExpectedOnlineMissing, "alert", "", "A", None);
    let mut state = NotifyState::default();
    state.keys.insert(alert.key.clone(), KeyState { first_seen_epoch: T0 - D, seen_runs: 5, ..Default::default() });
    let p = run(&[alert], &Acks { snoozes: vec![snooze("all", "", "", T0 + D)], ..Default::default() }, &state, T0);
    assert_eq!(p.to_toast.len(), 1);
}

#[test]
fn a_snooze_lasts_four_hours_by_default_and_at_most_seven_days() {
    assert_eq!(snooze_duration(None), (4 * H, None));
    assert_eq!(snooze_duration(Some(2 * D)), (2 * D, None));
    let (secs, note) = snooze_duration(Some(30 * D));
    assert_eq!(secs, 7 * D);
    assert!(note.unwrap().contains("7 days"));
}

#[test]
fn drop_acks_removes_the_lapsed_and_the_expired_and_keeps_the_rest() {
    let (a, b, c) = (t1("A"), t1("B"), t1("C"));
    let mut acks = Acks {
        acks: vec![ack_for(&a, T0, 10 * D), ack_for(&b, T0, D), ack_for(&c, T0, 10 * D)],
        snoozes: vec![snooze("all", "", "", T0 + H), snooze("all", "", "", T0 + 3 * D)],
        ..Default::default()
    };
    let gone = drop_acks(&mut acks, std::slice::from_ref(&a.key), T0 + 2 * D);
    assert_eq!(gone, 2, "A lapsed and B expired");
    assert_eq!(acks.acks.iter().map(|x| x.key.as_str()).collect::<Vec<_>>(), [c.key.as_str()]);
    assert_eq!(acks.snoozes.len(), 1, "an expired snooze goes too");
}

#[test]
fn an_identity_leaves_out_the_numbers_and_the_short_id_is_stable_and_four_characters() {
    let (a, b) = (issue(Code::CounterRose, "warn", "crc", "A", Some(7.0)), issue(Code::CounterRose, "warn", "crc", "A", Some(12.0)));
    assert_eq!(a.key, b.key);
    assert_eq!(a.id, b.id);
    assert_eq!(a.id.len(), 4);
    assert!(a.id.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(short_id("x"), short_id("x"));
    assert_ne!(issue(Code::CounterRose, "warn", "pending", "A", None).id, a.id);
    assert_eq!(key_of(Code::CounterRose, "id-A", "crc"), "id-A|counter-rose|crc");
}

#[test]
fn durations_are_parsed_with_a_unit_and_refuse_nonsense() {
    assert_eq!(parse_duration("7d"), Ok(7 * D));
    assert_eq!(parse_duration("4h"), Ok(4 * H));
    assert_eq!(parse_duration("30m"), Ok(1_800));
    assert_eq!(parse_duration("90s"), Ok(90));
    assert_eq!(parse_duration("90"), Ok(90));
    for bad in ["", "d", "abc", "0d", "7x", "-3h", "1.5h"] {
        assert!(parse_duration(bad).is_err(), "{bad:?}");
    }
    assert!(parse_duration("99999999999999999999d").is_err());
}

#[test]
fn what_the_person_said_and_what_was_remembered_round_trip_and_keep_unknown_keys() {
    let a = t1("A");
    let acks = Acks { acks: vec![ack_for(&a, T0, D)], snoozes: vec![snooze("all", "", "", T0 + H)], ..Default::default() };
    let mut value = serde_json::to_value(&acks).unwrap();
    value["future"] = serde_json::json!({"x": 1});
    let back: Acks = serde_json::from_value(value).unwrap();
    assert_eq!(back.acks, acks.acks);
    assert_eq!(back.extra["future"]["x"], 1);
    let state = run(&[a], &Acks::default(), &NotifyState::default(), T0).next;
    let again: NotifyState = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
    assert_eq!(again, state);
}
