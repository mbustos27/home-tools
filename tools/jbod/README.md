# Drives (jbod)

One place to see and look after every drive on a Windows PC: internal drives, USB drives and drives in a dock. It says which ones need attention and why, how full each one is, and which ones dropped out.

- **For:** anyone with more than a couple of drives, above all several in a USB dock or enclosure.
- **When:** a drive vanished, something feels slow, a backup is due, or 300 GB needs a home.
- **Read-only:** it never formats, repairs, deletes or encrypts. It writes only its own notes in `~\.jbod-suite`.

`jbod ui` opens the window: a local page (127.0.0.1) with the verdict, every drive, why each has its verdict, history and the commands to copy. Its Crew tab shows each drive as a rat in a mafia crew, a skin over the same facts.

## What it reads

| Source | What it adds | Needed? |
|---|---|---|
| Windows | volumes, disks, BitLocker state and the storage events in the event log; no admin needed | always there |
| `~\.jbod-suite\inventory.json` (or `JBOD_INVENTORY`) | names, roles and SMART readings | optional; without it no drive has a SMART verdict, and the status says so |
| `~\.jbod-suite\guard.py` (or `JBOD_GUARD`), called Copy Guardian | your own backup checker, run as `python guard.py check --json` | optional |
| `~\.jbod-suite\config.json` | bays, limits, which drives should be online, and the dock's own USB devices | optional |

The inventory is a JSON list you or a script keeps, one entry per drive. Unknown fields may be left out:

```json
[{"Name": "Archive HDD", "Model": "WDC WD10EZEX", "Serial": "WD-EXAMPLE1", "Type": "HDD", "SizeGB": 931.5, "Connection": "USB dock",
  "Role": "archive", "Volumes": "E: Archive", "Connected": true, "SmartHealth": "PASSED", "SmartDate": "2026-01-15 09:00",
  "SmartSummary": "realloc 0, uncorrectable 0, CRC 0, hours 22,063", "Verdict": "OK"}]
```

To have a whole dock dropping out told apart from one drive, name the dock's USB devices in `config.json`, as Device Manager shows their instance paths:
`"dockDevices": ["VID_05E3&PID_0625"], "dockDataDevices": ["VID_05E3&PID_0625"]`.

## Build and check

```powershell
.\gate.ps1                              # fmt, clippy -D warnings, all tests (the gate every change passes)
cargo run -p jbod -- status --json
cargo run -p probe                      # what Windows lets a program without admin read
```

The GNU toolchain needs WinLibs (`dlltool`, `gcc`) on PATH: `gate.ps1` adds `%LOCALAPPDATA%\Programs\winlibs\mingw64\bin` itself.

## Commands

Generated from `crates/cli/src/registry.rs`; a test fails when it is out of date. For an agent: `docs/agent-commands.md`.

<!-- commands:begin -->
| Command | What it does | Effect | Run by | In Rust | Flags | Example |
|---|---|---|---|---|---|---|
| `jbod status` | the fleet view: drives, health, events, protection, alerts, and a verdict that says what was and was not read | read-only | an agent may | yes | `--json` `--brief` `--strict` `--no-live` `--no-guard` | `jbod status --brief` |
| `jbod health` | SMART counters and what changed since the last reading | read-only | an agent may | yes | `--no-live` `--no-guard` | `jbod health` |
| `jbod explain` | why a drive has its verdict: every rule, what it measured, what it compared with, and where that came from | read-only | an agent may | yes | `--json` `--no-live` `--no-guard` | `jbod explain R` |
| `jbod doctor` | can the suite do its job: its folder, files, inventory age, event log, smartctl, the scheduled task and the last check (a check it could not make is never ok) | writes the suite's own state (a probe file doctor.probe in the state folder, removed at once) | an agent may | yes | `--json` | `jbod doctor` |
| `jbod schedule` | print the two schtasks commands (or the task file with --xml) that run the watch every 4 hours and at logon; nothing is created | read-only | an agent may | yes | `--xml` `--exe` | `jbod schedule` |
| `jbod ack` | acknowledge one finding by its four-character id: reminders stop until it lapses or the number gets worse; it stays listed (`--list` shows them) | silences reminders (never the verdict) (acks.json) | the person only | yes | `--for` `--until` `--forever` `--note` `--list` | `jbod ack --list` |
| `jbod unack` | take an acknowledgement back | writes the suite's own state (acks.json) | the person only | yes | none | `jbod unack a3f9` |
| `jbod snooze` | hold back reminders for maintenance, for a drive, a kind of finding or everything, at most 7 days; never a failure or an alert | silences reminders (never the verdict) (acks.json) | the person only | yes | `--all` `--drive` `--kind` `--for` `--note` `--clear` | `jbod snooze --drive Library --for 4h` |
| `jbod bays` | which physical bay holds which drive | writes the suite's own state (config.json, with --set or --confirm) | the person only | yes | `--set` `--confirm` | `jbod bays` |
| `jbod expect` | say whether a drive should be online, offline (a backup between runs) or either | writes the suite's own state (config.json) | the person only | yes | none | `jbod expect L offline` |
| `jbod record` | append the current SMART readings to the history log | writes the suite's own state (history.jsonl) | an agent may | yes | none | `jbod record` |
| `jbod history` | what history.jsonl holds, or one drive's readings with their count and span; `--repair` moves unreadable lines to history.bad.jsonl | writes the suite's own state (history.jsonl and history.bad.jsonl, with --repair) | an agent may | yes | `--repair` | `jbod history R` |
| `jbod watch` | the check for a schedule: prints what needs attention, writes heartbeat.json and attention.md, records history, and keeps the new storage events in the drop ledger | writes the suite's own state (watch-state.json, watch.log, heartbeat.json, attention.md, notify-state.json, history.jsonl, drops.jsonl, drops-state.json, and acks.json when it drops a lapsed or expired entry (none with --dry-run)) | an agent may | yes | `--quiet` `--scheduled` `--dry-run` | `jbod watch --scheduled` |
| `jbod drops` | the drop ledger: keeps the storage events of the Windows logs (they are circular), and lists incidents, whether each hit the whole dock or one drive, and which drives | writes the suite's own state (drops.jsonl and drops-state.json (none with --no-capture); drops.bad.jsonl, and a damaged drops-state.json set aside as drops-state.damaged.json, with --repair; a new dated copy of the ledger with --compact) | an agent may | yes | `--json` `--days` `--no-capture` `--repair` `--compact` | `jbod drops` |
| `jbod capacity` | used space against each drive's guardrail, growth, and where a size would fit | read-only | an agent may | yes | `--need` | `jbod capacity --need 300` |
| `jbod docs` | the command list as Markdown (the README and docs/agent-commands.md carry it) or as JSON | read-only | an agent may | yes | `--markdown` `--json` | `jbod docs --json` |
| `jbod completions` | shell completions for PowerShell, bash, zsh or fish (jbod completions powershell) | read-only | an agent may | yes | none | `jbod completions powershell` |
| `jbod drill` | restore drill (not in the Rust version yet: Phase 6) | writes the suite's own state (a scratch folder) | the person only | no, Python | none | `jbod drill` |
| `jbod backup-day` | the guided routine for the offline backup drive (not in the Rust version yet: Phase 6) | changes a drive (the backup drive, after a preview and a yes) | the person only | no, Python | none | `jbod backup-day` |
| `jbod encrypt-check` | BitLocker readiness and the steps for you to run (not in the Rust version yet) | read-only | the person only | no, Python | none | `jbod encrypt-check` |
| `jbod notify` | the toast channel: shows whether it is set up; `--register` writes one registry value in your own account so toasts can appear, `--unregister` removes it, `--test` shows one test toast | changes a setting of your Windows account (with --register only: HKCU\Software\Classes\AppUserModelId\JbodSuite.Watch (one DisplayName value); --unregister removes it) | the person only | yes | `--test` `--register` `--unregister` | `jbod notify` |
| `jbod ui` | the window: a local page on 127.0.0.1 (GET only) with the verdict, every drive, why each verdict, history and the commands to copy; it runs nothing | read-only | the person only | yes | `--port` `--no-open` | `jbod ui --no-open` |

Exit codes:

- 0: fine
- 1: something needs attention, or a command failed
- 2: usage error
- 3: the command is not in this version yet (it still belongs to the Python suite)
- 4: could not determine: an input was not read or a drive could not be judged (`status --strict`; `watch --scheduled`)
<!-- commands:end -->

## Layout

| Crate | Job | May touch the machine? |
|---|---|---|
| `jbod_core` | verdict rules, parsers, alerts, watch and capacity rules, plain data in and out | **No**: a test fails the build if it touches the process, environment, file system, network or Windows |
| `jbod_sys` | files, state store (atomic writes, a lock, damaged-file refusal), process runner with timeouts, the sources, the clock | yes |
| `jbod` | the command line (clap) and the text views | through `jbod_sys` |
| `probe` | read-only checks of what Windows allows without admin | yes |

## Rules the code keeps

- Read-only by default. Only `bays`, `expect`, `record`, `history --repair`, `watch` and `drops` write, and only the suite's own state in `~\.jbod-suite` (`$JBOD_HOME`); every write is atomic (written beside, then replaced) or an append under a lock.
- A fact comes with its age and its source. A source that could not be read is reported as unavailable, never as "nothing found". The drop history is held to the same rule: no ledger, an unreadable ledger, a log channel that cannot be read here, or a ledger that fell behind a log that rolled past it is `drop history unavailable`, never "no drops". `unknown` is never `off`, and an unrecognised SMART summary is `UNKNOWN`, never `OK`.
- A damaged `config.json` is reported and never overwritten by defaults.
- Never cast a byte buffer to a struct reference (copy out with `read_unaligned`): the probe's first run panicked on exactly that.

## Test hooks

`JBOD_HOME`, `JBOD_INVENTORY`, `JBOD_LIVE_FILE`, `JBOD_EVENTS_FILE`, `JBOD_GUARD_FILE`, `JBOD_GUARD`, `JBOD_DROPS_FILE`, `JBOD_LOG_OLDEST`, `JBOD_DROPS_BLIND`, `JBOD_PROGRAM`, and `JBOD_NOW` ("2026-10-27 12:00": a fixed clock). (`JBOD_DROPS_FILE` replaces the Windows logs for the capture, `JBOD_LOG_OLDEST` the start of the log, `JBOD_DROPS_BLIND` makes one log channel unreadable, `JBOD_PROGRAM` is the path `doctor` reports as the running program).
