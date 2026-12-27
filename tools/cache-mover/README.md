# cache-mover

Moves big caches that programs rebuild (Rust build output, package caches, the temp folder, GPU shader
caches, game launcher caches, mod download archives) from a full drive to one with room, and leaves a
junction in their place so programs keep using the same path. Every move and undo is a dry run unless
`--yes` is given. It never deletes: the original is kept as `<name>.cache-mover-old`, and the command to
delete it is printed for you to run.

```powershell
cache-mover list C:
cache-mover move C:\Users\you\.nuget\packages --to D:
```

| Command | What you see |
|---|---|
| `list <drive or folder>... [--min-mb 100]` | Movable caches, biggest first: GB, file count, kind, last change. Drive use and its limit at the top. |
| `move <folder>... [--to <drive>] [--any] [--yes]` | The plan with exact sizes: where it goes, the destination drive's use before and after against its limit, and whether that drive is on USB. With `--yes` it moves. Several folders are checked together against the destination's room and limit, and if any cannot move, none moves. `--any` allows a folder that is not a known cache. |
| `status` | Every move: whether the junction still points to the copy, whether the copy can be reached (and if not, whether its drive is disconnected), and leftovers with their delete commands. A junction that a clean-up replaced with a new folder gets the commands to delete the unused copies and move the new folder again. Ends with how many moves are not in place; exit code 5 when any is not. |
| `back <move number> [--yes]` | Undoes a move. Dry run first. |
| `ui [drive or folder]... [--port 8794] [--no-open]` | The moves and what could move in a local page at http://127.0.0.1:8794/, opened in your browser unless `--no-open`. Copy buttons per command; the page runs none. The Stop button or Ctrl+C ends it. |

Exit codes: 0 done, 2 usage, 3 refused or not found, 4 stopped partway (the original is back in place), 5 `status` found a move not in place.

## How a move works
1. Copies the folder to `<drive>:\cache-mover\<letter>\<path>` while it stays in place.
2. Renames the original to `<name>.cache-mover-old`. Windows refuses this while a program has a file inside
   open, so a folder in use is refused with nothing changed; the partial copy is reused by the next run.
3. Copies anything that changed in between, then checks every file's length against the original.
4. Makes a junction at the old path. If any step fails, the original is renamed back.

The temp folder is always in use, so it moves differently: the user's `TEMP` and `TMP` are pointed at the new
folder. Programs started afterwards use it; the old folder can be emptied after a restart.

`back` removes the junction (the link only) and renames the old copy back. If you already deleted the old copy,
it copies the files back from the other drive first and checks them.

## What it recognizes
Everything space-hunter recognizes as a rebuildable cache (Rust build output by its `.rustc_info.json`,
cargo, npm, Gradle, Maven, NuGet, pip, GPU shader caches, AI model folders, mod download archives, any folder
with a `CACHEDIR.TAG`, the user's temp folder), plus the Epic launcher download and web caches and Steam's web
cache. Games, Steam-managed folders, git worktrees, Windows folders and the drive roots are never moved.

## Settings
`%USERPROFILE%\.cache-mover\config.toml` (or `%CACHE_MOVER_HOME%\config.toml`):

```toml
to = D:          # where moves go when --to is not given; a drive or a folder
limit.D = 85     # used-space limit in percent; a move that would pass it is refused
```

A drive with no `limit.X` line here uses space-hunter's line for it (`%USERPROFILE%\.space-hunter\config.toml`),
so a limit set for both tools lives in one place; with neither, the limit is 90%. The plan says which applied.
Folders named by space-hunter's `skip = <folder>` lines are never listed or moved, and neither is a folder that holds one.

The move record is `moves.tsv` in the same folder.

## Notes
- A junction needs the destination drive connected. While it is disconnected, programs that use a moved
  folder find it missing; the plan says when the destination is on USB.
- `cargo clean` on a moved build folder removes the junction, and the next build makes a new folder on the
  original drive. `status` shows this and prints the commands to move it again.
- Folders holding junctions or links are refused.

## Build
Needs the `space-hunter` folder next to this one (scan, recognizers, drive facts and the window come from it).
`.\gate.ps1` runs fmt, clippy and the tests. To build somewhere other than `.\target`, copy
`.cargo\config.example.toml` to `.cargo\config.toml` (git-ignored). The GNU toolchain needs WinLibs on PATH;
`gate.ps1` and `run.ps1` add it. Tests move test folders from the system temp folder into the build folder,
so they need the two on different drives (they say "skipped" otherwise).
