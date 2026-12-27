# The Museum Wing

A pixel-art museum of your games, books and PC, made for a TV and a controller. A catrin curator (a Dia de los Muertos skeleton in a top
hat with marigolds, tailcoat and cane) walks one long gallery:

| Place | What is there | Where it comes from (read-only) |
|---|---|---|
| **Lobby: the Tonight board** | whose pick it is, games in progress, up next on the handheld, what got played lately; A walks you to the game | Game Night's `state.json`, `config.json`, `sessions.json`; ES-DE play history |
| A wing per console, by year | your box art in gold frames; **favourites and recently played first** (gold star), then A to Z | ES-DE gamelists and scraped media, PC and handheld |
| **La Biblioteca** | every book in the offline library; open one and read it in the museum | the Library tool's `manifest.csv`, ZIM files and shelf list |
| **The Machine Room** | "This PC" in one frame, then every drive with its verdict and SMART summary; Windows' live health where it can tell drives apart; an ofrenda for the fallen | Buy Check's `hardware.toml`, the drive inventory (`DEVICES.md` if missing), `Get-PhysicalDisk` |

**Search everything:** Y in the hall searches every game, book and drive by name and
offers "Read about it in Wikipedia" as the last row. A on a result walks there and opens it.

**Handheld games:** a game that only lives on the handheld shows where it sits on the card
(`gba/...`), and A puts it on (or takes it off) **up next on the handheld**, a list on the
Tonight board saved in `%APPDATA%\museum-wing\handheld-up-next.txt`.

Each wing has its centerpiece on a candlelit ofrenda (the console; a bookcase; an open PC;
a couch and TV) and a brass plaque. Rendered at 480 x 270 and integer-scaled, for a TV.

## Run

```
cargo build --release
target\release\museum-wing.exe              # windowed; F11 toggles full screen
target\release\museum-wing.exe --fullscreen
```

The map (Start) has **Leave the museum** at the bottom, so it can be closed from the couch.

## Controls

| Controller | Keyboard | Does |
|---|---|---|
| Stick / D-pad | Arrows or WASD | walk; up and down pick a frame row |
| X (hold) | Shift | run |
| A | Enter / Space | look at a frame; about this wing at an altar |
| B | Esc / Backspace | back |
| Y | F or / | in the hall: search everything; on a card: read about it in Wikipedia |
| LB / RB | Q / E | previous / next wing |
| Start | Tab / M | map; Left/Right on a wing jumps to a letter |

**Cards:** up/down scroll the notes, left/right go to the next item. Games: **A, then A
again** starts it. Handheld-only games: **A** adds them to up next on the handheld. Books: **A**
opens the reader.

**Reader:** up/down scroll (held = fast), LB/RB page, left/right step through the links,
A opens the selected link, B goes back a page (or closes), Y searches the book: type on a
keyboard, or pick letters on the on-screen keyboard with left/right and A; down moves into
the results.

## Folders

Everything is optional: a wing with nothing to show is left out. Defaults, and how to change them:

| Name | Default | What |
|---|---|---|
| `pc` | `%USERPROFILE%\ES-DE` | the ES-DE folder of the games on this PC |
| `handheld` | `%USERPROFILE%\ES-DE-card\ES-DE` | a copy of the ES-DE folder of a handheld or its card |
| `library` | `C:\library` | the Library tool's folder |
| `shelves` | `%APPDATA%\museum-wing\starter.csv` | the Library tool's shelf list, for book names |
| `hardware` | `%APPDATA%\buy-check\personal\hardware.toml` | the parts Buy Check found |
| `inventory`, `devices` | `%USERPROFILE%\.jbod-suite\inventory.json`, `DEVICES.md` | the drives the Drives tool knows |
| `gamenight` | `%APPDATA%\GameNight` | Game Night's data |

Put `name = path` lines in `%APPDATA%\museum-wing\settings.txt`, or give a flag for one run: `--library D:\library`.

When the library's drive is locked or unplugged, the shelves still show from the last visit
(`%APPDATA%\museum-wing\library.csv`), and books open again once the drive is back.

## Play

Only games on this PC start, and only the way ES-DE would start them:

- **Switch:** the emulator command from ES-DE's `custom_systems/es_systems.xml`, with `%ROM%`
  filled in. The program must be an existing `.exe`; if ES-DE lists more than one Switch
  emulator, the museum leaves the choice to ES-DE.
- **PC / Steam:** a `.url` must be a `steam://` or Epic launcher link. A `.lnk` is read
  (its LinkInfo target) and must point at an existing `.exe` that is not a shell or script
  host (`cmd`, PowerShell, `wscript`, `mshta`, `explorer`...). Then Windows opens it.
- The launch file must be inside the system's folder after following links and junctions.
- The card shows what will run ("Opens Game.exe", "Runs emulator.exe") on the first A; the
  second A starts it. Moving to another item cancels.
- Books, parts, nights and the reader can never start anything. Picture mode never does.

## Plaques from the offline Wikipedia

```
target\release\museum-wing.exe plaques            # finds wikipedia_en_*.zim in the library folder
target\release\museum-wing.exe plaques --zim <file>
```

Saves the opening of each console's article to `%APPDATA%\museum-wing\plaques.tsv`.

## Pictures (for checking changes)

```
museum-wing.exe --shot shots\gba.png --goto gba --col 3 --row 1 [--open game|wing|map|read] [--topic "Game Boy"]
cargo run --example sheet -- shots\catrin-sheet.png     # the curator's frames, enlarged
```

Picture mode captures the real window (what a person sees) and exits; `--hold N` keeps the
window up N seconds so it can be checked against an outside screen grab. Every source has
a flag to point elsewhere: `--pc --handheld --library --shelves --hardware --inventory --devices --gamenight`.

## Files it writes

Only `%APPDATA%\museum-wing\`: `plaques.tsv`, `library.csv`, `handheld-up-next.txt` and
`where.txt` (where you were standing, so the next visit starts there).

## Code

| File | What |
|---|---|
| `catalog.rs` | ES-DE gamelists, media and systems; merges the PC and the handheld |
| `library.rs` | the offline library's manifest, names, short codes, the saved listing |
| `machines.rs` | parts from `hardware.toml`, drives from `DEVICES.md` |
| `nights.rs` | played nights from Game Night's log |
| `tonight.rs` | the Tonight board and the up-next-on-the-handheld list |
| `nav.rs` | screens, the reader's and the search box's button rules (tested without a window) |
| `exhibits.rs` | one model for every wing and item |
| `reader.rs` | ZIM reading on a background thread; articles laid out as pixel text |
| `html.rs` | shared with the Library tool |
| `consoles.rs`, `layout.rs`, `launch.rs`, `plaques.rs`, `covers.rs` | consoles, positions, the Play rules, plaques, box art |
| `catrin.rs`, `art.rs`, `pixel.rs`, `font.rs` | the curator, every sprite, the canvas, the 5x8 font |
| `app/` | the window: state and buttons (`mod.rs`), input, textures, the hall, the cards and reader |

`cargo test` and `cargo clippy --all-targets` should both be clean.
