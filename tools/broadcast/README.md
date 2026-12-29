# broadcast

Write an instruction once, and every Claude Code project on this PC reads it. Claude Code is Anthropic's coding assistant. Claude Code loads the user-level `CLAUDE.md` (`%USERPROFILE%\.claude\CLAUDE.md`) at the start of every session in every folder, so a note written there reaches all projects at once. `broadcast` keeps its notes in one marked block of that file and never touches anything outside the block.

```
broadcast                                   # list the notes
broadcast add "Freeze releases until Friday" --until 12/20/2026
broadcast add "Prefer prebuilt binaries" --dry-run    # show the change, write nothing
broadcast edit n2 "New wording"
broadcast edit n2 --until 2027-01-15        # or --no-until
broadcast remove n2 n3                      # alias: rm
broadcast remove --expired
broadcast paste                             # plain text for claude.ai project instructions
broadcast paste --copy                      # the same, onto the clipboard
broadcast where                             # which file, its state, its backup
```

Dates: `2026-12-31`, `12/31/2026` or `"Dec 31, 2026"`. A note with an until date is marked expired in `list` after that day and left out of `paste`; `remove --expired` deletes those.

## In the file

```
<!-- broadcast:start (managed by the broadcast tool; change it with `broadcast`, not by hand) -->
## Notes for every project

Notes from the user that apply in every project. A note with an "until" date no longer applies after that date.

- [n1 · Dec 16, 2026 · until Dec 20, 2026] Freeze releases until Friday
<!-- broadcast:end -->
```

- The first write appends the block after the file's own text, or creates the file.
- Every write first copies the whole file to `CLAUDE.md.broadcast-backup` (one copy, replaced each time), then swaps the new file in with one rename.
- The file's line endings (CRLF or LF) are kept.
- A damaged block (a marker missing or doubled, or a hand-written line inside it) stops every command with exit code 6 and changes nothing.

## Projects (`--to`)

The hub registry (`%USERPROFILE%\.broadcast\hub.toml`) names each claude.ai Project and the folders it covers. With `--to <project>` (its key or its claude.ai name), every command works on `<folder>\CLAUDE.md` of each of that project's folders instead of the user-level file:

```
broadcast add "Intake freeze until the 20th" --to office --until 12/20/2026
broadcast edit n2 --to office "New wording"
broadcast remove n2 --to office
broadcast list --to office                  # the project's notes, and which folders are out of step
broadcast paste --to office --copy          # every-project notes, then that project's; expired ones left out
broadcast where --to office
broadcast status                            # one row per repo; read-only
broadcast scrub scan <folder>               # secrets and personal data before a release (release-scrub's commands)
broadcast watchdog                          # what the usage-limit watchdog recorded; read-only
broadcast ui [--port 8784] [--no-open]     # status, release check and usage limits on 127.0.0.1; read-only
```

The registry is a file you write. Without one, notes for every project work, and so do the window's other pages:

```toml
root = '..\Projects'        # where the folders are, from this file's own folder; the folder above it when left out
[project.garden]
claude_ai = "Garden"        # the claude.ai Project's name
folders = ["garden-app"]
```

- One id across the project: a new note takes the next id after the highest in any of its folders.
- Each folder follows the same rules as the user-level file (backup, one-rename swap, line endings kept). A folder that is missing, unreadable, damaged or lacks the named note is skipped and named; the other folders are still written, and the exit code is 6.
- If git tracks a folder's `CLAUDE.md`, the notes go to `CLAUDE.local.md` instead, and the repo's own `.git/info/exclude` is told to ignore it, so a note never becomes an edit to a committed file. `where` and `status` follow the file in use.
- The block's heading names the project (`## Notes for the Local Office project`).
- Registry folder names must be plain names under the registry root: no leading `\` or `/`, no `:`, no `..`, no repeats, and case differences count as the same folder.
- Worktrees (`<repo>-wt\<name>`) follow their main repo: `status` shows them, writes skip them.
- `status` columns: project, folder, branch, uncommitted files, last commit date, newest edit (the latest file date among the uncommitted files, blank when clean: a dirty repo with an old date is stalled work), last commit subject, `HANDOFF*.md` files, live notes (`-` no block, `damaged`). Git runs with `--no-optional-locks`, so nothing is written.
- `ui` serves a read-only page on `127.0.0.1` only (default port 8784): cards per folder with the last commit's subject, branch, uncommitted files, newest edit, handoff files and live notes; filter, sort, worktrees off by default. A dirty folder with no edit for 14 days is marked stalled. It answers only requests addressed to itself, from its own page, and only GET; every value is placed in the page as text. Nothing it does writes a file.

## Reach

- Claude Code sessions started after a change read it; open sessions see it after a restart.
- Cloud sessions and claude.ai projects do not read this file. For claude.ai project instructions, `broadcast paste --copy` and paste by hand.

## Settings

The file is `--file <path>`, else the `BROADCAST_FILE` environment variable, else `%USERPROFILE%\.claude\CLAUDE.md`.
The registry is `--hub <path>`, else `BROADCAST_HUB`, else `%USERPROFILE%\.broadcast\hub.toml`.

Exit codes: 0 ok, 2 bad usage, 3 no such note, 6 file unreadable, unwritable or damaged.

## Building

`.\gate.ps1` runs format, clippy and the tests. `cargo build --release` writes `target\release\broadcast.exe`.
