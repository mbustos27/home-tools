# library-rs

Keeps an offline library in order and lets you read it: Wikipedia and other reference works (ZIM files), books, documents and guides, on a drive of your own, with no internet. It answers three questions about every item: **where did it come from, why may it be held, and are its bytes still what they were.**

Read-only unless a command says otherwise. Never elevates, never opens an existing content file for writing, uses the network only in `fetch --apply`, and starts a program only in `serve --run` (a local web server on 127.0.0.1). `ui` is the suite's own read-only window, also on 127.0.0.1 only.

## Commands

```
library status  --root C:\library            size, and what the library rests on
library verify  --root C:\library [--quick]  re-hash everything; list missing, changed, unlisted, unsettled rights
library add     PATH... --source URL --basis public-domain [--note TEXT] [--apply]
library basis                                what each rights basis claims
library plan    --root C:\library --shelves shelves.csv [--shelf core] [--budget-gb 250] [--keep-free-gb 100]
library fetch   --root C:\library --shelves shelves.csv (--shelf core | --only ID)... [--apply]
library settle  PATH... --basis software --note TEXT [--change] [--apply]
library serve   --root C:\library [--port 8776] [--only WORD]... [--kiwix-serve PATH] [--run]
library ui      --root C:\library [--shelves shelves.csv] [--shelf-titles titles.csv] [--port 8777] [--serve-port 8776]
```

`ui` opens a read-only window on the library: a page on `http://127.0.0.1:8777/` (this machine only, Ctrl+C stops it). It is built from the rules in `docs/UX.md` (checkable page rules). Top to bottom: what is flagged (only when something is), the reader (running or not, with a Copy button for the command that starts it), a search with shelf buttons and State, Rights and Sort filters, the items (each with a Details block: dates, recorded hash, source, note), then the drive totals and, given `--shelves`, what the shelf list still lacks. Rules:
- **Sizes, not bytes.** Each request reads the manifest and the sizes on disk (one read answers requests for 3 seconds, so typing in the search box does not walk the drive; Refresh and the 30 s poll always read again). A row is *held* when it is listed, on disk and the recorded size; a same-size change is not visible here, `library verify` re-reads the bytes. The page says so.
- **An unreadable drive is an error, never a calm picture.** A locked or unplugged root, a missing manifest or a manifest with bad rows gives an error banner, a stamp that says the latest read failed and how old the shown read is, and dimmed panels. Folders the walk could not read are a flag, and the totals then say "in the part that was read".
- **It only reads.** GET and HEAD only; the Host header must name this address (no DNS rebinding); another Origin or Sec-Fetch-Site is refused; a strict Content-Security-Policy; nothing from library text is parsed as markup; every query text is length-limited. It never writes a file, never reads a file's bytes and never starts a program: the command to start kiwix-serve is shown with a Copy button, not run.
- **The view is the address.** `/?q=unknown&shelf=core&state=missing&basis=cc-by-sa&sort=size&theme=dark&size=large&keys=off`: search words (path, name, shelf, source, note, rights, state), shelf, state (`held`, `missing`, `changed`, `unlisted`), rights basis (or `none`), sort (`shelf`, `size`, `name`, `added`, `look`), theme, text size (`large`, `xlarge`), and `keys=off` to turn off the `/` shortcut. `/` focuses the search and Esc clears it.
- **Open in the reader.** When something answers on the `serve` port, each held ZIM gets an Open link to `<reader>/content/<file name without .zim>` (spaces become `_`, `+` becomes `plus`: libkiwix's rule for a ZIM handed over as a file). That link form is from the libkiwix source and has not been confirmed against a live reader.
- **Shelf names.** The shelf list names a shelf by an id (`core`); `--shelf-titles shelves\titles.csv` (columns `shelf,title,about`, at most 60 and 200 characters, one line of plain text) gives each a title for the shelf buttons and rows, and a one-line description shown under the buttons when that shelf is chosen. The search matches the title too. A shelf with no row keeps its id; a titles file with any bad row is refused whole (exit 4, with the lines).
- The default port, 8777, is clear of the `serve` port. A privileged port is usage (2); a port in use is could-not-determine (4). A root that cannot be read at the start is said on stderr and in the page, and the window stays up so it picks up once the drive is unlocked.

`serve` is how the ZIMs get read offline: it starts `kiwix-serve` over the library's ZIM files and prints the address to open in a browser. Without `--run` it only shows the ZIMs it would serve and the exact command. The rules:
- **Only vouched-for files.** A ZIM is served only if the manifest lists it and its size on disk matches the manifest. A missing, resized, half-finished or unlisted ZIM is skipped, and the reason is printed.
- **This machine only.** It passes `--address=127.0.0.1`, so nothing on the network can reach it, and a port under 1024 is refused. The default port is 8776, not 8080, which other local servers often use. A port already in use stops the run before the program starts.
- **The program is yours to unpack.** `serve` looks for `kiwix-serve.exe` under `tools` in the library (or takes `--kiwix-serve PATH`). If it is not there it prints the `Expand-Archive` command for the zip the library already holds. The suite never runs a program it downloaded on its own: `serve --run` is a command you give.
- The option spellings (`--address=ADDR`, `--port=PORT`, then the ZIM paths) are the ones in kiwix-tools' own `docs/kiwix-serve.rst`. That document does not state what `kiwix-serve` does with a ZIM it cannot open, so a real run is still to be watched.

`plan` lays the shelf list (what the library is meant to hold: `docs/SHELVES.md`, columns `id, shelf, name, method, url, bytes, basis, note, dest, sum`) against the manifest and prints what is held, what is still to fetch, a size estimate, and whether it fits the drive while keeping some space free. It never fetches anything. Sizes are estimates from listings; items with no size are counted separately so the total is never understated silently.

`fetch` downloads a named batch from the shelf list, one file at a time, and records each in the manifest. The rules:
- **Preview by default.** Without `--apply` it uses no network and writes nothing, not even folders; it shows what it would fetch. `--apply` needs `--shelf` or `--only`, so a fetch is never the whole list by accident.
- **https only**, an honest User-Agent, one file at a time, a pause between files (`--pause-secs`, default 3). A 429 or 503 ends the run instead of retrying.
- **Resumes, only when it is the same file.** A half-finished download stays as `<file>.library-part`, with the server's ETag (or Last-Modified) beside it in `<file>.library-meta`. The next run continues it with a `Range` request plus `If-Range`, so a server that now serves a different edition answers with the whole file and the old bytes are dropped. A partial file with no note of where it came from is started over. The SHA-256 covers the old and new bytes together.
- **Checks what the site publishes.** If the shelf row has a checksum address (`.sha256` or `.md5`), the download must match it. A mismatch sets the file aside as `<file>.library-bad`, never records it, and leaves it for `verify` to point at. If the checksum file cannot be read, the finished download stays as the part file and a rerun checks it.
- **Never overwrites.** A file already at the destination is left alone, and the move into place is a hard link, which fails if the name exists, so a file that appears at the last moment is not replaced (a drive without hard links, such as exFAT, gets the check and a rename). A destination folder that is a junction or link leading outside the library is refused. A `:` or another character Windows does not allow in a name is refused in a shelf destination and in `add`. Whether or not the site publishes a checksum, the manifest records the real SHA-256 and size, the source address, and the basis from the shelf row.
- **Space.** It refuses to start a file that will not fit while keeping `--keep-free-gb` free, and re-reads the free space per file (another job may be writing to the drive). When the server announces no size, the shelf list's estimate stands in and the space is looked at again every 64 MB.
- **One run at a time:** a lock file beside the manifest (`manifest.csv.library-lock`). A crash can leave it; the error names the file to delete.
- **This version fetches `download` rows only.** `rsync`, `mirror` and `manual` rows are skipped with a reason; naming one with `--only` ends at attention.

`--root` can also come from `LIBRARY_ROOT`. The manifest is `manifest.csv` inside the root unless `--manifest` says otherwise.

`add` shows what it would record and writes nothing until `--apply`. Relative paths are taken from the root; `.` is the whole library. It only appends rows: a listed file whose contents changed is refused, not replaced. A file named `*.library-bad` (a download that failed its checksum and was set aside by `fetch`) stops `add` before anything is written, so known-bad bytes are never recorded as held.

Exit codes: `0` fine, `1` needs attention, `2` usage, `4` could not determine (the folder or the manifest could not be read, e.g. the drive is locked or unplugged: nothing was judged, and it is never reported as a pass).

## The native app (`library-app`)

`library-app.exe` is the library as a native window: no browser, no web page, no other program. It reads the manifest and the sizes on disk like `library ui`, and it **reads the content too**: pick a ZIM
(Wikipedia and the other wikis) and read its articles inside the window, with title search, back and forward, and links between articles. Read-only: it lists files, reads the manifest, opens
files for reading, never writes (except the PNG that `--screenshot` names, which may not be inside the library) and never runs a program. A link to a web address is shown and never opened (the app is offline).

```
library-app [--root C:\library] [--shelves CSV] [--shelf-titles CSV] [--theme light|dark]
```

- **Library tab.** What is flagged (trouble first), a search over the items, shelf buttons with titles and counts, State/Rights/Sort filters, a list that stays fast with thousands of rows, the chosen item's details (dates, hash, source, note), and the drive's numbers along the bottom. The same words, rules and flags as the browser page (`library_core::flags`, `browse` and `view` are shared; the page keeps its own tested copy in `logic.js`). An unreadable drive is an error banner with the last good read dimmed, never a calm picture.
- **Read tab.** The ZIMs held at their recorded size, largest first (a zimgit library, a shelf of PDFs behind a script, opens on a list of its documents, and a click copies that PDF to `%TEMP%\offline-library-documents` and lets Windows open it; any other small web app opens on a notice, since the reader runs no scripts); opening one shows its title, a search of titles that start with what you type (full-text search needs the ZIM's Xapian index and is not built), and the article: headings, paragraphs, lists, quotes, tables (links inside them stay links; a long table starts closed) and formulas (as their TeX), with other images left out. Back, forward and Home work as in a browser. The reader is `library_zim` (pure Rust, read-only, bounded memory: it never loads a whole file, so a 49 GB Wikipedia opens at once).
- Defaults are built in (the starter shelf list and `shelves/titles.csv`); `--root` defaults to `LIBRARY_ROOT` or `C:\library`. Unlock the drive first.
- For screenshots and shortcuts: `--screenshot out.png` (the window draws itself, saves a PNG and exits), `--size 1280x860`, `--tab library|read`, `--select PATH`, `--query TEXT`, `--shelf ID`, `--state KEY`, `--basis KEY`, `--sort NAME`, `--open-zim PATH`, `--page PATH`, `--search TEXT`.
- Build: `cargo build --release -p library_app` (the exe is `target\release\library-app.exe`). Uses the system's Segoe UI and fallback fonts so other scripts draw.

## The manifest

One CSV row per file: `path, sha256, bytes, source, basis, note, checked, added`. Paths are relative to the root and `/`-separated, so the manifest still means the same files if the drive letter changes. A manifest with any bad row is refused whole and every bad row is listed. It is written to a temporary file and moved into place, so a crash leaves the old manifest or the new one.

Rights basis values: `public-domain`, `cc0`, `cc-by`, `cc-by-sa`, `cc-by-nc-sa`, `government-work`, `odbl`, `gfdl`, `permission`, `software`, `unknown`. `unknown` is allowed (add now, check later) but keeps `verify` and `status` at "attention" until it is settled.

`settle` is how it gets settled: `library settle zim/a.zim tools --basis software --note "GPLv3+, read on the Kiwix download page" [--apply]`. It shows what it would change and writes the manifest only with `--apply`. It changes only a row's basis, note and checked date (the reason is added to the note, dated; the path, hash, size and source never change). Rows that already have a basis are skipped unless `--change` is given. A target is a file or a folder (`.` is every row); if any target matches no row, nothing is changed. `--note` is required, and `unknown` is not a basis to settle to.

Public-domain status depends on the work, the edition and the country. The suite records the basis you assert; it does not decide it, and it is not legal advice. See `docs/SHELVES.md` for the rules of thumb used.

## Layout

- `crates/core`: pure rules (manifest, shelf list, plan, fetch, settle and serve rules, the window's view and search, basis, dates, verify verdicts, summary). No I/O.
- `crates/sys`: hashing, folder walk, atomic manifest write and lock, the clock, free space, and `http` (the only network code).
- `crates/zim`: the ZIM reader (header, entries, redirects, title search, compressed clusters); no GUI, no network, read-only.
- `crates/app`: the native window (`library-app`): `html.rs` (article HTML to blocks, link resolution), `reader.rs` (archive trait, page loading, history), `page_view.rs` and `app.rs` (drawing), `theme.rs`.
- `crates/ui`: the window's loopback web server and its five embedded web files (`logic.js` holds the page's rules with no DOM, tested under Node by `tests/page_logic.js`; `app.js` draws); it knows nothing about the library (the program hands it JSON).
- `crates/cli`: the `library` command, including `window.rs`, which builds the window's JSON.

## Gate

```
.\gate.ps1      fmt --check, clippy -D warnings, all tests
```

Needs `%USERPROFILE%\.cargo\bin` and WinLibs on PATH (the script adds them).
