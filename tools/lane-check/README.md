# lane-check

League of Legends and Deadlock in one small window.

A small window that sits next to the game. For League of Legends: rune pages
and summoner spells in champion select, scouting of both teams in game,
and player lookup. For Deadlock: a hero tier list, hero pages, an item
list, your profile and player search.

One small native program with a window of its own. Nothing is bundled:
the window is drawn by the Edge (or Chrome) already on the computer, and
closing it frees that memory while lane-check keeps watching for either
game to start. The window opens by itself when the League client or
Deadlock starts. While lane-check runs, its icon sits in the notification
area (next to the clock): click it, or double-click the program again, to
bring the window back; there is only ever one window. The Quit button in the window, or Quit in the
icon's right-click menu, stops lane-check.

## What it does

### League of Legends

- **Champion select:** Riot's recommended rune pages for your champion
  and position. On lock-in the first page is applied by itself, with the
  summoner spells (Flash stays on the key you keep it on). "Use this
  page" picks another. It reuses its own `lane-check:` rune page; when
  every slot is full it overwrites your current page in place and says
  which one. It never deletes a page.
- **Your record on the pick:** next to the champion you hover or lock,
  your wins and losses on it in your last 20 games and your mastery
  level and points. Read from the client once per champion select.
- **Live game:** from the loading screen on, both teams with each
  player's rank, ranked record, last 20 games and record on the champion
  they are playing. Click a name for their match list.
- **Player lookup:** rank and the last 20 matches for any Riot ID. The
  last 6 Riot IDs looked up stay under the box as buttons, each with a
  remove button; they are kept in the window's own storage on this
  computer.
- **Links** to the champion's build and counters pages.
- Your own profile and match list show by themselves when nothing else
  is going on.

### Deadlock

- **Tier list:** win rate, pick rate and matches per hero over the last
  30 days, for all ranks or low, mid, high. Sortable.
- **Hero page:** best items, who the hero struggles against and beats in
  lane, and the most favorited builds with their number to search in the
  in-game build browser.
- **Your profile:** the Steam account signed in on this computer is
  found by itself: rank, match history and your record per hero.
- **Items:** every shop item with its category (weapon, vitality,
  spirit), tier and cost, win rate, pick rate (the share of players who
  bought it) and matches over the last 30 days, for the same rank choice
  as the tier list. Filter by category, sort by any column.
- **Player search:** by name or Steam ID. The last 6 players opened stay
  under the box as buttons, as on the League side.
- Numbers come from the free community API at api.deadlock-api.com,
  cached for an hour. Deadlock has no local API, so builds cannot be put
  into the game and there is no live scouting.

Tried for real (2026-12-25). League, against a live client: connection,
player lookup, the rune page and summoner spell write on lock-in, and
scouting in a one-player Practice Tool game; a full 10-player game has
not been tried. Deadlock: finding the installed game. Noticing Deadlock
start, and opening the window for it, is covered by tests only.

## Use

Double-click `lane-check.exe`, or from a terminal:

```
cargo build --release
target\release\lane-check ui                # opens the window (http://127.0.0.1:8790)
target\release\lane-check status            # League client and phase; Deadlock installed, running
target\release\lane-check deadlock heroes   # what the window shows, as JSON; also `league`, see lane-check help
target\release\lane-check autostart on      # start at sign-in, no window
target\release\lane-check autostart off
```

## Size (measured 2026-12-25)

- Program file: 2.0 MB (release build). At rest with the client open, the 0.4.0 release build measured 3.5 MB working set, 6.0 MB private.
- Memory, as working set / private bytes, measured on a debug build:

  | | Working set | Private |
  |---|---|---|
  | Client closed, at rest | 0.9 MB | 1.5 MB |
  | Client open, window open and updating | 5.0 MB | 5.2 MB |
  | Client open, window closed | 5.5 MB | 5.1 MB |
  | Highest seen, right after the page, 12 icons and a lookup | 16.1 MB | 5.2 MB |

- CPU at rest: 0.06 seconds of processor time over the first 40 seconds,
  including 400 page updates. A watcher reads one small local file (the
  League client's lockfile) and the list of process names (for Deadlock)
  every 3 seconds. These numbers were measured before the process list
  was added.

About two thirds of the working set right after use is shared program
code (lane-check itself and Windows' network and encryption libraries),
touched once to connect. Twenty seconds after the last heavier work (data
loaded, an icon fetched, a lookup) lane-check hands the memory it is not
using back to Windows; what is left is what the watcher and the page
updates really use. In the first 20 seconds after a start the working
set is about 8 MB.

League rune data (about 0.7 MB of JSON) loads when the League client
starts and is dropped when it closes.

The notification area icon is one more thread, asleep inside Windows
until the icon is clicked: no timer, nothing polled. Measured 2026-12-26
on a debug build, both games closed, a minute after the start: 1.4 MB
working set with or without the icon, 2.2 MB private with it and 1.8 MB
without, 11 threads with it and 10 without. `tray = false` leaves the
thread out altogether.

## What it touches

League of Legends:

- Reads the client's lockfile at run time to talk to the client on
  127.0.0.1. The token stays in memory; it is never logged or saved.
- While a lockfile is there, checks every 3 seconds that the client
  which wrote it still runs, by its process number in the list of
  processes. A lockfile left behind by a client that crashed counts as
  "client closed", not as a client that is forever starting.
- Fetches five public data files from CommunityDragon at most once a
  day, and each icon once.
- Writes to the client: your rune page and summoner spells in champion
  select, nothing else.

Deadlock:

- Statistics and icons from api.deadlock-api.com, only while the
  Deadlock tab is open.
- Whether the game is running: the list of process names Windows gives
  any program, looked at every 3 seconds. The game's process is never
  opened.
- Whether the game is installed, and which Steam account is signed in:
  Steam's folder from the registry, then Steam's own text files
  (`steamapps\libraryfolders.vdf`, `config\loginusers.vdf`). Read only;
  no password or sign-in token is read.

Both:

- Everything fetched is cached in `.lane-check\cache` in your home
  folder. The page itself loads nothing from outside this computer.
- `autostart on` adds one value named `lane-check` to your per-user Run
  key; `autostart off` removes it.
- One icon in the notification area while it runs, taken away when it
  stops. Nothing is installed for it and there is no icon file: the
  picture is drawn by the program.
- No Riot or Steam password, no API key, no game memory, nothing in
  either game.

## Settings (optional)

`config.toml` in the `.lane-check` folder of your home folder:

```toml
port = 8790
league_dir = "<League of Legends install folder>"
auto_apply = true        # League: apply the first rune page on lock-in
open_with_game = true    # open the window when the League client or Deadlock starts
own_window = true        # false: a tab in your normal browser
tray = true              # false: no icon in the notification area
```

`open_with_client`, the earlier name of `open_with_game`, still works.

## Share

`dist.ps1` builds a zip with the program, this file, the license and a
start note. No config, cache or account data goes in.

## Tests

```
cargo test                      # no network
cargo test -- --include-ignored # plus one live fetch of the data files
```

## Legal

lane-check is not endorsed by Riot Games and does not reflect the views
or opinions of Riot Games or anyone officially involved in producing or
managing Riot Games properties. Riot Games and all associated properties
are trademarks or registered trademarks of Riot Games, Inc.

lane-check is not endorsed by Valve and does not reflect the views or
opinions of Valve or anyone officially involved in producing or managing
Valve properties. Valve and all associated properties are trademarks or
registered trademarks of Valve Corporation. Deadlock statistics are
provided by deadlock-api.com.
