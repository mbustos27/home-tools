# launch-deck

One shortcut opens a search box over your own tools, installed apps, games and project folders. Windows 10 and 11.

- **Tools**: programs you list in the settings. Shows which are running, starts the ones that are not, then opens their page.
- **Apps**: everything in the Start menu, plus folders of shortcuts you name.
- **Games**: Steam and Epic, plus folders of shortcuts you name.
- **Folders**: each folder inside the ones you name.
- **Web**: the last row searches the web for what you typed.

It opens no port and contacts nothing. It opens web pages only in your browser.

## Keys

| Key | Does |
| --- | --- |
| Alt+Space | opens and closes it |
| Enter | opens the row |
| Ctrl+Enter | opens the row's folder |
| Ctrl+W | closes the row's tool |
| Ctrl+R | restarts the row's tool |
| Esc | clears the text, then closes |

The tools that run are listed at the bottom, each with a close button, plus "Close all". A tool is asked to close first and
ended after 3 seconds; one whose window still asks something is left open. A tool with `keep_running = true` is left out of
"Close all". If another program holds a tool's port, that program is named and left alone.

A tool that was rebuilt while it ran shows "update ready", and a button at the bottom restarts every such tool.

Installed with Home Tools, it says above the list when a new version of the package is available, with a button that updates it.
Type "update" to look for one, or to turn the daily look off. Outside that package nothing is asked.

A click anywhere else also closes the launcher. The tray icon has Open, Settings file, Start with Windows and Quit.
Type "start with" for the same switch as a row; it shows whether it is on.
While a full-screen game or video is in front, the shortcut does nothing (`quiet_in_full_screen`).

## Commands

The same from a terminal, whether or not the launcher runs:

```
launch-deck tools                 # each tool, and whether it runs; --json for a program
launch-deck open Notes            # start it if needed and open its page; start leaves the page closed
launch-deck close Notes           # or --all
launch-deck restart Notes         # or --updated: every tool that was rebuilt while it ran
```

## Today

With `today = true`, the first rows are what your tools say is due, soonest first; "more" opens the later ones. Off until turned on. Each tool with a
`today` line is run when the launcher opens, and its first three rows are shown:

```json
[{"text": "Return the lamp", "due": "2027-03-08", "open": "#returns"}]
```

`due` is a day, a day and time (`2027-03-08T20:00`) or left out. `open` is a part of the tool's page (`#…` or `/…`), an
`https://` address, or left out; Enter opens it. A tool that fails or takes longer than a second is left out. A block with
`today` and no `run` adds rows here and has no row of its own.

## Phone alerts

Off until `alert_with` names a program that can send one. While the launcher runs, it asks the tools that have an `alert`
line what is due every 5 minutes, and runs that program with the tool's name and those words, once for each thing due:

```toml
alert_with = ["~/bin/send-alert.exe"]

[[tool]]
name = "Notes"
alert = "A note is due"
```

The phone then shows "Notes: A note is due · tomorrow". The text of the row is not sent. A row with a time is told at that
time, or up to 2 hours later if the computer was off. A row with only a day is told between `alert_from` and `alert_until`, the
day before. A row without `due` is never told. For alerts, a tool may print up to 20 rows; the window shows the first three.

`launch-deck alerts` shows what is set and what would be sent now, and `launch-deck alerts --test` sends one. An alert that did not go
out is tried again, and the launcher says why when it opens.

## Settings

`%USERPROFILE%\.launch-deck\config.toml`, written on the first start from [config.example.toml](config.example.toml).
After a change, choose "Reload settings". `LAUNCH_DECK_HOME` moves the folder.

The same folder holds `alerts.json` (which rows were told, as numbers), `used.json` (what you opened, for the order of the rows), `log\` (each tool's last output) and
`webview\` (the window's own files).

## Build

```
.\gate.ps1                 # format, clippy, tests
cargo build --release --target-dir target/rel
```

The program is `target\rel\release\launch-deck.exe`. `launch-deck.exe --hidden` starts it without opening the window.

MIT license.
