//! The one list of commands. Clap's help, the Markdown in the README and in `docs/agent-commands.md`, `jbod docs --json` and the "not in this version" message all come from here, and tests fail
//! when any of them drifts (a command added to clap but not listed, a README that no longer matches).
use jbod_core::steps::{Effect, RunBy};
use serde::Serialize;

pub const STATUS: &str = "the fleet view: drives, health, events, protection, alerts, and a verdict that says what was and was not read";
pub const HEALTH: &str = "SMART counters and what changed since the last reading";
pub const BAYS: &str = "which physical bay holds which drive";
pub const EXPECT: &str = "say whether a drive should be online, offline (a backup between runs) or either";
pub const RECORD: &str = "append the current SMART readings to the history log";
pub const HISTORY: &str = "what history.jsonl holds, or one drive's readings with their count and span; `--repair` moves unreadable lines to history.bad.jsonl";
pub const ACK: &str =
    "acknowledge one finding by its four-character id: reminders stop until it lapses or the number gets worse; it stays listed (`--list` shows them)";
pub const UNACK: &str = "take an acknowledgement back";
pub const SNOOZE: &str = "hold back reminders for maintenance, for a drive, a kind of finding or everything, at most 7 days; never a failure or an alert";
pub const DOCTOR: &str = "can the suite do its job: its folder, files, inventory age, event log, smartctl, the scheduled task and the last check (a check it could not make is never ok)";
pub const SCHEDULE: &str = "print the two schtasks commands (or the task file with --xml) that run the watch every 4 hours and at logon; nothing is created";
pub const EXPLAIN: &str = "why a drive has its verdict: every rule, what it measured, what it compared with, and where that came from";
pub const WATCH: &str = "the check for a schedule: prints what needs attention, writes heartbeat.json and attention.md, records history, and keeps the new storage events in the drop ledger";
pub const DROPS: &str = "the drop ledger: keeps the storage events of the Windows logs (they are circular), and lists incidents, whether each hit the whole dock or one drive, and which drives";
pub const CAPACITY: &str = "used space against each drive's guardrail, growth, and where a size would fit";
pub const DRILL: &str = "restore drill (not in the Rust version yet: Phase 6)";
pub const BACKUP_DAY: &str = "the guided routine for the offline backup drive (not in the Rust version yet: Phase 6)";
pub const ENCRYPT_CHECK: &str = "BitLocker readiness and the steps for you to run (not in the Rust version yet)";
pub const NOTIFY: &str = "the toast channel: shows whether it is set up; `--register` writes one registry value in your own account so toasts can appear, `--unregister` removes it, `--test` shows one test toast";
pub const UI: &str =
    "the window: a local page on 127.0.0.1 (GET only) with the verdict, every drive, why each verdict, history and the commands to copy; it runs nothing";
pub const DOCS: &str = "the command list as Markdown (the README and docs/agent-commands.md carry it) or as JSON";
pub const COMPLETIONS: &str = "shell completions for PowerShell, bash, zsh or fish (jbod completions powershell)";

#[derive(Debug, Serialize)]
pub struct CommandDoc {
    pub name: &'static str,
    pub purpose: &'static str,
    /// The most a run of this command does to the machine.
    pub effect: Effect,
    /// Who may run it: `agent-ok` for what only reads or tidies the suite's own files, `user-only` for what states an intention or changes a drive.
    #[serde(rename = "runBy")]
    pub run_by: RunBy,
    /// What it writes, when it writes anything.
    pub writes: &'static str,
    /// Every `--flag` the command takes (positional arguments are in the example). A test compares this list with the program's own.
    pub flags: &'static [&'static str],
    /// False for a command that still belongs to the Python suite: it exits 3 here.
    pub ported: bool,
    pub example: &'static str,
}

const READS: Effect = Effect::ReadOnly;
const SUITE: Effect = Effect::WritesSuiteState;

pub const COMMANDS: &[CommandDoc] = &[
    CommandDoc {
        name: "status",
        purpose: STATUS,
        effect: READS,
        run_by: RunBy::AgentOk,
        writes: "",
        flags: &["--json", "--brief", "--strict", "--no-live", "--no-guard"],
        ported: true,
        example: "jbod status --brief",
    },
    CommandDoc {
        name: "health",
        purpose: HEALTH,
        effect: READS,
        run_by: RunBy::AgentOk,
        writes: "",
        flags: &["--no-live", "--no-guard"],
        ported: true,
        example: "jbod health",
    },
    CommandDoc {
        name: "explain",
        purpose: EXPLAIN,
        effect: READS,
        run_by: RunBy::AgentOk,
        writes: "",
        flags: &["--json", "--no-live", "--no-guard"],
        ported: true,
        example: "jbod explain R",
    },
    CommandDoc {
        name: "doctor",
        purpose: DOCTOR,
        effect: Effect::WritesSuiteState,
        run_by: RunBy::AgentOk,
        writes: "a probe file doctor.probe in the state folder, removed at once",
        flags: &["--json"],
        ported: true,
        example: "jbod doctor",
    },
    CommandDoc {
        name: "schedule",
        purpose: SCHEDULE,
        effect: READS,
        run_by: RunBy::AgentOk,
        writes: "",
        flags: &["--xml", "--exe"],
        ported: true,
        example: "jbod schedule",
    },
    CommandDoc {
        name: "ack",
        purpose: ACK,
        effect: Effect::SilencesReminders,
        run_by: RunBy::UserOnly,
        writes: "acks.json",
        flags: &["--for", "--until", "--forever", "--note", "--list"],
        ported: true,
        example: "jbod ack --list",
    },
    CommandDoc {
        name: "unack",
        purpose: UNACK,
        effect: SUITE,
        run_by: RunBy::UserOnly,
        writes: "acks.json",
        flags: &[],
        ported: true,
        example: "jbod unack a3f9",
    },
    CommandDoc {
        name: "snooze",
        purpose: SNOOZE,
        effect: Effect::SilencesReminders,
        run_by: RunBy::UserOnly,
        writes: "acks.json",
        flags: &["--all", "--drive", "--kind", "--for", "--note", "--clear"],
        ported: true,
        example: "jbod snooze --drive Library --for 4h",
    },
    CommandDoc {
        name: "bays",
        purpose: BAYS,
        effect: SUITE,
        run_by: RunBy::UserOnly,
        writes: "config.json, with --set or --confirm",
        flags: &["--set", "--confirm"],
        ported: true,
        example: "jbod bays",
    },
    CommandDoc {
        name: "expect",
        purpose: EXPECT,
        effect: SUITE,
        run_by: RunBy::UserOnly,
        writes: "config.json",
        flags: &[],
        ported: true,
        example: "jbod expect L offline",
    },
    CommandDoc {
        name: "record",
        purpose: RECORD,
        effect: SUITE,
        run_by: RunBy::AgentOk,
        writes: "history.jsonl",
        flags: &[],
        ported: true,
        example: "jbod record",
    },
    CommandDoc {
        name: "history",
        purpose: HISTORY,
        effect: SUITE,
        run_by: RunBy::AgentOk,
        writes: "history.jsonl and history.bad.jsonl, with --repair",
        flags: &["--repair"],
        ported: true,
        example: "jbod history R",
    },
    CommandDoc {
        name: "watch",
        purpose: WATCH,
        effect: SUITE,
        run_by: RunBy::AgentOk,
        writes: "watch-state.json, watch.log, heartbeat.json, attention.md, notify-state.json, history.jsonl, drops.jsonl, drops-state.json, and acks.json when it drops a lapsed or expired entry (none with --dry-run)",
        flags: &["--quiet", "--scheduled", "--dry-run"],
        ported: true,
        example: "jbod watch --scheduled",
    },
    CommandDoc {
        name: "drops",
        purpose: DROPS,
        effect: SUITE,
        run_by: RunBy::AgentOk,
        writes: "drops.jsonl and drops-state.json (none with --no-capture); drops.bad.jsonl, and a damaged drops-state.json set aside as drops-state.damaged.json, with --repair; a new dated copy of the ledger with --compact",
        flags: &["--json", "--days", "--no-capture", "--repair", "--compact"],
        ported: true,
        example: "jbod drops",
    },
    CommandDoc {
        name: "capacity",
        purpose: CAPACITY,
        effect: READS,
        run_by: RunBy::AgentOk,
        writes: "",
        flags: &["--need"],
        ported: true,
        example: "jbod capacity --need 300",
    },
    CommandDoc {
        name: "docs",
        purpose: DOCS,
        effect: READS,
        run_by: RunBy::AgentOk,
        writes: "",
        flags: &["--markdown", "--json"],
        ported: true,
        example: "jbod docs --json",
    },
    CommandDoc {
        name: "completions",
        purpose: COMPLETIONS,
        effect: READS,
        run_by: RunBy::AgentOk,
        writes: "",
        flags: &[],
        ported: true,
        example: "jbod completions powershell",
    },
    CommandDoc {
        name: "drill",
        purpose: DRILL,
        effect: SUITE,
        run_by: RunBy::UserOnly,
        writes: "a scratch folder",
        flags: &[],
        ported: false,
        example: "jbod drill",
    },
    CommandDoc {
        name: "backup-day",
        purpose: BACKUP_DAY,
        effect: Effect::ChangesDrive,
        run_by: RunBy::UserOnly,
        writes: "the backup drive, after a preview and a yes",
        flags: &[],
        ported: false,
        example: "jbod backup-day",
    },
    CommandDoc {
        name: "encrypt-check",
        purpose: ENCRYPT_CHECK,
        effect: READS,
        run_by: RunBy::UserOnly,
        writes: "",
        flags: &[],
        ported: false,
        example: "jbod encrypt-check",
    },
    CommandDoc {
        name: "notify",
        purpose: NOTIFY,
        effect: Effect::ChangesUserSettings,
        run_by: RunBy::UserOnly,
        writes: "with --register only: HKCU\\Software\\Classes\\AppUserModelId\\JbodSuite.Watch (one DisplayName value); --unregister removes it",
        flags: &["--test", "--register", "--unregister"],
        ported: true,
        example: "jbod notify",
    },
    CommandDoc {
        name: "ui",
        purpose: UI,
        effect: READS,
        run_by: RunBy::UserOnly,
        writes: "",
        flags: &["--port", "--no-open"],
        ported: true,
        example: "jbod ui --no-open",
    },
];

pub const EXIT_CODES: [(crate::Exit, &str); 5] = [
    (crate::Exit::Fine, "fine"),
    (crate::Exit::Attention, "something needs attention, or a command failed"),
    (crate::Exit::Usage, "usage error"),
    (crate::Exit::NotInThisVersion, "the command is not in this version yet (it still belongs to the Python suite)"),
    (crate::Exit::CouldNotDetermine, "could not determine: an input was not read or a drive could not be judged (`status --strict`; `watch --scheduled`)"),
];

fn effect_text(e: Effect) -> &'static str {
    match e {
        Effect::ReadOnly => "read-only",
        Effect::WritesSuiteState => "writes the suite's own state",
        Effect::SilencesReminders => "silences reminders (never the verdict)",
        Effect::ChangesDrive => "changes a drive",
        Effect::NeedsAdmin => "needs admin",
        Effect::ChangesUserSettings => "changes a setting of your Windows account",
    }
}

fn run_by_text(r: RunBy) -> &'static str {
    match r {
        RunBy::AgentOk => "an agent may",
        RunBy::UserOnly => "the person only",
    }
}

/// The text between the `commands` markers of the README and of `docs/agent-commands.md`.
pub fn markdown() -> String {
    let mut o = String::from("| Command | What it does | Effect | Run by | In Rust | Flags | Example |\n|---|---|---|---|---|---|---|\n");
    for c in COMMANDS {
        let writes = if c.writes.is_empty() { String::new() } else { format!(" ({})", c.writes) };
        let flags = if c.flags.is_empty() { "none".to_string() } else { c.flags.iter().map(|f| format!("`{f}`")).collect::<Vec<_>>().join(" ") };
        o.push_str(&format!(
            "| `jbod {}` | {} | {}{} | {} | {} | {} | `{}` |\n",
            c.name,
            c.purpose,
            effect_text(c.effect),
            writes,
            run_by_text(c.run_by),
            if c.ported { "yes" } else { "no, Python" },
            flags,
            c.example
        ));
    }
    o.push_str("\nExit codes:\n\n");
    for (e, text) in EXIT_CODES {
        o.push_str(&format!("- {}: {text}\n", e.code()));
    }
    o
}

pub fn json() -> String {
    serde_json::to_string_pretty(COMMANDS).expect("the registry serialises")
}
