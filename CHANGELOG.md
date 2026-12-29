# Changelog

## 0.9.0

- **Claude can set up and run every tool.** Give Claude Code [CLAUDE_SETUP.md](CLAUDE_SETUP.md) and it installs the tools you want, helps
  you fill them in, and runs them when you ask. Nothing changes if you do not use Claude.
- **Game Night has commands.** `gamenight ask` does everything its window does, such as `gamenight ask pick where=couch n=2`.
- **Lane Check has commands** for Deadlock's heroes, items and players, and for League of Legends while the game client runs.
- **Shop Hub: gift plans can be saved** from the command line: `shop gift plan save`.
- **Medication Reminders:** after a dose was logged ahead of its time, "Next" showed the current time instead of the scheduled one.
- **Launch Deck:** `launch-deck start` called by another program came back only when the started tool was closed.
- **Updates:** in the first minutes after a release, GitHub can still name the version before it. The updater no longer downloads that one.

## 0.8.1

- **Updates come to you.** Once a day Home Tools asks GitHub for its newest version. Launch Deck then says that it is available, or the
  window of a tool when Launch Deck does not run. **Update** downloads the installer, compares it with the release's checksum and installs
  it. The request says nothing about you or your tools, and the check can be turned off: while installing, from Launch Deck by typing
  "update", or with **Stop checking**.
- **Shop Hub: one Deadlines list.** Return windows and warranties from your orders stand with trials, renewals and bills from email, each
  return once. Marking one done marks the other too.
- **Email deadlines close by themselves** when a return, trial or renewal date has passed, or when a later email says the bill was
  charged. A bill that is only late stays open. A closed one can be opened again.
- **Budget:** each category of a month next to its average, a line for the whole year, bills and pay on the days still to come, how the
  weekly number is worked out line by line, and a bar at the bottom of a phone that jumps between the parts of the page.
- **Budget's shopping list:** one row for each item, with a total. The arrow opens its stores, its name and the way to remove it.
- **Lane Check:** a list of Deadlock's items, the last lookups, and one window however often it is opened.
- **Drives:** says when the drop history's own file is damaged or a Windows log was cleared. Looking at the page writes nothing.

## 0.7.0

- **10 tools instead of 14.** Library, Museum Wing, Reddit Search and Broadcast are no longer part of the package: they need extra setup,
  typed commands or Claude Code. An update removes them and says so first. What you saved in them stays on the PC, and version 0.6.2
  still has them.
- The installer describes each tool in plainer words.
- The set **Claude and research** is gone from the installer, and so is `--profile claude`.

## 0.6.2

- Opening a tool that already runs brings its window forward, also with `launch-deck open` and for Game Night. Some of these still
  opened a browser tab.
- The installer recognizes its own shortcuts when Windows also knows the folder by a short name (`HOMETO~1`) or through a link. Before,
  an update or a removal could leave old shortcuts there.

## 0.6.0

- **Every tool has its own window.** Nine used to open as browser tabs. They now open in one shared kind of window, with the tool's icon,
  its own taskbar button and a title bar in the page's color, and it remembers its size and place. Links to websites still open in your
  browser. Closing a window leaves the tool running, as closing the tab did.
- **One look.** Each group has its color from the house: rose for everyday tools, purple for games, blue for drives, green for Claude and
  research. Backgrounds, cards, text and buttons follow it, light and dark. Game Night and Museum Wing keep their own scenes.
- **Names match** in the Start menu, title bar and page.
- Launch Deck has a setting, `show_with`, for the program that shows a tool's page. Without it, pages open in the browser as before. To
  use it with settings you already have, add the line that `home-tools config` prints.
- **An installer**, `home-tools-setup.exe`. It installs all the tools or the ones you choose, without administrator rights, puts them in
  the Start menu with their own icons, and can start Launch Deck with Windows.
- **Profiles** on its first screen: everything, or Launch Deck with the everyday, games, drives, or Claude and research tools.
- **A small installer for each tool**, such as `budget-setup.exe`, for when you want only one. A second one joins the first, and Launch
  Deck lists tools added later.
- A newer installer updates the tools in place. If something goes wrong halfway, the old version is put back.
- Removing it in Windows Settings takes away all the tools or the ones you choose, and leaves what you saved in them.
- Launch Deck settings you already have are left as they are.
- The zip is still there for use without installing.

## 0.4.1

14 tools instead of 23. Nine became part of another tool, and use the data they already have.

- **Budget** has Payback as its "Who owes you" page (`peek payback`).
- **Shop Hub** has Inbox Ledger in its Deadlines tab (`shop inbox`), and opens Buy Check, Gift Check and Resale Search
  (`shop gear`, `shop gift`, `shop resale`). Resale Search has Tok Dupe (`shop resale dupe`).
- **Space Hunter** has Cache Mover (`space-hunter caches`, `move`, `moves` and `back`).
- **Broadcast** has a window with a release check from Release Scrub (`broadcast scrub`) and what Limit Watchdog recorded
  (`broadcast watchdog`).
- The script that loads purchases from SimpleFIN is in the zip, in `budget-peek-tools`.

Programs that are gone: `payback`, `buy-personal`, `buy-business`, `gift-check`, `resale`, `tok`, `deadlines`, `cache-mover` and
`release-scrub`. Launch Deck settings written by 0.3.0 name some of them: replace their `[[tool]]` blocks with what
`home-tools config` prints.

## 0.3.0

First public release: 23 tools in one download, opened through Launch Deck.
