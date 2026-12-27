//! The doctor's judgements, one fixture per state of each check. "Could not check" is never ok.
use jbod_core::doctor::*;
use jbod_core::types::{LastCheck, SourceInfo};

fn state(c: &Check) -> CheckState {
    c.state
}

#[test]
fn the_folder_the_config_and_the_acks_are_ok_or_fail_never_unknown() {
    assert_eq!(state(&state_folder(Ok(()), "C:\\x")), CheckState::Ok);
    let c = state_folder(Err("Access is denied".to_string()), "C:\\x");
    assert_eq!(c.state, CheckState::Fail);
    assert!(c.detail.contains("C:\\x") && c.detail.contains("Access is denied"));
    assert_eq!(config(Ok(())).state, CheckState::Ok);
    assert_eq!(config(Err("damaged".to_string())).state, CheckState::Fail);
    assert_eq!(acks(Ok(2)).state, CheckState::Ok);
    assert!(acks(Ok(2)).detail.contains("2 acknowledgement"));
    assert_eq!(acks(Err("damaged".to_string())).state, CheckState::Fail);
}

#[test]
fn the_inventory_age_is_ok_within_the_limit_warn_beyond_it_and_unknown_when_it_cannot_be_told() {
    assert_eq!(inventory_age(Some(3.0 * 24.0), 7.0).state, CheckState::Ok);
    assert_eq!(inventory_age(Some(7.0 * 24.0), 7.0).state, CheckState::Ok, "exactly the limit is within it");
    assert_eq!(inventory_age(Some(7.0 * 24.0 + 1.0), 7.0).state, CheckState::Warn);
    let unknown = inventory_age(None, 7.0);
    assert_eq!(unknown.state, CheckState::Unknown, "an age that could not be told is not an ok age");
}

#[test]
fn the_event_log_is_ok_fast_warn_when_slow_fail_when_it_could_not_be_queried() {
    assert_eq!(event_query(Ok(120)).state, CheckState::Ok);
    assert_eq!(event_query(Ok(4_999)).state, CheckState::Ok);
    assert_eq!(event_query(Ok(5_000)).state, CheckState::Warn);
    let c = event_query(Err("no native event-log source".to_string()));
    assert_eq!((c.state, c.detail.as_str()), (CheckState::Fail, "no native event-log source"));
}

#[test]
fn smartctl_is_ok_when_found_and_a_warning_when_not() {
    assert_eq!(smartctl(Some("C:\\Program Files\\smartmontools\\bin\\smartctl.exe".to_string())).state, CheckState::Ok);
    let c = smartctl(None);
    assert_eq!(c.state, CheckState::Warn);
    assert!(c.detail.contains("SMART cannot be read"));
}

#[test]
fn the_scheduled_task_in_each_state_it_can_be_in() {
    let found = |enabled: bool, last_result: Option<i64>| TaskView::Found {
        enabled,
        last_result,
        last_run: "10/27/2026 12:00:00 PM".to_string(),
        next_run: "10/27/2026 4:00:00 PM".to_string(),
    };
    assert_eq!(task(&found(true, Some(0)), "T").state, CheckState::Ok);
    assert!(task(&found(true, Some(0)), "T").detail.contains("last run 10/27/2026 12:00:00 PM, next run 10/27/2026 4:00:00 PM"));
    assert_eq!(task(&found(true, Some(267_009)), "T").state, CheckState::Ok, "running now");
    assert_eq!(task(&found(true, Some(267_011)), "T").state, CheckState::Warn, "not yet run");
    let failed = task(&found(true, Some(2_147_942_402)), "T");
    assert_eq!(failed.state, CheckState::Fail);
    assert!(failed.detail.contains("last result 2147942402 (0x80070002)"), "{}", failed.detail);
    assert_eq!(task(&found(true, None), "T").state, CheckState::Unknown, "a result that could not be read is not a success");
    assert_eq!(task(&found(false, Some(0)), "T").state, CheckState::Warn, "disabled");
    let missing = task(&TaskView::NotFound, "JBOD Watch");
    assert_eq!(missing.state, CheckState::Warn);
    assert!(missing.detail.contains("`JBOD Watch` is not scheduled") && missing.detail.contains("jbod schedule"));
    let unknown = task(&TaskView::Failed("access denied".to_string()), "T");
    assert_eq!(unknown.state, CheckState::Unknown);
    assert!(unknown.detail.contains("could not ask the scheduler: access denied"));
}

fn last(age: Option<f64>, ok_age: Option<f64>) -> LastCheck {
    LastCheck { finished_at: "x".to_string(), age_hours: age, last_ok_at: ok_age.map(|_| "y".to_string()), last_ok_age_hours: ok_age }
}

#[test]
fn the_last_check_is_ok_when_recent_late_when_overdue_and_failed_when_the_schedule_is_not_running() {
    assert_eq!(heartbeat(None, 4.0).state, CheckState::Warn, "never run");
    assert_eq!(heartbeat(Some(&last(Some(2.0), Some(2.0))), 4.0).state, CheckState::Ok);
    assert_eq!(heartbeat(Some(&last(Some(9.0), Some(9.0))), 4.0).state, CheckState::Ok, "a 4-hourly schedule may be 9 h late: twice the interval plus an hour");
    assert_eq!(heartbeat(Some(&last(Some(9.5), Some(9.5))), 4.0).state, CheckState::Warn);
    assert_eq!(heartbeat(Some(&last(Some(72.0), Some(72.0))), 4.0).state, CheckState::Warn, "the PC may have been off");
    assert_eq!(heartbeat(Some(&last(Some(73.0), Some(73.0))), 4.0).state, CheckState::Fail);
    assert_eq!(heartbeat(Some(&last(None, Some(1.0))), 4.0).state, CheckState::Unknown);
}

#[test]
fn a_check_that_runs_but_never_reads_every_input_is_not_ok() {
    let c = heartbeat(Some(&last(Some(1.0), None)), 4.0);
    assert_eq!(c.state, CheckState::Warn);
    assert!(c.detail.contains("no run has read every input"), "{}", c.detail);
    assert_eq!(heartbeat(Some(&last(Some(1.0), Some(30.0))), 4.0).state, CheckState::Warn, "every input was last read more than a day ago");
}

#[test]
fn history_is_ok_warn_with_skipped_lines_and_fail_when_unreadable() {
    assert_eq!(history_lines(&SourceInfo::ok("12 reading(s)")).state, CheckState::Ok);
    let mut warned = SourceInfo::ok("12 reading(s)");
    warned.warnings.push("1 line(s) of history.jsonl could not be read".to_string());
    let c = history_lines(&warned);
    assert_eq!(c.state, CheckState::Warn);
    assert!(c.detail.contains("1 line(s)"));
    assert_eq!(history_lines(&SourceInfo::failed("locked")).state, CheckState::Fail);
}

fn c(s: CheckState) -> Check {
    Check { name: "x", state: s, detail: String::new() }
}

#[test]
fn the_worst_check_decides_and_unknown_is_worse_than_a_warning() {
    use CheckState::*;
    assert_eq!(worst(&[]), Ok);
    assert_eq!(worst(&[c(Ok), c(Warn)]), Warn);
    assert_eq!(worst(&[c(Warn), c(Unknown), c(Ok)]), Unknown);
    assert_eq!(worst(&[c(Unknown), c(Fail), c(Warn)]), Fail);
    assert_eq!(worst(&[c(Fail), c(Unknown)]), Fail);
}

const ENGLISH: &str = "\r\nHostName:                            PC\r\nTaskName:                            \\JBOD Watch (every 4 hours)\r\nNext Run Time:                       10/27/2026 4:00:00 PM\r\nStatus:                              Ready\r\nLogon Mode:                          Interactive only\r\nLast Run Time:                       10/27/2026 12:00:03 PM\r\nLast Result:                         0\r\nScheduled Task State:                Enabled\r\n";

#[test]
fn the_schedulers_answer_is_read_and_a_foreign_one_is_never_taken_for_no_task() {
    assert_eq!(
        parse_task_answer(ENGLISH),
        TaskView::Found { enabled: true, last_result: Some(0), last_run: "10/27/2026 12:00:03 PM".to_string(), next_run: "10/27/2026 4:00:00 PM".to_string() }
    );
    let disabled = ENGLISH.replace("Status:                              Ready", "Status:                              Disabled");
    assert!(matches!(parse_task_answer(&disabled), TaskView::Found { enabled: false, .. }));
    let state_disabled = ENGLISH.replace("Scheduled Task State:                Enabled", "Scheduled Task State:                Disabled");
    assert!(matches!(parse_task_answer(&state_disabled), TaskView::Found { enabled: false, .. }));
    let negative = ENGLISH.replace("Last Result:                         0", "Last Result:                         -2147020576");
    assert!(matches!(parse_task_answer(&negative), TaskView::Found { last_result: Some(-2_147_020_576), .. }));
    let no_result = ENGLISH.replace("Last Result:                         0\r\n", "");
    assert!(matches!(parse_task_answer(&no_result), TaskView::Found { last_result: None, .. }));
    assert!(
        matches!(parse_task_answer("Nom de la tache : JBOD\nEtat : Pret\n"), TaskView::Failed(_)),
        "another language is a failure to read, not 'not scheduled'"
    );
    assert!(matches!(parse_task_answer(""), TaskView::Failed(_)));
}

#[test]
fn the_block_about_the_task_asked_for_is_picked_from_a_file_of_several() {
    let a = "TaskName: \\JBOD Watch (every 4 hours)\nStatus: Ready\nLast Result: 0\n";
    let b = "TaskName: \\JBOD Watch (at logon)\nStatus: Ready\nLast Result: 1\n";
    let both = format!("{a}\n{b}");
    assert!(pick_task_block(&both, "JBOD Watch (at logon)").unwrap().contains("Last Result: 1"));
    assert!(pick_task_block(&both, "jbod watch (every 4 hours)").unwrap().contains("Last Result: 0"), "the name is matched without regard to case");
    assert_eq!(pick_task_block(&both, "JBOD Watch"), None, "a task that is not in the file is not found");
    assert!(pick_task_block("Etat : Pret\n", "JBOD Watch").is_some(), "an answer with no TaskName at all is handed on to be judged unreadable");
}
