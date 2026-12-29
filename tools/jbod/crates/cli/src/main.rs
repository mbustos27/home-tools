//! The JBOD suite command line. Read-only unless a command says otherwise: `bays`, `expect` (the suite's own config.json), `record` (history.jsonl) and `watch` (its state and log) are the only writers.
//! Exit codes (`Exit`): 0 fine, 1 something needs attention or a command failed, 2 usage, 3 the command is not in this version yet, 4 could not determine (nothing failed, but an input was not
//! read or a drive could not be judged). The Python suite folds 2, 3 and 4 into 1.
mod registry;
mod render;
mod taskxml;

use clap::{CommandFactory, Parser, Subcommand};
use jbod_core::drops::{self, LedgerEvent, LedgerState};
use jbod_core::model::{Inputs, KeyChoice, build_fleet, config_key, resolve};
use jbod_core::notify::{self, Acks, Issue, Snooze};
use jbod_core::types::{Alert, Code, Config, DriveCfg, Events, Fleet, GuardSet, LiveVolume};
use jbod_core::{capacity, watch};
use jbod_sys::sources::{self, Loaded};
use jbod_sys::{localtime, store, toast as channel};

/// Every way a command ends. The numbers are the contract with a scheduler or a script; `docs/MIGRATION.md` repeats them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Fine = 0,
    Attention = 1,
    Usage = 2, // clap exits with 2 itself on a usage error; the variant keeps the table complete
    NotInThisVersion = 3,
    CouldNotDetermine = 4,
}

impl Exit {
    fn code(self) -> i32 {
        self as i32
    }
    /// What `status --strict` exits with for a verdict.
    fn for_verdict(verdict: &str) -> Exit {
        match verdict {
            jbod_core::attention::OK => Exit::Fine,
            jbod_core::attention::UNKNOWN => Exit::CouldNotDetermine,
            _ => Exit::Attention,
        }
    }
}

#[derive(Parser)]
#[command(name = "jbod", version, about = "See and look after every drive on this PC. Read-only unless a command says otherwise.")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(clap::Args, Clone, Copy)]
struct Skips {
    /// do not query Windows (use the drive inventory only)
    #[arg(long)]
    no_live: bool,
    /// do not ask Copy Guardian
    #[arg(long)]
    no_guard: bool,
}

#[derive(Subcommand)]
enum Cmd {
    #[command(about = registry::STATUS)]
    Status {
        #[arg(long)]
        json: bool,
        /// about eight lines: the verdict, what was read and how old it is, and what needs a look
        #[arg(long, conflicts_with = "json")]
        brief: bool,
        /// exit 1 when the verdict is ATTENTION and 4 when it is UNKNOWN (an input was not read or a drive could not be judged)
        #[arg(long)]
        strict: bool,
        #[command(flatten)]
        skips: Skips,
    },
    #[command(about = registry::HEALTH)]
    Health {
        #[command(flatten)]
        skips: Skips,
    },
    #[command(about = registry::BAYS)]
    Bays {
        /// record that DRIVE (letter, serial or name) is in bay BAY
        #[arg(long, num_args = 2, value_names = ["BAY", "DRIVE"])]
        set: Option<Vec<String>>,
        /// mark a bay as confirmed (after switching it off and seeing which drive disappeared)
        #[arg(long, value_name = "BAY")]
        confirm: Option<i64>,
    },
    #[command(about = registry::EXPECT)]
    Expect {
        target: String,
        #[arg(value_parser = ["online", "offline", "any"])]
        state: String,
    },
    #[command(about = registry::RECORD)]
    Record,
    #[command(about = registry::DOCTOR)]
    Doctor {
        #[arg(long)]
        json: bool,
    },
    #[command(about = registry::SCHEDULE)]
    Schedule {
        /// the task file (for schtasks /create /xml) instead of the two commands
        #[arg(long)]
        xml: bool,
        /// the program the task runs (default: this one)
        #[arg(long, value_name = "PATH")]
        exe: Option<String>,
    },
    #[command(about = registry::ACK)]
    Ack {
        /// the four-character id `status` and `attention.md` show
        id: Option<String>,
        /// how long it lasts: 7d, 4h, 30m (default 7d; a finding about not seeing is capped at 3d)
        #[arg(long = "for", value_name = "DURATION", conflicts_with_all = ["until", "forever"])]
        for_: Option<String>,
        /// until this date (2026-11-30 or 2026-11-30 18:00)
        #[arg(long, value_name = "DATE", conflicts_with = "forever")]
        until: Option<String>,
        /// as long as the cap allows (30 days; 3 for a finding about not seeing)
        #[arg(long)]
        forever: bool,
        #[arg(long, default_value = "")]
        note: String,
        /// list the acknowledgements and snoozes in force
        #[arg(long, conflicts_with_all = ["id", "for_", "until", "forever"])]
        list: bool,
    },
    #[command(about = registry::UNACK)]
    Unack { id: String },
    #[command(about = registry::SNOOZE)]
    Snooze {
        #[arg(long, conflicts_with_all = ["drive", "kind", "clear"])]
        all: bool,
        #[arg(long, value_name = "NAME", conflicts_with_all = ["all", "clear"])]
        drive: Option<String>,
        /// a kind of finding, as its code is spelled in `status --json` (temperature-high, offline-left-on, ...)
        #[arg(long, value_name = "CODE", conflicts_with_all = ["all", "clear"])]
        kind: Option<String>,
        #[arg(long = "for", value_name = "DURATION")]
        for_: Option<String>,
        #[arg(long, default_value = "")]
        note: String,
        /// remove every snooze
        #[arg(long)]
        clear: bool,
    },
    #[command(about = registry::EXPLAIN)]
    Explain {
        /// a drive letter, serial or name
        drive: String,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        skips: Skips,
    },
    #[command(about = registry::HISTORY)]
    History {
        /// a drive letter, serial or name: list that drive's readings
        #[arg(conflicts_with = "repair")]
        drive: Option<String>,
        #[arg(long)]
        repair: bool,
    },
    #[command(about = registry::WATCH)]
    Watch {
        #[arg(long)]
        quiet: bool,
        /// for a scheduler: exit 0 when the check ran (findings go to heartbeat.json and attention.md), 4 when an input could not be read
        #[arg(long)]
        scheduled: bool,
        /// do not update watch-state.json or watch.log
        #[arg(long)]
        dry_run: bool,
    },
    #[command(about = registry::DROPS)]
    Drops {
        /// the incidents and findings as JSON
        #[arg(long)]
        json: bool,
        /// how many days of incidents to list (the findings always look at the last 14)
        #[arg(long, value_name = "DAYS", default_value_t = 14)]
        days: u32,
        /// add nothing to the ledger: show the ledger and what the Windows logs hold now, merged in memory
        #[arg(long)]
        no_capture: bool,
        /// move the lines of drops.jsonl that cannot be read to drops.bad.jsonl (nothing is deleted), then show the ledger
        #[arg(long)]
        repair: bool,
        /// collapse long runs of identical events into counted lines (the first and last of each run stay as they were); the whole ledger is first copied to a dated file beside it
        #[arg(long)]
        compact: bool,
    },
    #[command(about = registry::CAPACITY)]
    Capacity {
        /// which drives could take this many GB and stay under their guardrail
        #[arg(long, value_name = "GB")]
        need: Option<f64>,
    },
    #[command(about = registry::DRILL)]
    Drill,
    #[command(about = registry::BACKUP_DAY)]
    BackupDay,
    #[command(about = registry::ENCRYPT_CHECK)]
    EncryptCheck,
    #[command(about = registry::NOTIFY)]
    Notify {
        /// show one test toast (it covers no finding and records nothing)
        #[arg(long, conflicts_with_all = ["register", "unregister"])]
        test: bool,
        /// write the one registry value that lets this program's toasts appear (your own account, no admin)
        #[arg(long, conflicts_with = "unregister")]
        register: bool,
        /// remove that value again
        #[arg(long)]
        unregister: bool,
    },
    #[command(about = registry::UI)]
    Ui {
        /// the port on 127.0.0.1 (0 asks the system for a free one)
        #[arg(long, default_value_t = 8775)]
        port: u16,
        /// do not open the browser
        #[arg(long)]
        no_open: bool,
    },
    #[command(about = registry::DOCS)]
    Docs {
        /// Markdown (the default)
        #[arg(long, conflicts_with = "json")]
        markdown: bool,
        /// the same list as JSON, for a script or an agent
        #[arg(long)]
        json: bool,
    },
    #[command(about = registry::COMPLETIONS)]
    Completions {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
}

/// What reading the drop history did besides judging it.
#[derive(Default)]
struct DropsRun {
    /// Why the ledger could not be brought up to date (a run that was asked to keep it).
    problem: Option<String>,
    /// How many events were added to the ledger; None when nothing was kept (a read-only view, or a failure).
    added: Option<usize>,
    /// The failed-write findings an acknowledgement covers (they are not in the account, and are listed as acknowledged).
    covered: Vec<jbod_core::types::Acknowledged>,
}

fn next_ledger_state(prev: Option<LedgerState>, c: &jbod_sys::native::Capture, now: i64, stamp: &str) -> LedgerState {
    let mut gaps: Vec<drops::GapNote> = prev.as_ref().map(|p| p.gaps.clone()).unwrap_or_default();
    gaps.extend(c.notes.iter().cloned());
    // a log that now begins after the last update lost events that are in neither (when the record ids did not already say so)
    if let (Some(p), Some(oldest)) = (prev.as_ref(), c.log_oldest_epoch)
        && p.last_capture_epoch > 0
        && oldest > p.last_capture_epoch + 60
        && !c.notes.iter().any(|n| n.chan == drops::CHAN_SYSTEM && (n.kind == "gap" || n.kind == "reset"))
    {
        gaps.push(drops::GapNote {
            chan: drops::CHAN_SYSTEM.to_string(),
            at_epoch: now,
            at: stamp.to_string(),
            kind: "gap".to_string(),
            detail: format!(
                "The Windows log now begins at {}, after the ledger's last update ({}): events in between are in neither.",
                c.log_oldest_at.replace('T', " "),
                p.last_capture_at.replace('T', " ")
            ),
        });
    }
    let skip = gaps.len().saturating_sub(30);
    gaps.drain(..skip);
    // a log that could not be read keeps the record ids it had been read through
    let mut channels = c.channels.clone();
    for n in channels.iter_mut().filter(|n| n.state != "read") {
        if let Some(old) = prev.as_ref().and_then(|p| p.channels.iter().find(|o| o.name == n.name)) {
            (n.oldest_rid, n.newest_rid) = (old.oldest_rid, old.newest_rid);
        }
    }
    // a log found cleared starts a new life now: what was kept before it no longer says where to read from (`drops::cursors`); otherwise the life carries over
    for n in channels.iter_mut() {
        n.life_from_epoch = if c.notes.iter().any(|g| g.chan == n.name && g.kind == "reset") {
            now
        } else {
            prev.as_ref().and_then(|p| p.channels.iter().find(|o| o.name == n.name)).map(|o| o.life_from_epoch).unwrap_or(0)
        };
    }
    let first = prev.as_ref().map(|p| p.first_capture_epoch).filter(|e| *e > 0).unwrap_or(now);
    let (covered, covered_at) = match prev {
        Some(p) if p.covered_from_epoch.is_some() => (p.covered_from_epoch, p.covered_from_at),
        _ => (c.log_oldest_epoch, c.log_oldest_at.clone()),
    };
    LedgerState {
        v: 1,
        first_capture_epoch: first,
        last_capture_epoch: now,
        last_capture_at: stamp.to_string(),
        covered_from_epoch: covered,
        covered_from_at: covered_at,
        log_oldest_epoch: c.log_oldest_epoch,
        channels,
        query_version: drops::QUERY_VERSION,
        gaps,
    }
}

/// The drop history: the ledger plus what the Windows logs hold now, judged by `jbod_core::drops`. With `keep`, the new events are first added to the ledger (a run that is meant to build it:
/// `watch`, `drops`); without it nothing is written and the new events are only merged in memory, so a read-only view still sees them.
#[allow(clippy::too_many_arguments)]
fn drops_into(
    fleet: &mut Fleet,
    cfg: &Config,
    live: &[LiveVolume],
    guard: &[GuardSet],
    acks: &Acks,
    skips: Skips,
    keep: bool,
    list_days: f64,
    now_epoch: i64,
) -> DropsRun {
    use drops::{LedgerStatus, LiveStatus};
    let loaded = store::load_drops(keep);
    let dir = drops::Directory::build(&fleet.drives, live);
    let known = loaded.known;
    let bad_lines = loaded.bad_lines;
    let (mut events, mut status, warnings) = (loaded.events, loaded.status, loaded.warnings);
    let mut run = DropsRun::default();
    let mut fresh: Vec<LedgerEvent> = Vec::new();
    let stamp = sources::stamp(localtime::now_local());
    let (cursors, query_current) = match &status {
        LedgerStatus::Present(s) => (drops::cursors(&events, Some(s)), s.query_version >= drops::QUERY_VERSION),
        _ => (drops::cursors(&events, None), true),
    };
    let capture = if skips.no_live { Err("skipped (--no-live)".to_string()) } else { sources::capture_drop_events(&cursors, query_current, now_epoch, &stamp) };
    let live_status = match capture {
        Ok(mut c) => {
            drops::attribute_new(&mut c.events, &events, &dir, now_epoch);
            let seen = LiveStatus::Read { log_oldest_epoch: c.log_oldest_epoch, log_oldest_at: c.log_oldest_at.clone(), channels: c.channels.clone() };
            let mut index = known.as_ref().map(|k| k.1.clone()).unwrap_or_else(|| drops::LedgerIndex::new(&events));
            let mut new_state: Option<LedgerState> = None;
            if keep && !matches!(status, LedgerStatus::Unreadable(_)) {
                let appended = store::append_drops_known(&c.events, known.as_ref(), |prev| {
                    let s = next_ledger_state(prev, &c, now_epoch, &stamp);
                    new_state = Some(s.clone());
                    s
                });
                match appended {
                    Ok(n) => {
                        run.added = Some(n);
                        // what was written, in memory: the ledger is read once per run
                        for e in c.events.drain(..) {
                            if !index.contains(&e) {
                                index.add(&e);
                                events.push(e);
                            }
                        }
                        if let Some(s) = new_state {
                            status = LedgerStatus::Present(s);
                        }
                    }
                    Err(e) => {
                        run.problem = Some(format!("the drop ledger was not updated: {e}"));
                        fresh = c.events.drain(..).filter(|e| !index.contains(e)).collect();
                    }
                }
            } else {
                if keep {
                    run.problem = Some("the drop ledger could not be read, so nothing was added to it".to_string());
                }
                // not written: what the logs hold now is merged in memory, and a hole found now is shown for this view only
                if let LedgerStatus::Present(s) = &mut status {
                    s.gaps.extend(c.notes.iter().cloned());
                }
                fresh = c.events.drain(..).filter(|e| !index.contains(e)).collect();
            }
            seen
        }
        Err(why) if skips.no_live => LiveStatus::Skipped(why),
        Err(why) => {
            if keep {
                run.problem = Some(format!("the drop ledger was not updated: the Windows log could not be read ({why})"));
            }
            LiveStatus::NotRead(why)
        }
    };
    let stored = events.len();
    let mut all = events;
    all.extend(fresh);
    let copies = drops::verified_copies(guard);
    let dock = drops::DockSpec { devices: cfg.dock_patterns(), data: cfg.dock_data_patterns() };
    let mut view = drops::analyze(&drops::Inputs {
        events: &all,
        ledger: status,
        live: live_status,
        now: now_epoch,
        directory: &dir,
        drives: &fleet.drives,
        copies: &copies,
        dock: &dock,
        list_days,
        list_max: if list_days > drops::REPEAT_DAYS { 500 } else { 30 },
        bad_lines,
    });
    view.ledger_events = stored;
    // a failed-write finding is cleared by an acknowledgement (or by a later Copy Guardian scan, which `analyze` already applied)
    let mut kept = Vec::new();
    for f in view.findings.drain(..) {
        if f.code == Code::FailedWrites {
            let issue = notify::Issue::new(f.code, &f.level, &f.subject, &f.drive, &f.drive_id, &f.text, f.value);
            let hit = notify::acknowledged_view(acks, std::slice::from_ref(&issue), now_epoch);
            if !hit.is_empty() {
                view.acknowledged.push(f.text.clone());
                run.covered.extend(hit);
                continue;
            }
        }
        kept.push(f);
    }
    view.findings = kept;
    for f in &view.findings {
        fleet.alerts.push(Alert {
            level: f.level.clone(),
            code: f.code,
            subject: f.subject.clone(),
            drive: f.drive.clone(),
            drive_id: f.drive_id.clone(),
            text: f.text.clone(),
        });
    }
    for (n, w) in warnings.iter().enumerate() {
        fleet.alerts.push(Alert::general("warn", Code::SourceWarning, &format!("drops#{}", n + 1), jbod_core::messages::source_warning("drops", w)));
    }
    fleet.drops = view;
    run
}

/// Everything the fleet is built from, read once. A damaged config.json is reported in the fleet's alerts, never replaced by defaults without saying so.
fn collect(skips: Skips) -> (Fleet, Config) {
    let (fleet, cfg, _) = collect_with(skips, false, drops::REPEAT_DAYS);
    (fleet, cfg)
}

/// `collect`, and with `keep_drops` the new storage events are added to the drop ledger first (what `watch` and `drops` do); `list_days` is how far back the drop view lists incidents.
fn collect_with(skips: Skips, keep_drops: bool, list_days: f64) -> (Fleet, Config, DropsRun) {
    let (cfg, cfg_problem) = match store::load_config() {
        Ok(c) => (c, None),
        Err(e) => (Config::default(), Some(e.to_string())),
    };
    let inventory = sources::load_inventory();
    let live = if skips.no_live { Loaded::skipped("--no-live") } else { sources::load_live() };
    let events: Loaded<Events> = if skips.no_live {
        Loaded { data: Events { since_hours: cfg.event_hours, ..Default::default() }, info: jbod_core::types::SourceInfo::skipped("--no-live") }
    } else {
        sources::load_events(cfg.event_hours)
    };
    let guard = if skips.no_guard { Loaded::skipped("--no-guard") } else { sources::load_guard() };
    let (history, history_info) = store::load_history_report();
    let inputs = Inputs {
        inventory: &inventory.data,
        live: &live.data,
        events: &events.data,
        guard: &guard.data,
        sources: jbod_core::types::Sources {
            inventory: inventory.info.clone(),
            live: live.info.clone(),
            events: events.info.clone(),
            guard: guard.info.clone(),
            history: history_info,
        },
    };
    let mut fleet = build_fleet(&inputs, &cfg, localtime::now_local(), &history);
    fleet.tool.version = env!("CARGO_PKG_VERSION").to_string();
    fleet.generated_at_epoch = Some(localtime::now_utc_epoch());
    if let Some(problem) = cfg_problem {
        fleet.alerts.insert(
            0,
            Alert::general(
                "warn",
                Code::ConfigDamaged,
                "config.json",
                format!("config.json: {problem}. Expectations and bays are NOT being applied until it is fixed."),
            ),
        );
    }
    // what the last scheduled check left behind; a heartbeat that cannot be understood is reported like a damaged config
    let now_epoch = localtime::now_utc_epoch();
    let hours_since = |epoch: i64| jbod_core::clock::round1((now_epoch - epoch) as f64 / 3600.0);
    match store::load_heartbeat() {
        Ok(Some(h)) => {
            fleet.last_check = Some(jbod_core::types::LastCheck {
                finished_at: h.finished_at.clone(),
                age_hours: Some(hours_since(h.finished_at_epoch)),
                last_ok_at: h.last_ok_at.clone(),
                last_ok_age_hours: h.last_ok_at_epoch.map(hours_since),
            });
        }
        Ok(None) => {}
        Err(e) => fleet.alerts.insert(
            0,
            Alert::general(
                "warn",
                Code::HeartbeatDamaged,
                "heartbeat.json",
                format!("{e}. The time of the last check is unknown until the next run writes a new one; a copy was kept as heartbeat.json.damaged."),
            ),
        ),
    }
    // what the person has acknowledged or snoozed; a file that cannot be understood hides nothing and is reported
    let acks = match store::load_acks() {
        Ok(a) => a,
        Err(e) => {
            fleet.alerts.insert(
                0,
                Alert::general(
                    "warn",
                    Code::AcksDamaged,
                    "acks.json",
                    format!("{e}. Nothing is acknowledged or snoozed until it is fixed; a copy was kept as acks.json.damaged."),
                ),
            );
            Acks::default()
        }
    };
    // the drop history, judged and added to the alerts before the account is built from them
    let drops_run = drops_into(&mut fleet, &cfg, &live.data, &guard.data, &acks, skips, keep_drops, list_days, now_epoch);
    // the account is built from the alerts too: without this a damaged config or heartbeat would leave the verdict at OK
    fleet.summary = jbod_core::attention::summarize(&fleet.drives, &fleet.alerts, &fleet.sources, live.data.len());
    fleet.acknowledged = notify::acknowledged_view(&acks, &notify::issues_from_items(&fleet), now_epoch);
    fleet.acknowledged.extend(drops_run.covered.clone());
    (fleet, cfg, drops_run)
}

fn quick() -> Fleet {
    collect(Skips { no_live: false, no_guard: true }).0
}

/// Put one drive's settings under the key chosen for it: fold in what an older entry for the same drive said (the chosen key's own values win), remove those older entries, then apply
/// `change`. Otherwise an older entry would keep overriding what the user just said (finding 5).
fn file_under(c: &mut Config, choice: &KeyChoice, change: impl FnOnce(&mut DriveCfg)) {
    let mut entry = c.drives.remove(&choice.key).unwrap_or_default();
    for other in &choice.others {
        if let Some(o) = c.drives.remove(other) {
            entry.expected = entry.expected.take().or(o.expected);
            entry.bay = entry.bay.or(o.bay);
            entry.bay_confirmed = entry.bay_confirmed.or(o.bay_confirmed);
            entry.limit_percent = entry.limit_percent.or(o.limit_percent);
            for (k, v) in o.extra {
                entry.extra.entry(k).or_insert(v);
            }
        }
    }
    change(&mut entry);
    c.drives.insert(choice.key.clone(), entry);
}

fn run(cli: Cli) -> Result<Exit, String> {
    match cli.cmd {
        Cmd::Status { json, brief, strict, skips } => {
            let (fleet, _) = collect(skips);
            if json {
                println!("{}", serde_json::to_string_pretty(&fleet).map_err(|e| e.to_string())?);
            } else if brief {
                print!("{}", render::brief(&fleet));
            } else {
                print!("{}", render::status(&fleet));
            }
            Ok(if strict { Exit::for_verdict(&fleet.summary.verdict) } else { Exit::Fine })
        }
        Cmd::Health { skips } => {
            let fleet = collect(skips).0;
            print!("{}{}", render::caveats(&fleet, HEALTH_INPUTS), render::health(&fleet, &store::load_history()));
            Ok(caveat_exit(&fleet, HEALTH_INPUTS))
        }
        Cmd::Bays { set, confirm } => bays(set, confirm),
        Cmd::Expect { target, state } => {
            let fleet = quick();
            let d = resolve(&fleet, &target)?;
            let choice = config_key(&fleet, d)?;
            let name = d.name.clone();
            store::update_config(|c| {
                file_under(c, &choice, |e| e.expected = Some(state.clone()));
                Ok(())
            })
            .map_err(|e| e.to_string())??;
            println!("{name} is now expected to be {state}.");
            Ok(Exit::Fine)
        }
        Cmd::Record => {
            let fleet = quick();
            for (name, info) in [("inventory", &fleet.sources.inventory), ("history", &fleet.sources.history)] {
                if !info.ok {
                    // "Recorded 0" would look like a quiet day; a run that read nothing recorded nothing and the baseline for rising counters stops growing
                    return Err(format!("the {name} could not be read ({}): nothing was recorded.", info.detail));
                }
            }
            let n = store::record_history(&fleet, &sources::stamp(localtime::now_local()), localtime::now_utc_epoch()).map_err(|e| e.to_string())?;
            println!("Recorded {n} new reading(s) in {}.", store::history_path().display());
            Ok(Exit::Fine)
        }
        Cmd::Watch { quiet, dry_run, scheduled } => {
            let started = localtime::now_local();
            let started_epoch = localtime::now_utc_epoch();
            let (fleet, cfg, drops_run) = collect_with(Skips { no_live: false, no_guard: false }, !dry_run, drops::REPEAT_DAYS);
            let (state, state_problem) = match store::load_watch_state() {
                Ok(s) => (s, None),
                Err(e) => (store::WatchState::default(), Some(e.to_string())),
            };
            // `collect` has already reported a damaged heartbeat; here only what it held matters
            let previous_beat = store::load_heartbeat().ok().flatten();
            let now = localtime::now_epoch();
            let (mut issues, on_since) = watch::check(&fleet, &cfg, now, &state.on_since);
            if let Some(problem) = state_problem {
                issues.insert(
                    0,
                    Alert::general(
                        "warn",
                        Code::WatchStateDamaged,
                        "watch-state.json",
                        format!("{problem}. The 'switched on since' clocks restart; the damaged file was copied to watch-state.json.damaged."),
                    ),
                );
            }
            // what the person has said, and what was remembered from earlier runs: decides what is held back and what a channel should tell
            let acks = store::load_acks().unwrap_or_default(); // a damaged file fails open: collect has already raised it
            let (notify_state, notify_problem) = store::load_notify_state();
            if let Some(problem) = notify_problem {
                issues.insert(0, Alert::general("warn", Code::WatchStateDamaged, "notify-state.json", format!("{problem}. Reminders start over.")));
            }
            let plan = notify::plan(&notify::issues_from_alerts(&fleet, &issues), &acks, &notify_state, started_epoch, started);
            let held: std::collections::BTreeSet<&str> = plan
                .acknowledged
                .iter()
                .map(|(i, _)| i.key.as_str())
                .chain(plan.suppressed.iter().filter(|(_, why)| *why == notify::Why::Snoozed).map(|(i, _)| i.key.as_str()))
                .collect();
            let (acknowledged, snoozed) = (plan.acknowledged.len(), plan.suppressed.iter().filter(|(_, why)| *why == notify::Why::Snoozed).count());
            let visible: Vec<Alert> = issues.iter().filter(|a| !held.contains(notify::key_of(a.code, &a.drive_id, &a.subject).as_str())).cloned().collect();
            // the drop history counts as an input: a run that could not keep or read it did not read everything
            let refused: Vec<&str> = fleet.drops.channels.iter().filter(|c| c.state == "unavailable").map(|c| c.name.as_str()).collect();
            let drops_info = if let Some(p) = &drops_run.problem {
                jbod_core::types::SourceInfo::failed(p.clone())
            } else if !refused.is_empty() {
                jbod_core::types::SourceInfo::failed(format!("{} could not be read", refused.join(", ")))
            } else if let Some(f) = fleet.drops.findings.iter().find(|f| f.code == Code::DropHistoryUnavailable && f.subject == "partial") {
                // lines of the ledger that could not be read: the history was not read in full
                jbod_core::types::SourceInfo::failed(f.text.clone())
            } else if fleet.drops.state == "kept" || fleet.drops.state == "stale" {
                jbod_core::types::SourceInfo::ok(fleet.drops.detail.clone())
            } else {
                jbod_core::types::SourceInfo::failed(fleet.drops.detail.clone())
            };
            let named = [
                ("inventory", &fleet.sources.inventory),
                ("live", &fleet.sources.live),
                ("events", &fleet.sources.events),
                ("guard", &fleet.sources.guard),
                ("history", &fleet.sources.history),
                ("drops", &drops_info),
            ];
            let all_read = named.iter().all(|(_, i)| i.state == jbod_core::types::SourceState::Read);
            let unreadable = named.iter().any(|(_, i)| i.state == jbod_core::types::SourceState::Unreadable);
            let stamp = sources::stamp(started);
            let mut saved: Result<(), store::StoreError> = Ok(());
            let mut problems: Vec<String> = Vec::new();
            let mut drops_problem: Option<String> = None;
            if !dry_run {
                let mut delivery = std::collections::BTreeMap::new();
                delivery.insert(
                    "drops".to_string(),
                    match (&drops_run.problem, drops_run.added) {
                        (Some(p), _) => {
                            drops_problem = Some(p.clone());
                            format!("failed: {p}")
                        }
                        (None, Some(n)) => format!("kept {n} new event(s) in drops.jsonl"),
                        (None, None) => "not kept".to_string(),
                    },
                );
                // a scheduled run is what builds the history that rising counters are judged against (defect B8)
                delivery.insert(
                    "history".to_string(),
                    if fleet.sources.inventory.ok && fleet.sources.history.ok {
                        match store::record_history(&fleet, &stamp, started_epoch) {
                            Ok(n) => format!("recorded {n} new reading(s)"),
                            Err(e) => {
                                problems.push(format!("history was not recorded: {e}"));
                                format!("failed: {e}")
                            }
                        }
                    } else {
                        "not recorded: an input was not read".to_string()
                    },
                );
                let line = format!(
                    "{} | {} issue(s){}",
                    jbod_core::clock::format_local(started).replace('T', " "),
                    visible.len(),
                    if visible.is_empty() {
                        String::new()
                    } else {
                        format!(" | {}", visible.iter().take(3).map(|i| i.text.as_str()).collect::<Vec<_>>().join("; "))
                    }
                );
                saved = store::save_watch_state(&store::WatchState { checked_at: now, on_since }, &line);
                delivery.insert(
                    "attention-file".to_string(),
                    match store::write_attention(&render::attention_md(&fleet, &visible, &plan.acknowledged, snoozed, &stamp.replace('T', " "))) {
                        Ok(()) => "written".to_string(),
                        Err(e) => {
                            problems.push(format!("attention.md was not written: {e}"));
                            format!("failed: {e}")
                        }
                    },
                );
                // the toast: one per run at most. A finding is marked as told only when Windows took the toast, so a failed one is offered again next run.
                let mut next = plan.next.clone();
                let toast = jbod_core::toast::compose(&plan.to_toast, &plan.digest);
                delivery.insert(
                    "toast".to_string(),
                    match &toast {
                        None => "nothing to send".to_string(),
                        Some(t) => match channel::deliver(t, started_epoch) {
                            channel::Delivery::Sent(how) => {
                                notify::mark_notified(&mut next, t.keys.clone(), started_epoch);
                                if t.digest {
                                    notify::mark_digest(&mut next, started_epoch);
                                }
                                format!("sent ({} finding(s), {}): {how}", t.keys.len(), if t.digest { "digest" } else { "tier 1" })
                            }
                            channel::Delivery::NotSetUp => {
                                format!("not sent: the toast channel is not set up (jbod notify --register) ({} would be told)", t.keys.len())
                            }
                            channel::Delivery::Failed(e) => {
                                problems.push(format!("the toast was not delivered: {e}"));
                                format!("failed: {e}")
                            }
                        },
                    },
                );
                // what the planner remembered about what it saw, with what was just told marked, and the acknowledgements that lapsed or expired
                if let Err(e) = store::save_notify_state(&next)
                    && saved.is_ok()
                {
                    saved = Err(e);
                }
                if (!plan.reopened.is_empty()
                    || acks.acks.iter().any(|a| a.expires_at_epoch <= started_epoch)
                    || acks.snoozes.iter().any(|s| s.until_epoch <= started_epoch))
                    && let Err(e) = store::update_acks(|a| {
                        notify::drop_acks(a, &plan.reopened, started_epoch);
                        Ok(())
                    })
                {
                    delivery.insert("acks".to_string(), format!("could not tidy: {e}"));
                }
                // a check that read everything moves `lastOkAt`; one that could not read an input leaves it where it was
                let finished = localtime::now_local();
                let finished_epoch = localtime::now_utc_epoch();
                let (last_ok_at, last_ok_epoch) = if all_read {
                    (Some(sources::stamp(finished)), Some(finished_epoch))
                } else {
                    (previous_beat.as_ref().and_then(|b| b.last_ok_at.clone()), previous_beat.as_ref().and_then(|b| b.last_ok_at_epoch))
                };
                let beat = store::Heartbeat {
                    v: 1,
                    started_at: stamp.clone(),
                    started_at_epoch: started_epoch,
                    finished_at: sources::stamp(finished),
                    finished_at_epoch: finished_epoch,
                    last_ok_at,
                    last_ok_at_epoch: last_ok_epoch,
                    verdict: if visible.is_empty() || fleet.summary.verdict == jbod_core::attention::ATTENTION {
                        fleet.summary.verdict.clone()
                    } else {
                        jbod_core::attention::ATTENTION.to_string()
                    },
                    issues: visible.len(),
                    notify: [
                        ("toast", plan.to_toast.len()),
                        ("digest", plan.digest.len()),
                        ("acknowledged", acknowledged),
                        ("snoozed", snoozed),
                        ("resolved", plan.resolved.len()),
                        ("reopened", plan.reopened.len()),
                    ]
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
                    sources: named
                        .iter()
                        .map(|(n, i)| {
                            let state = serde_json::to_value(i.state).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
                            (n.to_string(), store::HeartbeatSource { state, detail: i.detail.clone() })
                        })
                        .collect(),
                    delivery,
                    extra: previous_beat.map(|b| b.extra).unwrap_or_default(),
                };
                if let Err(e) = store::save_heartbeat(&beat)
                    && saved.is_ok()
                {
                    saved = Err(e);
                }
            }
            // what was found is printed before a failed save is reported: the findings must reach the person even when the state file cannot be written
            let held_note =
                if acknowledged + snoozed > 0 { format!("{acknowledged} acknowledged, {snoozed} snoozed (jbod ack --list)") } else { String::new() };
            let exit = if visible.is_empty() {
                if fleet.summary.verdict == jbod_core::attention::OK && held_note.is_empty() {
                    if !quiet {
                        println!("JBOD watch: nothing needs attention.");
                    }
                } else {
                    // held back by an acknowledgement or a snooze, or unread inputs: say what the account still says, quiet or not
                    println!(
                        "JBOD watch: nothing new needs attention. {}{}",
                        render::verdict_line(&fleet),
                        if held_note.is_empty() { String::new() } else { format!(" {held_note}.") }
                    );
                }
                Exit::Fine
            } else {
                println!("JBOD watch: {} issue(s)\n{}", visible.len(), render::issue_lines(&visible).trim_end());
                if !held_note.is_empty() {
                    println!("  + {held_note}");
                }
                Exit::Attention
            };
            saved.map_err(|e| e.to_string())?;
            // a ledger that could not be brought up to date is an input that was not read (exit 4 for a scheduled run, which reports whether it RAN); by hand it is a failed command
            if !scheduled && let Some(p) = drops_problem.take() {
                problems.push(p);
            }
            if !problems.is_empty() {
                return Err(problems.join("; "));
            }
            if let Some(p) = &drops_problem {
                eprintln!("{p}");
            }
            // a scheduled run reports whether it RAN: findings are in the heartbeat and the attention file, so the scheduler's last result stays meaningful
            Ok(if scheduled { if unreadable { Exit::CouldNotDetermine } else { Exit::Fine } } else { exit })
        }
        Cmd::Doctor { json } => doctor_cmd(json),
        Cmd::Schedule { xml, exe } => schedule_cmd(xml, exe),
        Cmd::Ack { id, for_, until, forever, note, list } => ack_cmd(id, for_, until, forever, &note, list),
        Cmd::Unack { id } => unack_cmd(&id),
        Cmd::Snooze { all, drive, kind, for_, note, clear } => snooze_cmd(all, drive, kind, for_, &note, clear),
        Cmd::Explain { drive, json, skips } => {
            let (fleet, cfg) = collect(skips);
            let d = resolve(&fleet, &drive)?;
            let e = jbod_core::explain::explain(&fleet, d, &cfg);
            if json {
                // the drop history for this drive rides along: what the ledger says is part of why the drive has its verdict
                let mut v = serde_json::to_value(&e).map_err(|e| e.to_string())?;
                if let Some(o) = v.as_object_mut() {
                    let mine: Vec<&drops::Incident> = fleet.drops.incidents.iter().filter(|i| i.drives.iter().any(|a| a.id == d.identity)).collect();
                    let findings: Vec<&drops::DropFinding> = fleet.drops.findings.iter().filter(|f| f.drive_id == d.identity).collect();
                    o.insert(
                        "drops".to_string(),
                        serde_json::json!({ "state": fleet.drops.state, "detail": fleet.drops.detail, "incidents": mine, "findings": findings }),
                    );
                }
                println!("{}", serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?);
            } else {
                print!("{}{}{}", render::caveats(&fleet, HEALTH_INPUTS), render::explain(&e), render::drops_for_drive(&fleet.drops, &d.identity));
            }
            Ok(caveat_exit(&fleet, HEALTH_INPUTS))
        }
        Cmd::History { drive: Some(drive), .. } => {
            let (fleet, _) = collect(Skips { no_live: false, no_guard: true });
            let d = resolve(&fleet, &drive)?;
            let hist = store::load_history();
            print!("{}{}", render::caveats(&fleet, &["inventory", "history"]), render::history_view(&fleet, d, &hist));
            Ok(caveat_exit(&fleet, &["inventory", "history"]))
        }
        Cmd::History { drive: None, repair } => history(repair),
        Cmd::Docs { markdown: _, json } => {
            print!("{}", if json { registry::json() + "\n" } else { registry::markdown() });
            Ok(Exit::Fine)
        }
        Cmd::Completions { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "jbod", &mut std::io::stdout());
            Ok(Exit::Fine)
        }
        Cmd::Drops { json, days, no_capture, repair, compact } => {
            if repair {
                let (kept, moved) = store::repair_drops().map_err(|e| e.to_string())?;
                if moved == 0 {
                    println!("drops.jsonl has no unreadable lines ({kept} line(s)); nothing was changed.");
                } else {
                    println!("Moved {moved} unreadable line(s) to drops.bad.jsonl; {kept} line(s) stay in drops.jsonl.");
                }
                let stamp = sources::stamp(localtime::now_local());
                if let Some(name) = store::repair_drops_state(localtime::now_utc_epoch(), &stamp).map_err(|e| e.to_string())? {
                    println!(
                        "drops-state.json could not be read: set aside as {name}, and a new one started from drops.jsonl. Where each log had been read through, and the holes it recorded, are not known any more: the history says so."
                    );
                }
            }
            if compact {
                let wanted = format!("drops.precompact-{}.jsonl", sources::stamp(localtime::now_local()).get(..10).unwrap_or("backup"));
                let (st, name) = store::compact_drops(&wanted).map_err(|e| e.to_string())?;
                if st.runs == 0 {
                    println!("drops.jsonl has no run of {} or more identical events; nothing was changed.", drops::COMPACT_MIN_RUN);
                } else {
                    println!(
                        "Collapsed {} run(s): {} event line(s) became {} counted line(s) ({} to {} lines in all). The whole ledger as it was is in {name}.",
                        st.runs, st.collapsed, st.runs, st.before, st.after
                    );
                }
            }
            let (fleet, _, run) = collect_with(Skips { no_live: false, no_guard: false }, !no_capture, f64::from(days.max(1)));
            if json {
                println!("{}", serde_json::to_string_pretty(&fleet.drops).map_err(|e| e.to_string())?);
            } else {
                print!("{}", render::drops(&fleet.drops, run.added, days));
            }
            if let Some(p) = run.problem {
                return Err(p);
            }
            Ok(match fleet.drops.state.as_str() {
                "not-kept" | "unreadable" => Exit::CouldNotDetermine,
                // a history that could not be read in full, or has a hole, is "could not determine" before it is "needs attention"
                _ if fleet.drops.findings.iter().any(|f| f.code == Code::DropHistoryUnavailable) => Exit::CouldNotDetermine,
                _ if fleet.drops.findings.iter().any(|f| f.code != Code::PowerHoursLag) => Exit::Attention,
                _ => Exit::Fine,
            })
        }
        Cmd::Capacity { need } => {
            let fleet = quick();
            print!("{}{}", render::caveats(&fleet, HEALTH_INPUTS), render::capacity(&capacity::rows(&fleet, &store::load_history()), need));
            Ok(caveat_exit(&fleet, HEALTH_INPUTS))
        }
        Cmd::Notify { test, register, unregister } => notify_cmd(test, register, unregister),
        Cmd::Ui { port, no_open } => ui_cmd(port, no_open),
        Cmd::Drill | Cmd::BackupDay | Cmd::EncryptCheck => {
            let name = match cli.cmd {
                Cmd::Drill => "drill",
                Cmd::BackupDay => "backup-day",
                _ => "encrypt-check",
            };
            eprintln!("`jbod {name}` is not in the Rust version yet. Use the Python suite meanwhile: python jbod.py {name}");
            Ok(Exit::NotInThisVersion)
        }
    }
}

/// "2026-11-30" or "2026-11-30 18:00" as naive local seconds.
fn parse_until(text: &str) -> Result<i64, String> {
    let t = text.trim();
    jbod_core::clock::parse_local(t)
        .or_else(|| jbod_core::clock::parse_local(&format!("{t} 00:00")))
        .ok_or_else(|| format!("`{text}` is not a date (try 2026-11-30 or \"2026-11-30 18:00\")"))
}

fn local_text(naive_seconds: i64) -> String {
    jbod_core::clock::format_local(naive_seconds).replace('T', " ")
}

fn ack_cmd(id: Option<String>, for_: Option<String>, until: Option<String>, forever: bool, note: &str, list: bool) -> Result<Exit, String> {
    if list {
        let acks = store::load_acks().map_err(|e| e.to_string())?;
        print!("{}", render::acks_list(&acks, localtime::now_utc_epoch()));
        return Ok(Exit::Fine);
    }
    let id = id
        .map(|i| i.trim().to_lowercase())
        .filter(|i| !i.is_empty())
        .ok_or("say which finding: jbod ack ID (the id is in jbod status and attention.md), or jbod ack --list")?;
    let (fleet, cfg) = collect(Skips { no_live: false, no_guard: false });
    let mut issues = notify::issues_from_items(&fleet);
    // what only `watch` lists (a drive left on, its own damaged files) can be acknowledged by the id `watch` printed
    let on_since = store::load_watch_state().map(|s| s.on_since).unwrap_or_default();
    let (watch_issues, _) = watch::check(&fleet, &cfg, localtime::now_epoch(), &on_since);
    for i in notify::issues_from_alerts(&fleet, &watch_issues) {
        if !issues.iter().any(|x| x.key == i.key) {
            issues.push(i);
        }
    }
    let hits: Vec<&Issue> = issues.iter().filter(|i| i.id.starts_with(&id)).collect();
    let issue = match hits.as_slice() {
        [] => return Err(format!("no listed finding has the id {id}: jbod status shows the ids of what is listed")),
        [one] => *one,
        many => {
            let list: Vec<String> = many.iter().map(|i| format!("{} {}", i.id, i.text)).collect();
            return Err(format!("{id} matches more than one finding; use more characters:\n  {}", list.join("\n  ")));
        }
    };
    let (now, local) = (localtime::now_utc_epoch(), localtime::now_local());
    let requested = match (for_, until) {
        (Some(f), _) => Some(notify::parse_duration(&f)?),
        (None, Some(u)) => {
            let secs = parse_until(&u)? - local;
            if secs <= 0 {
                return Err(format!("{u} is not in the future"));
            }
            Some(secs)
        }
        (None, None) => None,
    };
    let (secs, shortened) = notify::ack_duration(issue.code, requested, forever);
    let ack = notify::make_ack(issue, now, &local_text(local), &local_text(local + secs), secs, note)?;
    let ack_for_file = ack.clone();
    store::update_acks(|a| {
        a.acks.retain(|x| x.key != ack_for_file.key);
        a.acks.push(ack_for_file);
        Ok(())
    })
    .map_err(|e| e.to_string())??;
    println!("Acknowledged {}: {}", ack.id, ack.text);
    println!("  It stays listed in jbod status and still counts in the verdict. Reminders stop until {}.", ack.expires_at);
    if let Some(v) = ack.value_at_ack {
        println!("  They resume at once if the number rises above {v}.");
    }
    if let Some(s) = shortened {
        println!("  ({s})");
    }
    Ok(Exit::Fine)
}

fn unack_cmd(id: &str) -> Result<Exit, String> {
    let id = id.trim().to_lowercase();
    if id.is_empty() {
        return Err("say which acknowledgement: jbod unack ID (jbod ack --list shows them)".to_string());
    }
    store::update_acks(|a| {
        let matching: Vec<String> = a.acks.iter().filter(|x| x.id.starts_with(&id)).map(|x| x.key.clone()).collect();
        match matching.len() {
            0 => Err(format!("no acknowledgement has the id {id} (jbod ack --list shows them)")),
            1 => {
                a.acks.retain(|x| x.key != matching[0]);
                Ok(())
            }
            _ => Err(format!("{id} matches more than one acknowledgement; use more characters")),
        }
    })
    .map_err(|e| e.to_string())??;
    println!("Took back the acknowledgement {id}: reminders for it follow their normal schedule again.");
    Ok(Exit::Fine)
}

fn snooze_cmd(all: bool, drive: Option<String>, kind: Option<String>, for_: Option<String>, note: &str, clear: bool) -> Result<Exit, String> {
    if clear {
        let n = store::update_acks(|a| {
            let n = a.snoozes.len();
            a.snoozes.clear();
            Ok(n)
        })
        .map_err(|e| e.to_string())??;
        println!("Removed {n} snooze(s).");
        return Ok(Exit::Fine);
    }
    let (scope, drive, kind) = match (all, drive, kind) {
        (true, None, None) => ("all", String::new(), String::new()),
        (false, Some(d), None) => {
            let (fleet, _) = collect(Skips { no_live: false, no_guard: true });
            ("drive", resolve(&fleet, &d)?.name.clone(), String::new())
        }
        (false, None, Some(k)) => {
            let known: Vec<String> = jbod_core::types::Code::ALL.iter().map(|c| notify::code_name(*c)).collect();
            if !known.contains(&k) {
                return Err(format!("`{k}` is not a kind of finding. They are: {}", known.join(", ")));
            }
            ("kind", String::new(), k)
        }
        _ => return Err("say what to snooze: --all, --drive NAME or --kind CODE (jbod snooze --clear removes them)".to_string()),
    };
    let requested = for_.as_deref().map(notify::parse_duration).transpose()?;
    let (secs, shortened) = notify::snooze_duration(requested);
    let (now_local, until_epoch) = (localtime::now_local(), localtime::now_utc_epoch() + secs);
    let snooze = Snooze {
        scope: scope.to_string(),
        drive,
        kind,
        made_at: local_text(now_local),
        until: local_text(now_local + secs),
        until_epoch,
        note: note.to_string(),
    };
    let shown = snooze.clone();
    store::update_acks(|a| {
        a.snoozes.push(snooze);
        Ok(())
    })
    .map_err(|e| e.to_string())??;
    let what = match scope {
        "all" => "everything".to_string(),
        "drive" => format!("drive {}", shown.drive),
        _ => format!("findings of kind {}", shown.kind),
    };
    println!("Snoozed {what} until {}. A failure or an alert is never snoozed, and a finding still open when this ends is told again.", shown.until);
    if let Some(s) = shortened {
        println!("  ({s})");
    }
    Ok(Exit::Fine)
}

/// Is the suite able to do its job? Every check says ok, warn, fail or unknown; a check that could not be made is unknown, never ok.
/// The state folder check for the window, which writes nothing: it looks at the folder and its attributes instead of creating a probe file.
fn state_folder_without_writing(home: &std::path::Path) -> jbod_core::doctor::Check {
    use jbod_core::doctor::{Check, CheckState};
    let name = "State folder";
    match std::fs::metadata(home) {
        Ok(m) if m.is_dir() && !m.permissions().readonly() => Check {
            name,
            state: CheckState::Ok,
            detail: format!("{} exists and is not marked read-only (the window does not write a probe file; `jbod doctor` does)", home.display()),
        },
        Ok(m) if m.is_dir() => Check { name, state: CheckState::Warn, detail: format!("{} is marked read-only", home.display()) },
        Ok(_) => Check { name, state: CheckState::Fail, detail: format!("{} is not a folder", home.display()) },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Check { name, state: CheckState::Ok, detail: format!("{} does not exist yet; the first `jbod watch` creates it", home.display()) }
        }
        Err(e) => Check { name, state: CheckState::Unknown, detail: format!("{}: {e}", home.display()) },
    }
}

/// `write_probe`: the command creates and removes a probe file to prove the folder is writable; the window never does.
fn doctor_checks(write_probe: bool) -> Vec<jbod_core::doctor::Check> {
    use jbod_core::doctor::{self, CheckState};
    let home = store::home();
    let folder = if write_probe {
        let probe = std::fs::create_dir_all(&home).and_then(|()| {
            let p = home.join("doctor.probe");
            std::fs::write(&p, b"probe")?;
            std::fs::remove_file(&p)
        });
        doctor::state_folder(probe.map_err(|e| e.to_string()), &home.display().to_string())
    } else {
        state_folder_without_writing(&home)
    };
    let cfg = store::load_config();
    let limit_days = cfg.as_ref().map(|c| c.stale_days).unwrap_or(7.0);
    let event_hours = cfg.as_ref().map(|c| c.event_hours).unwrap_or(24);
    let inventory = sources::load_inventory();
    let started = std::time::Instant::now();
    let events = sources::load_events(event_hours);
    let events_ms = started.elapsed().as_millis();
    let (_, history) = store::load_history_report();
    let heartbeat = store::load_heartbeat();
    let now_epoch = localtime::now_utc_epoch();
    let last = heartbeat.as_ref().ok().and_then(|h| h.as_ref()).map(|h| jbod_core::types::LastCheck {
        finished_at: h.finished_at.clone(),
        age_hours: Some(jbod_core::clock::round1((now_epoch - h.finished_at_epoch) as f64 / 3600.0)),
        last_ok_at: h.last_ok_at.clone(),
        last_ok_age_hours: h.last_ok_at_epoch.map(|e| jbod_core::clock::round1((now_epoch - e) as f64 / 3600.0)),
    });
    // the task file makes one task with both triggers; the two commands make two. Whichever is there is what is checked.
    let single = sources::query_task(jbod_core::schedule::TASK_SINGLE);
    let task_checks = if matches!(single, jbod_core::doctor::TaskView::NotFound) {
        vec![
            doctor::task(&sources::query_task(jbod_core::schedule::TASK_EVERY_4_HOURS), jbod_core::schedule::TASK_EVERY_4_HOURS),
            doctor::task(&sources::query_task(jbod_core::schedule::TASK_AT_LOGON), jbod_core::schedule::TASK_AT_LOGON),
        ]
    } else {
        vec![doctor::task(&single, jbod_core::schedule::TASK_SINGLE)]
    };
    let mut checks = vec![
        folder,
        doctor::config(cfg.as_ref().map(|_| ()).map_err(|e| e.to_string())),
        doctor::acks(store::load_acks().map(|a| a.acks.iter().filter(|x| now_epoch < x.expires_at_epoch).count()).map_err(|e| e.to_string())),
        doctor::inventory_age(if inventory.info.ok { inventory.info.age_hours } else { None }, limit_days),
        doctor::event_query(if events.info.ok { Ok(events_ms) } else { Err(events.info.detail.clone()) }),
        doctor::smartctl(sources::find_smartctl().map(|p| p.display().to_string())),
    ];
    checks.extend(task_checks);
    checks.push(match channel::registered() {
        Ok(true) => doctor::Check { name: "Toast channel", state: CheckState::Ok, detail: "set up: a finding that is due is shown as a toast".to_string() },
        Ok(false) => doctor::Check {
            name: "Toast channel",
            state: CheckState::Warn,
            detail: "not set up: nothing pops up (findings are still in attention.md, the heartbeat and the window). `jbod notify --register` sets it up"
                .to_string(),
        },
        Err(e) => doctor::Check { name: "Toast channel", state: CheckState::Unknown, detail: e },
    });
    checks.extend([doctor::heartbeat(last.as_ref(), 4.0), doctor::history_lines(&history)]);
    // the drop ledger: without it a dock that dropped last week is gone from the circular Windows log
    let ledger = store::load_drops(false);
    checks.push(doctor::drop_ledger(&ledger.status, now_epoch));
    // which program is running: a debug build is not what a scheduled task should point at
    let hooked = std::env::var(jbod_sys::hooks::PROGRAM).ok().filter(|p| !p.is_empty());
    let exe = hooked.clone().unwrap_or_else(|| std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default());
    let release = std::env::current_exe()
        .ok()
        .filter(|_| hooked.is_none())
        .and_then(|p| p.parent().and_then(|d| d.parent()).map(|t| t.join("release").join("jbod.exe")))
        .map(|p| p.is_file());
    checks.push(doctor::build(&exe, release));
    if let Err(e) = &heartbeat {
        checks.push(doctor::Check { name: "heartbeat.json", state: CheckState::Fail, detail: e.to_string() });
    }
    checks
}

fn doctor_cmd(json: bool) -> Result<Exit, String> {
    use jbod_core::doctor::{self, CheckState};
    let checks = doctor_checks(true);
    let worst = doctor::worst(&checks);
    if json {
        println!("{}", serde_json::to_string_pretty(&checks).map_err(|e| e.to_string())?);
    } else {
        print!("{}", render::doctor(&checks));
    }
    Ok(match worst {
        CheckState::Fail => Exit::Attention,
        CheckState::Unknown => Exit::CouldNotDetermine,
        _ => Exit::Fine,
    })
}

/// Print the commands that schedule the watch. They are for the person to run in a normal PowerShell window: nothing is created here.
fn schedule_cmd(xml: bool, exe: Option<String>) -> Result<Exit, String> {
    let exe = match exe {
        Some(e) => e,
        None => std::env::current_exe().map_err(|e| format!("cannot tell where this program is: {e}; pass --exe PATH"))?.display().to_string(),
    };
    if xml {
        print!("{}", taskxml::task_xml(&exe));
        return Ok(Exit::Fine);
    }
    let [every, logon] = jbod_core::schedule::schtasks_lines(&exe);
    println!("Two commands for you to run in a normal (not elevated) PowerShell window. The suite creates nothing itself.");
    println!("The task runs as you, only while you are logged on, at the lowest privilege.\n");
    println!("Every 4 hours:\n  {every}\n");
    println!("At logon, a minute after you sign in:\n  {logon}\n");
    println!("To also run a missed start as soon as the PC is back, use the task file instead (one task, both triggers):");
    println!("  jbod schedule --xml | Out-File -Encoding Unicode jbod-watch.xml");
    println!("  schtasks /create /tn \"JBOD Watch\" /xml jbod-watch.xml /it /f\n");
    println!("Until the windowless watcher exists a console window flashes when the task runs. `jbod doctor` shows whether the task ran and what it returned.");
    Ok(Exit::Fine)
}

/// One drive's recorded readings as JSON for the window's History tab: oldest first, nothing smoothed.
fn history_json(
    fleet: &Fleet,
    d: &jbod_core::types::Drive,
    hist: &std::collections::BTreeMap<String, Vec<jbod_core::types::HistoryRecord>>,
) -> serde_json::Value {
    let mut recs = jbod_core::model::records_for(hist, &d.serial, &d.identity, &d.name, jbod_core::model::serial_is_shared(fleet, d));
    recs.sort_by_key(|r| jbod_core::clock::parse_local(&r.smart_date).unwrap_or(i64::MIN));
    let readings: Vec<serde_json::Value> = recs
        .iter()
        .map(|r| {
            let counters = if r.counters.is_empty() { jbod_core::summary::parse_summary(&r.summary) } else { r.counters.clone() };
            serde_json::json!({
                "smartDate": r.smart_date,
                "hours": counters.get("hours"),
                "health": r.health,
                "counters": jbod_core::explain::counters_line(&counters),
                "usedGB": r.used_gb,
            })
        })
        .collect();
    let first = recs.first().map(|r| r.smart_date.clone()).unwrap_or_default();
    let last = recs.last().map(|r| r.smart_date.clone()).unwrap_or_default();
    let span = match (jbod_core::clock::parse_local(&first), jbod_core::clock::parse_local(&last)) {
        (Some(a), Some(b)) => Some((b - a) as f64 / 86_400.0),
        _ => None,
    };
    serde_json::json!({ "drive": d.name, "readings": readings, "first": first, "last": last, "spanDays": span })
}

/// The toast channel, run by the person: what it is, what it would write, and the three things that touch the machine (`--register`, `--unregister`, `--test`).
fn notify_cmd(test: bool, register: bool, unregister: bool) -> Result<Exit, String> {
    use jbod_core::toast;
    let key = format!(r"HKCU\{}", channel::key_path());
    if register {
        println!("Writing one value in your own part of the registry (no admin, nothing else):");
        println!("  {key}  DisplayName = \"{}\"", toast::DISPLAY_NAME);
        let done = channel::register()?;
        println!("Done: {done}.");
        println!("Next: jbod notify --test  (Windows can take a few seconds to show the first toast after this). To undo: jbod notify --unregister");
        return Ok(Exit::Fine);
    }
    if unregister {
        println!("{}.", channel::unregister()?);
        println!("Until it is registered again nothing is sent: the findings are still in attention.md, the heartbeat and the window.");
        return Ok(Exit::Fine);
    }
    let registered = channel::registered();
    if test {
        match registered {
            Ok(true) => {}
            Ok(false) => {
                return Err(
                    "nothing was shown: the toast channel is not set up. Run `jbod notify --register` first (it writes one value, shown by that command)."
                        .to_string(),
                );
            }
            Err(e) => return Err(format!("nothing was shown: {e}")),
        }
        return match channel::deliver(&toast::test_toast(), localtime::now_utc_epoch()) {
            channel::Delivery::Sent(how) => {
                println!("Toast: {how}.");
                println!(
                    "Handed over is not the same as seen: if nothing appeared, Focus Assist or Settings > System > Notifications > {} may be holding it back.",
                    toast::DISPLAY_NAME
                );
                println!("Nothing was recorded; no finding was marked as told.");
                Ok(Exit::Fine)
            }
            channel::Delivery::NotSetUp => Err("nothing was shown: the toast channel is not set up".to_string()),
            channel::Delivery::Failed(e) => Err(format!("the toast was not shown: {e}")),
        };
    }
    println!("Toast channel for the scheduled check (`jbod watch`)");
    match registered {
        Ok(true) => {
            println!("  Set up:  yes ({key} exists)");
            match channel::setting() {
                Ok(s) => println!("  Windows: notifications for \"{}\" are {s}", toast::DISPLAY_NAME),
                Err(e) => println!("  Windows: could not be asked ({e})"),
            }
        }
        Ok(false) => {
            println!("  Set up:  no. Nothing is sent, and `watch` says so each run.");
            println!("  To set up: jbod notify --register  (writes {key}  DisplayName = \"{}\")", toast::DISPLAY_NAME);
        }
        Err(e) => {
            println!("  Set up:  could not tell ({e})");
            return Ok(Exit::CouldNotDetermine);
        }
    }
    println!(
        "  Tier 1 findings (data at risk) toast, a tier 2 digest goes out at most once a day, never before 09:00; nothing is ever sent in the middle of a run that failed to read."
    );
    Ok(Exit::Fine)
}

/// The window. It reads and shows; it never runs a command and never writes. Each request is answered from what the same code as `status`, `explain`, `history` and `doctor` would print.
fn ui_cmd(port: u16, no_open: bool) -> Result<Exit, String> {
    store::set_read_only();
    let providers = jbod_ui::Providers {
        status: Box::new(|| {
            let (fleet, cfg) = collect(Skips { no_live: false, no_guard: false });
            let mut v = serde_json::to_value(&fleet).map_err(|e| e.to_string())?;
            // which event keys the verdict counts, from the one table the verdict uses: the page lists the others as "not an alert" and decides nothing itself
            if let Some(o) = v.as_object_mut() {
                o.insert("storageTrouble".to_string(), serde_json::json!(jbod_core::model::STORAGE_TROUBLE));
                // the rat crew, from the one pure function both the Crew tab and the 3D meeting draw: a skin over the verdicts above, joined to a drive by its id
                o.insert("crew".to_string(), serde_json::to_value(jbod_core::crew::crew(&fleet.drives)).map_err(|e| e.to_string())?);
                // the lookout: the scheduled check's proof of life, judged by the rule `doctor` uses (a 4-hourly schedule), so the room invents no threshold
                let beat = jbod_core::doctor::heartbeat(fleet.last_check.as_ref(), 4.0);
                o.insert("lookout".to_string(), serde_json::json!({ "state": beat.state, "detail": beat.detail, "ran": fleet.last_check.is_some() }));
                // two clocks: a snooze ends on the local wall clock the notifier keeps, a stay is measured on real seconds
                let (now, now_local) = (localtime::now_epoch(), localtime::now_local());
                // the room for space: the same rows `capacity` prints, each joined to its drive by identity (growth and days to the guardrail are only there when the history can say)
                let hist = store::load_history();
                let forecast: Vec<serde_json::Value> = capacity::rows_by_identity(&fleet, &hist)
                    .into_iter()
                    .filter_map(|(id, row)| {
                        let mut r = serde_json::to_value(&row).ok()?;
                        r.as_object_mut()?.insert("id".to_string(), serde_json::json!(id));
                        Some(r)
                    })
                    .collect();
                o.insert("capacity".to_string(), serde_json::Value::Array(forecast));
                // reminders on hold: null when the acknowledgement file cannot be read (that is not "none"), otherwise the snoozes still running
                let snoozes = match store::load_acks() {
                    Ok(a) => serde_json::json!(
                        a.snoozes
                            .iter()
                            .filter(|s| s.until_epoch > now_local)
                            .map(|s| serde_json::json!({ "scope": s.scope, "drive": s.drive, "kind": s.kind, "until": s.until, "note": s.note }))
                            .collect::<Vec<_>>()
                    ),
                    Err(_) => serde_json::Value::Null,
                };
                o.insert("snoozes".to_string(), snoozes);
                // how long each drive expected offline has been switched on, from what the scheduled check recorded; null when that record cannot be read
                let stays = match store::load_watch_state() {
                    Ok(st) => serde_json::json!({ "maxHours": cfg.offline_max_hours, "stays": watch::offline_stays(&fleet, &cfg, now, &st.on_since) }),
                    Err(_) => serde_json::Value::Null,
                };
                o.insert("offlineStays".to_string(), stays);
            }
            serde_json::to_string(&v).map_err(|e| e.to_string())
        }),
        detail: Box::new(|kind, arg| match kind {
            "doctor" => serde_json::to_string(&doctor_checks(false)).map_err(|e| e.to_string()),
            "explain" | "history" => {
                let (fleet, cfg) = collect(Skips { no_live: false, no_guard: true });
                // the window asks by identity (a letter can be claimed twice, a serial shared); a command line asks by letter, serial or name
                let by_identity: Vec<&jbod_core::types::Drive> = fleet.drives.iter().filter(|d| !arg.is_empty() && d.identity == arg).collect();
                let d = if by_identity.len() == 1 { by_identity[0] } else { resolve(&fleet, arg)? };
                if kind == "explain" {
                    serde_json::to_string(&jbod_core::explain::explain(&fleet, d, &cfg)).map_err(|e| e.to_string())
                } else {
                    serde_json::to_string(&history_json(&fleet, d, &store::load_history())).map_err(|e| e.to_string())
                }
            }
            other => Err(format!("no such question: {other}")),
        }),
        version: env!("CARGO_PKG_VERSION").to_string(),
    };
    let running = jbod_ui::start(jbod_ui::Config { port, providers, background: true })?;
    let url = running.url();
    // a closed stdout (a pipe nobody reads any more) must not end the window: print errors are ignored
    {
        use std::io::Write as _;
        let mut out = std::io::stdout();
        let _ = writeln!(out, "JBOD window: {url}");
        let _ = writeln!(out, "It only reads: GET and HEAD on 127.0.0.1, no command is run from it. Press Ctrl+C to stop.");
        let _ = out.flush();
    }
    if !no_open {
        let mut cmd = std::process::Command::new("cmd");
        cmd.args(["/C", "start", "", &url]);
        let _ = std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000).spawn();
    }
    running.wait();
    Err("the window's server stopped".to_string())
}

fn bays(set: Option<Vec<String>>, confirm: Option<i64>) -> Result<Exit, String> {
    let fleet = quick();
    if let Some(args) = set {
        let bay: i64 = args[0].parse().map_err(|_| "the bay must be a number".to_string())?;
        let d = resolve(&fleet, &args[1])?;
        if let Some(other) = fleet.drives.iter().find(|x| x.bay == Some(bay) && x.identity != d.identity) {
            return Err(format!("bay {bay} is already recorded for {}. Move that one first.", other.name));
        }
        let choice = config_key(&fleet, d)?;
        let name = d.name.clone();
        store::update_config(|c| {
            file_under(c, &choice, |e| {
                e.bay = Some(bay);
                e.bay_confirmed = Some(false);
            });
            Ok(())
        })
        .map_err(|e| e.to_string())??;
        println!("Recorded: {name} is in bay {bay} (not yet confirmed). Switch that bay off and see which drive disappears, then:  jbod bays --confirm {bay}");
        return Ok(Exit::Fine);
    }
    if let Some(bay) = confirm {
        let in_bay: Vec<&jbod_core::types::Drive> = fleet.drives.iter().filter(|x| x.bay == Some(bay)).collect();
        if in_bay.len() > 1 {
            return Err(format!(
                "more than one drive is recorded in bay {bay} ({}): fix the bay map first, nothing was confirmed.",
                in_bay.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
        let d = in_bay.first().ok_or_else(|| format!("no drive is recorded in bay {bay}."))?;
        let choice = config_key(&fleet, d)?;
        let name = d.name.clone();
        store::update_config(|c| {
            file_under(c, &choice, |e| e.bay_confirmed = Some(true));
            Ok(())
        })
        .map_err(|e| e.to_string())??;
        println!("Confirmed: bay {bay} is {name}.");
        return Ok(Exit::Fine);
    }
    print!("{}{}", render::caveats(&fleet, &["inventory", "live"]), render::bays(&fleet));
    Ok(caveat_exit(&fleet, &["inventory", "live"]))
}

/// A read-only view built from an input that was not read, or with settings that were not applied, cannot call itself complete: exit 4 beside the note it printed.
/// The inputs a per-drive view is built from: the event log and Copy Guardian are not among them, so a failure to read those is not a reason to distrust the view.
const HEALTH_INPUTS: &[&str] = &["inventory", "live", "history"];

fn caveat_exit(fleet: &Fleet, depends_on: &[&str]) -> Exit {
    if render::caveats(fleet, depends_on).is_empty() { Exit::Fine } else { Exit::CouldNotDetermine }
}

/// The history file as the suite reads it, and the one writer that cleans it: lines that cannot be read are moved to history.bad.jsonl, never deleted.
fn history(repair: bool) -> Result<Exit, String> {
    let (_, info) = store::load_history_report();
    if !info.ok {
        return Err(format!("history.jsonl could not be read: {}", info.detail));
    }
    if !repair {
        println!("history.jsonl: {}", info.detail);
        for w in &info.warnings {
            println!("  ! {w}");
        }
        return Ok(if info.warnings.is_empty() { Exit::Fine } else { Exit::Attention });
    }
    let (kept, moved) = store::repair_history().map_err(|e| e.to_string())?;
    if moved == 0 {
        println!("history.jsonl has no damaged lines ({kept} reading(s)); nothing was changed.");
    } else {
        println!("Moved {moved} damaged line(s) to history.bad.jsonl; {kept} reading(s) stay in history.jsonl.");
    }
    Ok(Exit::Fine)
}

fn main() {
    let code = match run(Cli::parse()) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("{msg}");
            Exit::Attention
        }
    };
    std::process::exit(code.code());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clap_tree_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn the_registry_lists_every_flag_of_every_command() {
        let cli = Cli::command();
        for doc in registry::COMMANDS {
            let sub = cli.find_subcommand(doc.name).unwrap_or_else(|| panic!("clap has no `{}`", doc.name));
            let mut real: Vec<String> =
                sub.get_arguments().filter_map(|a| a.get_long()).filter(|l| *l != "help" && *l != "version").map(|l| format!("--{l}")).collect();
            real.sort();
            let mut listed: Vec<String> = doc.flags.iter().map(|f| f.to_string()).collect();
            listed.sort();
            assert_eq!(real, listed, "the flags of `jbod {}` and the registry differ", doc.name);
        }
    }
}
