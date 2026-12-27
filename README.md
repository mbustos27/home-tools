<div align="center">

<img alt="A house built from 14 tool icons" src="docs/images/house.svg" width="200">

# Home Tools

**14 small tools for a Windows PC, in one download.**<br>Budgeting, shopping, game nights, drive care and reminders.<br>No account. Your data stays on your computer.

<a href="../../releases/latest/download/home-tools-setup.exe"><img alt="Download for Windows" src="docs/images/download.svg"></a>

[Find a tool](#find-a-tool) · [Start](#start) · [Build it yourself](#build-it-yourself)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/home-dark.webp">
  <img alt="Budget in front, with 490 dollars left this week, and Drives behind it" src="docs/images/home-light.webp" width="760">
</picture>

<sub>Everything in these pictures is made up.</sub>

</div>

## Start

1. [Download the installer](../../releases/latest/download/home-tools-setup.exe) and open it.
2. Pick **Everything** or a profile (**Every day**, **Games**, **Drives**, **Claude and research**), then choose **Install**.
   **Choose tools** picks them one by one, or another folder.
3. Open Launch Deck, press **Alt+Space** and type a tool's name.

**Want only one?** Each tool below has its own small installer, 3 to 11 MB. Install another later and it joins the first.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/setup-dark.webp">
  <img alt="The installer: the start screen with its profiles, and the house lighting up tile by tile while the tools install" src="docs/images/setup-light.webp">
</picture>

It installs for you only, without administrator rights, and puts each tool in the Start menu. A newer installer updates the tools and
keeps your data and settings. Every tool opens in its own window, and its page can only be reached from this computer. Commands that move or wipe
something show a preview until you confirm.

<details>
<summary>Windows warnings, no installer, and removing it</summary>

- **Windows may warn** the first time, because the programs are not signed. Each release lists checksums in `SHA256SUMS.txt`, and
  `gh attestation verify home-tools-setup.exe --repo mbustos27/home-tools` shows that GitHub built the file from this source.
- **Without installing:** [download the zip](../../releases/latest), unpack it and run `.\home-tools.exe start` in that folder. Each
  program also works without the others.
- **Launch Deck settings you already have** are left as they are. `home-tools config` prints the blocks to add. Settings written by
  0.3.0 name programs that are now part of another tool, so replace their `[[tool]]` blocks with the printed ones.
- **Remove it** in Windows Settings, under Installed apps: all the tools, or the ones you choose. What you saved in the tools stays where it is.
- **From a script:** `home-tools-setup.exe --quiet`, with `--dir`, `--profile games`, `--tools budget-peek,shop-hub`, `--no-startup`, `--no-start-menu`
  or `--desktop`.

</details>

## Find a tool

| Question | Tool |
| --- | --- |
| Where did I put that? | [Launch&nbsp;Deck](#launch-deck) |
| What can I spend this week? | [Budget](#budget) |
| Who owes me money? | [Budget](#budget) |
| What is coming, and what can still go back? | [Shop&nbsp;Hub](#shop-hub) |
| Will it fit, and what does it really cost? | [Shop&nbsp;Hub](#shop-hub) |
| Did I take it? | [Medication&nbsp;Reminders](#medication-reminders) |
| What are we playing tonight? | [Game&nbsp;Night](#game-night) |
| Which runes, and who am I up against? | [Lane&nbsp;Check](#lane-check) |
| How do I show off my collection? | [Museum&nbsp;Wing](#museum-wing) |
| What is this card worth? | [Card&nbsp;Ledger](#card-ledger) |
| Are my offline books still intact? | [Library](#library) |
| Is a drive failing? | [Drives](#drives) |
| What is filling this drive? | [Space&nbsp;Hunter](#space-hunter) |
| Is this drive ready to sell? | [Drive&nbsp;Flipper](#drive-flipper) |
| What do people say about it? | [Reddit&nbsp;Search](#reddit-search) |
| Is this project safe to publish? | [Broadcast](#broadcast) |

## Every day

### [Launch Deck](tools/launch-deck)

**Alt+Space opens a search box over your tools, apps, games and folders.** Lists the tools you name in its settings, every Start menu app, Steam and Epic games, and your project folders. It shows which tools are running, starts and stops them, and can list what is due today. It opens no port.

> **Use it when** you have more programs and folders than you want pinned, and would rather type three letters.

**[Install Launch Deck](../../releases/latest/download/launch-deck-setup.exe)**

### [Budget](tools/budget-peek)

**What is left this week, what was spent, and who owes you.** Works out what is left this week after bills and savings, shows what was spent and on what, and lists the bills that come before the next paycheck. Type a price into “If I buy this” to see what it leaves. It reads the file your bank lets you download, so it needs no bank sign-in.

- **Who owes you** is a page of its own, opened from the top of the budget. It keeps a list of what people owe you and matches it with the Zelle, Venmo, Cash App, PayPal and Apple Cash payments that came in.
- **Optional: automatic updates with SimpleFIN.** [SimpleFIN Bridge](https://beta-bridge.simplefin.org) is a separate paid service that connects to your banks, read-only. It listed $1.50 a month or $15 a year, plus tax, in December 2026. It needs a SimpleFIN account and [Node.js](https://nodejs.org); the script is in the zip: `node budget-peek-tools/simplefin.mjs setup`. [Setup steps](tools/budget-peek/docs/BANKS.md#paid-simplefin-bridge-for-automatic-updates).

> **Use it when** you want one number before buying something, without giving an app your bank password.

**[Install Budget](../../releases/latest/download/budget-setup.exe)**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/payback-dark.webp">
  <img alt="Who owes you: two people owe 153.60 dollars, and two payments wait for one click" src="docs/images/payback-light.webp" width="680">
</picture>

### [Shop Hub](tools/shop-hub)

**Packages, prices, deadlines, and checks before you buy.** Follows packages by tracking number, watches product pages for a target price, and ranks the same item across stores by its real total with shipping and codes. It never signs in to a store and never buys.

- **Deadlines:** return windows from your orders, plus trials, renewals and bills from email. It has no access to your mail: an assistant that can read mail hands it the rows.
- **Will it fit my gear?** opens Buy Check. You list your gear once. Then paste a listing, and it says which cable, bracket, adapter or port is missing and what the whole thing costs with those added.
- **Gift planner** opens Gift Check. It searches whole store catalogs and builds a gift inside a budget, with the store's own size and fit rules checked.
- **Secondhand and dupes** opens Resale Search. It makes one search across Depop, Grailed, Poshmark, Mercari, Vinted and eBay, and turns a TikTok caption or screenshot into AliExpress and Temu searches.

> **Use it when** you are about to order something, or have orders from several stores and want one list of what is coming and what can still go back.

**[Install Shop Hub](../../releases/latest/download/shop-hub-setup.exe)**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/shop-hub-dark.webp">
  <img alt="Shop Hub: the same lamp in four stores, ranked by its real total" src="docs/images/shop-hub-light.webp" width="680">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/buy-check-dark.webp">
  <img alt="Buy Check: a drive enclosure needs two brackets and a power adapter" src="docs/images/buy-check-light.webp" width="680">
</picture>

### [Medication Reminders](tools/health-suite)

**Dose reminders, refills and appointments, kept on the PC.** A window and a tray icon show when each dose is due, with Taken, Snooze and Skip on the notification. It counts what is left, says when to refill, and keeps appointments. No account, and nothing leaves the PC. It is a reminder, not medical advice.

> **Use it when** you take something on a schedule and sit at a PC most of the day.

**[Install Medication Reminders](../../releases/latest/download/medication-reminders-setup.exe)**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/medications-dark.webp">
  <img alt="Medications: three made-up medications and their next doses" src="docs/images/medications-light.webp" width="480">
</picture>

## Games

### [Game Night](tools/game-night)

**Picks what to play tonight and remembers how it went.** Brings in your Steam library and game folders, asks who is playing, and picks one game with the reason. Everyone's likes and vetoes count, turns go round, and a controller works from the sofa.

> **Use it when** the evening is going to scrolling instead of playing.

**[Install Game Night](../../releases/latest/download/game-night-setup.exe)**

### [Lane Check](tools/lane-check)

**League of Legends and Deadlock companion in one small window.** League: rune pages and summoner spells on lock-in, both teams' ranks and records in game, and player lookup. Deadlock: a hero tier list, hero pages, your profile and player search.

> **Use it when** you play either game and want this information without a heavy overlay app.

**[Install Lane Check](../../releases/latest/download/lane-check-setup.exe)**

### [Museum Wing](tools/museum-wing)

**A pixel-art museum of your games, books and drives, for the TV.** A gallery you walk through with a controller. Your games hang on the walls, your books fill the shelves, and your PC and drives are exhibits. It only reads what other programs already keep.

> **Use it when** you have a TV on the PC and want your collection to be a place, not a list.

**[Install Museum Wing](../../releases/latest/download/museum-wing-setup.exe)**

### [Card Ledger](tools/card-ledger)

**Pokémon card prices by real condition, from a Collectr CSV export.** Every card starts as unchecked. Pick its real condition and its value follows, priced for the right printing. It flags likely scanner mistakes and says which pile each card belongs in: toploader, binder or box.

> **Use it when** you are sorting a binder and a list that calls every card Near Mint is no help.

**[Install Card Ledger](../../releases/latest/download/card-ledger-setup.exe)**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/card-ledger-dark.webp">
  <img alt="Card Ledger: what a small collection is worth, sorted into piles" src="docs/images/card-ledger-light.webp" width="680">
</picture>

## Drives and space

### [Library](tools/library)

**Keeps records for an offline library: source, rights and checksums.** For each book, guide or offline Wikipedia file it records where it came from, why you may keep it, and a checksum, then checks later that nothing changed. The app also opens and searches offline Wikipedia files.

> **Use it when** you keep reference material for when there is no internet and want to know it is still intact.

**[Install Library](../../releases/latest/download/library-setup.exe)**

### [Drives](tools/jbod)

**Every drive's health, space and storage errors in one place.** Shows each drive's health, how full it is, what changed since the last reading and which drives dropped out, with the reason for every verdict. Read-only: it never formats, repairs or deletes.

> **Use it when** you have several drives, above all in a USB dock, and something feels slow or went missing.

**[Install Drives](../../releases/latest/download/drives-setup.exe)**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/drives-dark.webp">
  <img alt="Drives: one drive needs a look, with the reason" src="docs/images/drives-light.webp" width="680">
</picture>

### [Space Hunter](tools/space-hunter)

**What fills a drive, a ranked plan to free space, and moving caches elsewhere.** Finds the folders worth acting on, such as caches, build output, old downloads and unfinished installs, says what happens if each is removed, and prints the command. It deletes nothing itself.

- **Moving caches:** it can move caches that programs rebuild to another drive and leave a link in their place, so the programs notice nothing. Every move is a preview until you say yes, and each can be undone.

> **Use it when** a drive is nearly full, or your system drive is small and a second drive has room.

**[Install Space Hunter](../../releases/latest/download/space-hunter-setup.exe)**

### [Drive Flipper](tools/drive-flipper)

**Tests, wipes and certifies a used drive for resale.** Reads the drive's health and every byte of its surface, wipes it with a checked overwrite, and prints a certificate for the buyer. It refuses the Windows drive and any drive you mark as protected. **A wipe cannot be undone.**

> **Use it when** you are selling or giving away a drive and want proof that it works and is empty.

**[Install Drive Flipper](../../releases/latest/download/drive-flipper-setup.exe)**

## Claude Code and research

### [Reddit Search](tools/reddit-search)

**Reddit threads as text you can cite, with a searchable cache.** Turns a thread's link into clean text with the author, date and score of each comment, and keeps it in a local cache you can search. It reads a public archive and never contacts Reddit.

> **Use it when** you, or a research agent, want to quote what people said and link to it.

**[Install Reddit Search](../../releases/latest/download/reddit-search-setup.exe)**

### [Broadcast](tools/broadcast)

**Notes for every Claude Code project, a check for secrets, and usage limits.** Writes short dated notes into one marked block of Claude Code's user settings, so every project sees them at its next start. Notes can expire by themselves. Its window shows the project folders you list and which have unfinished work.

- **Release check** looks for keys, tokens, email addresses, user folders and words you list, in the files and in the git history if asked. It shows only enough of each to recognize it.
- **Usage limits** shows what the Limit Watchdog recorded. That program, `lw`, keeps background agents going across Claude Code's usage limits and stops cleanly at a weekly one.

> **Use it when** you keep telling each project the same thing, or are about to make a project public.

**[Install Broadcast](../../releases/latest/download/broadcast-setup.exe)**

## Settings, keys and program names

Each tool's own README has its commands, its settings and where it keeps its data. Tools that use an outside service ask for
your own key in their settings; none is included.

<details>
<summary>Which program belongs to which tool</summary>

| Tool | Program |
| --- | --- |
| Launch Deck | `launch-deck` |
| Budget | `peek` |
| Shop Hub | `shop`, `buy-check-bg` |
| Medication Reminders | `hs-meds`, `meds`, `hs` |
| Game Night | `gamenight` |
| Lane Check | `lane-check` |
| Museum Wing | `museum-wing` |
| Card Ledger | `card-ledger` |
| Library | `library`, `library-app` |
| Drives | `jbod` |
| Space Hunter | `space-hunter` |
| Drive Flipper | `drive-flipper` |
| Reddit Search | `rdt` |
| Broadcast | `broadcast`, `lw` |

</details>

## Build it yourself

Rust (stable) on Windows 10 or 11:

```
cargo run -- build                 # every tool, into dist\
cargo run -- build space-hunter    # one tool
```

<details>
<summary>How the package is made</summary>

- [tools.toml](tools.toml) names every tool. The list, the launcher settings and the release all come from it. A `[[part]]` in it
  is source that a tool is built from, such as Gift Check for Shop Hub.
- `tools\` holds a copy of each tool's source, taken from its own repository by `home-tools sync`. Change a tool in its own
  repository, then sync; a change made here is overwritten.
- `patches\<tool>.patch` is applied to a copy when the tool's own repository does not have that change yet. `~/.home-tools/patches` holds more of them.
- `home-tools sync` reads `~/.home-tools/sync.toml`, which stays on the maintainer's computer: where the tools are, what text
  to replace, and what must not ship. A copy that still holds any of it is refused.
- A version tag (`v0.1.0`) builds and tests every tool, then puts one zip on a draft release.

</details>

## License

MIT. Some tools include third-party data or fonts under their own terms; see each tool's folder.
