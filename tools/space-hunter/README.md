# space-hunter
Finds what is using space on a Windows drive, prints a ranked reclaim plan, and moves big caches to a drive with room.
Scanning and planning are read-only, and every delete is a PowerShell command you run yourself. Only `move --yes` and
`back --yes` change a drive: a move keeps the original until you delete it, and can be undone.
Besides that it writes only in its home folder, `%USERPROFILE%\.space-hunter` (or `%SPACE_HUNTER_HOME%`).

```powershell
space-hunter plan C: D:
```

| Command | What you see |
|---|---|
| `scan C: [--top 25] [--min-mb 1024] [--no-save]` | Where the space sits: folders are opened until each row is something to act on (a cache, a game, a build folder), with GB, last-changed date and kind. Also how much of Windows' "used" figure the read found. Then what changed since the last saved read: the folders that grew or shrank by 1 GB or more (`--min-mb`), new and removed folders marked. Saves the read in FileGraph's SQLite format (`filegraph.db`) unless `--no-save`. |
| `plan C: D: [--min-mb 100]` | Reclaimable items, biggest first: GB, kind, when it last changed, the command to run and what happens after. Per drive: used %, the limit, and the % the plan would bring it to. Runs none of the commands. |
| `ui C: D: [--port 8787] [--no-open]` | The plan, what could move, the moves so far, the folder lists and the changes since the last saved read in a local page at http://127.0.0.1:8787/, opened in your browser unless `--no-open`. Copy buttons per command; the Stop button or Ctrl+C ends it. |
| `room 400 [C: D:]` | Where to get 400 GB free, on one drive if possible: free space now, after each drive's plan, and within its limit. Without drives it checks every SSD. |

## Moving caches
| Command | What you see |
|---|---|
| `caches C: [--min-mb 100]` | Caches that could move, biggest first. |
| `move <folder>... [--to D:] [--any] [--yes]` | The plan with exact sizes, and the destination drive's use before and after against its limit. With `--yes` it moves. Several folders move together or not at all. `--any` allows a folder that is not a known cache. |
| `moves` | Every move: whether it is still in place, and leftovers with their delete commands. Exit code 5 when one is not in place. |
| `back <number> [--yes]` | Undoes a move. |

A move copies the folder to `<drive>:\cache-mover\<letter>\<path>`, renames the original to `<name>.cache-mover-old`, checks
every file, and leaves a junction at the old path, so programs keep using it. If a step fails, the original goes back.
Windows refuses the rename while a program has a file inside open, and then nothing changes. The temp folder moves by
pointing `TEMP` and `TMP` at the new folder. A junction needs its drive connected.

This was the separate tool cache-mover. Its record and settings in `%USERPROFILE%\.cache-mover` are used where they are,
so earlier moves show here and can be undone. Without that folder, `moves.tsv` is in space-hunter's home folder.

## What it recognizes
- **Rust build output**: any folder with cargo's `.rustc_info.json`. Three or more side by side (a shared build folder) are one item whose command removes only those folders.
- **Caches**: cargo, npm, Gradle, Maven, NuGet, pip, GPU shader caches, and any folder carrying a `CACHEDIR.TAG`.
- **Temp folders** (`%TEMP%`, `%WINDIR%\Temp`), with their three biggest parts named.
- **Mod download archives**: Mod Organizer 2 / Wabbajack `downloads` folders (archives with `.meta` files) and Vortex download folders. Installed mods keep working without them.
- **Steam**: unfinished downloads per game, with the game's name and progress from its appmanifest; Wallpaper Engine workshop wallpapers with the biggest titles (remove by unsubscribing: deleted files come back from Steam). Installed games are named in `scan`, never in the plan.
- **Git worktrees** that are orphaned or unchanged for 30 days, the Recycle Bin, AI model folders, installers in Downloads older than 14 days.

## Settings
`%USERPROFILE%\.space-hunter\config.toml`, one line per drive limit (percent of the drive used):

```toml
limit.C = 80
limit.D = 85
```

`to = D:` is where moves go when `--to` is not given. A move that would pass a drive's limit is refused (90% without a line).
A drive without a line shows "no limit set" in the plan. The plan header also shows the Storage Sense settings it read.
Drives in a USB dock often report no drive type; `kind.E = ssd` (or `hdd`) tells `room` which ones are SSDs.
`skip = D:\Some\Folder` (one line per folder, any letter case) keeps every command out of that folder: it is
not opened, counted, compared or put in a plan, and the scan names it under "Not opened". A whole drive cannot be skipped.

## Notes
- Sizes are space on disk: cloud-only files (OneDrive, Dropbox) count as 0, and sparse or NTFS-compressed files count what they use.
- A file with several hard links counts once per link, as in Explorer, so a read can come out slightly above Windows' figure.
- Run it from your own terminal. Inside a packaged app (for example the Claude desktop app) Windows can show that app's private copy of `%LOCALAPPDATA%` folders as well, which counts them twice.

## Build
`.\gate.ps1` runs fmt, clippy and the tests. To build somewhere other than `.\target`, copy
`.cargo\config.example.toml` to `.cargo\config.toml` (git-ignored). The GNU toolchain needs WinLibs on PATH;
`gate.ps1` and `run.ps1` add it.

Not built: an MFT fast path (`ntfs-reader`, needs an admin prompt). The folder walk is the only read path.
