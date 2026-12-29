# The commands, for an agent

Generated from `crates/cli/src/registry.rs`: the table and the exit codes below are replaced by `python tools\update_docs.py`, and a test fails when this file and the registry disagree. The same list is `jbod docs --json`.

How an agent uses them:

- Start with `jbod status --json`. `verdict` is ATTENTION, UNKNOWN or OK, and `canStateOk` is the only field to read before writing "everything is fine". `needsAttention` lists what to look at, `unknowns` what could not be read or judged, `coverage.notChecked` what was not read, and `nextSteps` the commands that address them.
- A `nextSteps` entry has `effect` (read-only, writes-suite-state, changes-drive, needs-admin) and `runBy` (agent-ok, user-only). Run only `agent-ok` ones; print a `user-only` command for the person to run.
- `ack`, `unack` and `snooze` silence reminders. They state the person's decision: do not run them unasked. An acknowledgement never changes the verdict, a failure or an alert cannot be acknowledged or snoozed, and one lapses by itself and reopens when its number rises.
- A command that finds a damaged state file keeps a copy beside it (`*.damaged`); the copy is replaced the next time the same file is found damaged.
- The suite never elevates itself, formats, repairs, deletes or encrypts. `backup-day` changes a drive only after a preview and a typed yes, in the terminal.
- `jbod watch --scheduled` is what the scheduler runs. `heartbeat.json` says when it last ran and when it last read every input; `attention.md` is the plain-text account.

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
