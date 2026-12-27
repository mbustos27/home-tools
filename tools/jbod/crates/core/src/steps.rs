//! The commands that address what the account lists. A finding's wording never tells the reader what to run; the command is here, with what it does to the machine and who may run it.
//! `steps_for` matches every `Code` with no wildcard, so a new code does not compile until someone has decided what (if anything) to run for it.
use crate::types::Code;

#[derive(Debug, Clone, Copy, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Effect {
    ReadOnly,
    WritesSuiteState,
    /// Stops reminders about a finding. It never changes what `status` says, and it is the one thing that can make the fleet look quieter than it is.
    SilencesReminders,
    ChangesDrive,
    NeedsAdmin,
    /// A setting in the person's own Windows account (a per-user registry value), nothing machine-wide and nothing on a drive.
    ChangesUserSettings,
}

#[derive(Debug, Clone, Copy, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum RunBy {
    AgentOk,
    UserOnly,
}

#[derive(Debug)]
pub struct StepDef {
    pub id: &'static str,
    pub command: &'static str,
    pub effect: Effect,
    pub run_by: RunBy,
    pub why: &'static str,
}

#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct NextStep {
    pub id: String,
    pub command: String,
    pub effect: Effect,
    #[serde(rename = "runBy")]
    pub run_by: RunBy,
    pub why: String,
    /// How many entries of `needsAttention` this command addresses.
    pub items: usize,
}

// backup-day, drill and encrypt-check are still the Python suite's until their ports land (Phase 6).
pub const READ_SMART: StepDef = StepDef {
    id: "read-smart",
    command: "smartctl --scan; smartctl -x /dev/sda",
    effect: Effect::NeedsAdmin,
    run_by: RunBy::UserOnly,
    why: "lists the drives and reads SMART from one; needs an elevated window, once per drive",
};
pub const UPDATE_INVENTORY: StepDef = StepDef {
    id: "update-inventory",
    command: "notepad \"$env:USERPROFILE\\.jbod-suite\\inventory.json\"",
    effect: Effect::NeedsAdmin,
    run_by: RunBy::UserOnly,
    why: "opens the drive inventory, where the SMART readings are kept; the README has its format",
};
pub const HEALTH: StepDef = StepDef {
    id: "view-health",
    command: "jbod health",
    effect: Effect::ReadOnly,
    run_by: RunBy::AgentOk,
    why: "prints each drive's SMART counters and what changed",
};
pub const STATUS: StepDef = StepDef {
    id: "view-status",
    command: "jbod status",
    effect: Effect::ReadOnly,
    run_by: RunBy::AgentOk,
    why: "reads every source again and prints the fleet",
};
pub const CAPACITY: StepDef = StepDef {
    id: "view-capacity",
    command: "jbod capacity",
    effect: Effect::ReadOnly,
    run_by: RunBy::AgentOk,
    why: "prints used space against each guardrail",
};
pub const REPAIR_HISTORY: StepDef = StepDef {
    id: "repair-history",
    command: "jbod history --repair",
    effect: Effect::WritesSuiteState,
    run_by: RunBy::AgentOk,
    why: "moves the unreadable lines of history.jsonl to history.bad.jsonl; nothing is deleted",
};
pub const DROPS_VIEW: StepDef = StepDef {
    id: "view-drops",
    command: "jbod drops --no-capture",
    effect: Effect::ReadOnly,
    run_by: RunBy::AgentOk,
    why: "lists the incidents in the drop ledger and what each one hit, without adding to the ledger",
};
pub const DROPS_CAPTURE: StepDef = StepDef {
    id: "capture-drops",
    command: "jbod drops",
    effect: Effect::WritesSuiteState,
    run_by: RunBy::AgentOk,
    why: "reads the Windows logs now and keeps their storage events in the drop ledger (drops.jsonl), then lists the incidents",
};
pub const BACKUP_DAY: StepDef = StepDef {
    id: "backup-day",
    command: "python \"jbod.py\" backup-day",
    effect: Effect::ChangesDrive,
    run_by: RunBy::UserOnly,
    why: "previews the copies that bring a protected set up to date and asks before applying",
};

/// Every command a step can name, for tests that check each one.
pub const ALL: [&StepDef; 9] = [&READ_SMART, &UPDATE_INVENTORY, &HEALTH, &STATUS, &CAPACITY, &REPAIR_HISTORY, &DROPS_VIEW, &DROPS_CAPTURE, &BACKUP_DAY];

/// What to run for a finding or alert of this code. An empty list is a decision: there is no command (a physical action, or a file only the person can fix).
pub fn steps_for(code: Code, subject: &str) -> Vec<&'static StepDef> {
    match code {
        Code::PreviousReadingIgnored => vec![&READ_SMART],
        Code::DifferentDiskAtLetter | Code::ExpectedOnlineMissing | Code::DuplicateLetterClaim | Code::StorageTrouble | Code::ProtectionEmpty => vec![&STATUS],
        Code::SmartMissing | Code::SmartUnrecognised | Code::SmartDateUnusable | Code::SmartStale | Code::SmartUnchecked => vec![&READ_SMART],
        Code::SmartHealth | Code::SpareLow | Code::LifeUsed | Code::CounterRose | Code::TemperatureHigh | Code::BadBlocks => vec![&HEALTH],
        Code::OverGuardrail => vec![&CAPACITY],
        Code::WindowsHealth => vec![&STATUS],
        Code::DriveUnknown | Code::NoDrives => vec![&UPDATE_INVENTORY],
        Code::ProtectionShort => vec![&BACKUP_DAY],
        Code::SourceUnreadable | Code::SourceSkipped | Code::LiveEmpty => vec![&STATUS],
        Code::DropRecent | Code::DockDropsRepeated | Code::DriveResetsRepeated | Code::FailedWrites | Code::OfflineDriveOnWhileDropping => vec![&DROPS_VIEW],
        Code::DropHistoryUnavailable => vec![&DROPS_CAPTURE],
        Code::PowerHoursLag => vec![&HEALTH],
        Code::SourceWarning if subject.starts_with("history") => vec![&REPAIR_HISTORY],
        Code::SourceWarning => vec![&STATUS],
        // an expected-offline drive that is switched on is a physical matter; a damaged file is the person's to fix: no command
        Code::ExpectedOfflinePresent | Code::OfflineLeftOn | Code::ConfigDamaged | Code::WatchStateDamaged | Code::HeartbeatDamaged | Code::AcksDamaged => {
            Vec::new()
        }
    }
}

/// The distinct commands for a list of (code, subject) pairs, in the order they were first needed, each with how many entries it addresses.
pub fn collect<'a>(entries: impl IntoIterator<Item = (Code, &'a str)>) -> Vec<NextStep> {
    let mut out: Vec<NextStep> = Vec::new();
    for (code, subject) in entries {
        for def in steps_for(code, subject) {
            match out.iter_mut().find(|s| s.id == def.id) {
                Some(s) => s.items += 1,
                None => out.push(NextStep {
                    id: def.id.to_string(),
                    command: def.command.to_string(),
                    effect: def.effect,
                    run_by: def.run_by,
                    why: def.why.to_string(),
                    items: 1,
                }),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(code: Code, subject: &str) -> Vec<&'static str> {
        steps_for(code, subject).iter().map(|s| s.id).collect()
    }

    #[test]
    fn what_to_run_for_each_family_of_finding() {
        for code in [Code::SmartMissing, Code::SmartUnrecognised, Code::SmartDateUnusable, Code::SmartStale, Code::SmartUnchecked, Code::PreviousReadingIgnored]
        {
            assert_eq!(ids(code, ""), ["read-smart"], "{code:?}");
        }
        for code in [Code::SmartHealth, Code::SpareLow, Code::LifeUsed, Code::CounterRose, Code::TemperatureHigh, Code::BadBlocks] {
            assert_eq!(ids(code, ""), ["view-health"], "{code:?}");
        }
        assert_eq!(ids(Code::OverGuardrail, ""), ["view-capacity"]);
        assert_eq!(ids(Code::DriveUnknown, "H"), ["update-inventory"]);
        assert_eq!(ids(Code::ProtectionShort, ""), ["backup-day"]);
        assert_eq!(ids(Code::ExpectedOnlineMissing, ""), ["view-status"]);
    }

    #[test]
    fn a_history_warning_is_repaired_and_any_other_source_warning_is_looked_at() {
        assert_eq!(ids(Code::SourceWarning, "history#1"), ["repair-history"]);
        assert_eq!(ids(Code::SourceWarning, "events#1"), ["view-status"]);
    }

    #[test]
    fn some_entries_have_no_command_on_purpose() {
        for code in [Code::ConfigDamaged, Code::WatchStateDamaged, Code::HeartbeatDamaged, Code::AcksDamaged, Code::OfflineLeftOn, Code::ExpectedOfflinePresent]
        {
            assert!(ids(code, "").is_empty(), "{code:?}");
        }
    }

    #[test]
    fn a_command_is_listed_once_with_the_number_of_entries_it_addresses_in_the_order_first_needed() {
        let steps = collect([(Code::SmartStale, ""), (Code::CounterRose, "crc"), (Code::SmartMissing, ""), (Code::ConfigDamaged, "")]);
        let got: Vec<(&str, usize)> = steps.iter().map(|s| (s.id.as_str(), s.items)).collect();
        assert_eq!(got, [("read-smart", 2), ("view-health", 1)]);
        assert_eq!((steps[0].effect, steps[0].run_by), (Effect::NeedsAdmin, RunBy::UserOnly));
    }

    #[test]
    fn every_step_has_a_unique_id() {
        let mut ids: Vec<&str> = ALL.iter().map(|d| d.id).collect();
        ids.sort();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n);
    }
}
