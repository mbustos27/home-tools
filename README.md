<div align="center">

<img alt="A house built from 23 tool icons" src="docs/images/house.svg" width="200">

# Home Tools

**23 small tools for a Windows PC, in one download.**<br>Budgeting, shopping, game nights, drive care and reminders.<br>No account. Your data stays on your computer.

<a href="../../releases/latest"><img alt="Download for Windows" src="docs/images/download.svg"></a>

[Find a tool](#find-a-tool) · [Start](#start) · [Build it yourself](#build-it-yourself)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/home-dark.webp">
  <img alt="Budget in front, with 511 dollars left this week, and Drives behind it" src="docs/images/home-light.webp" width="760">
</picture>

<sub>Everything in these pictures is made up.</sub>

</div>

## Start

1. [Download the zip](../../releases/latest) and unpack it.
2. Open a terminal in that folder and run `.\home-tools.exe start`.
3. Press **Alt+Space** and type a tool's name.

Nothing is installed, and each program also works without the others. Most open as a page in your browser that only this
computer can reach. Commands that move or wipe something show a preview until you confirm.

<details>
<summary>Windows warnings and existing Launch Deck settings</summary>

The programs are not signed, so Windows may warn the first time one runs. If Launch Deck already has settings on this computer,
they are left as they are; `home-tools config` prints the blocks to add.

</details>

## Find a tool

| Question | Tools |
| --- | --- |
| **[Launcher](#launcher)**<br>Where did I put that? | [Launch&nbsp;Deck](#launch-deck) |
| **[Money](#money)**<br>What can I spend, and who owes me? | [Budget](#budget) · [Payback](#payback) |
| **[Buying](#buying)**<br>Will it fit, what does it really cost, can it go back? | [Buy&nbsp;Check](#buy-check) · [Gift&nbsp;Check](#gift-check) · [Shop&nbsp;Hub](#shop-hub) · [Resale&nbsp;Search](#resale-search) · [Tok&nbsp;Dupe](#tok-dupe) |
| **[Games](#games)**<br>What are we playing, and what is this card worth? | [Game&nbsp;Night](#game-night) · [Lane&nbsp;Check](#lane-check) · [Museum&nbsp;Wing](#museum-wing) · [Card&nbsp;Ledger](#card-ledger) |
| **[Drives and space](#drives-and-space)**<br>Is a drive failing, and what is filling it? | [Library](#library) · [Drives](#drives) · [Space&nbsp;Hunter](#space-hunter) · [Cache&nbsp;Mover](#cache-mover) · [Drive&nbsp;Flipper](#drive-flipper) |
| **[Health and deadlines](#health-and-deadlines)**<br>Did I take it, and what is due? | [Medication&nbsp;Reminders](#medication-reminders) · [Inbox&nbsp;Ledger](#inbox-ledger) |
| **[Claude Code and research](#claude-code-and-research)**<br>How do I keep long work going and share it safely? | [Reddit&nbsp;Search](#reddit-search) · [Broadcast](#broadcast) · [Limit&nbsp;Watchdog](#limit-watchdog) · [Release&nbsp;Scrub](#release-scrub) |

## Launcher

### [Launch Deck](tools/launch-deck)

**Alt+Space opens a search box over your tools, apps, games and folders.** Lists the tools you name in its settings, every Start menu app, Steam and Epic games, and your project folders. It shows which tools are running, starts and stops them, and can list what is due today. It opens no port and contacts nothing.

> **Use it when** you have more programs and folders than you want pinned, and would rather type three letters.

## Money

### [Budget](tools/budget-peek)

**What is left this week and what was spent, from your bank's CSV or OFX file.** Works out what is left this week after bills and savings, shows what was spent and on what, and lists the bills that come before the next paycheck. Type a price into “If I buy this” to see what it leaves. It reads the file your bank lets you download, so it needs no bank sign-in.

**Optional: automatic updates with SimpleFIN.** [SimpleFIN Bridge](https://beta-bridge.simplefin.org) is a separate paid service that connects to your banks, read-only. It listed $1.50 a month or $15 a year, plus tax, in December 2026. A script then loads your purchases, plus balances and paychecks if you set them. It needs a SimpleFIN account, [Node.js](https://nodejs.org), and [one file that is not in the zip](https://github.com/mbustos27/budget-peek/blob/main/tools/simplefin.mjs). Put that file in a folder named `tools` beside `peek.exe`, then follow the [setup steps](https://github.com/mbustos27/budget-peek/blob/main/docs/BANKS.md#paid-simplefin-bridge-for-automatic-updates).

> **Use it when** you want one number before buying something, without giving an app your bank password.

### [Payback](tools/payback)

**Who owes you, who paid you back, and which payments still need sorting.** Keeps a list of what people owe you and matches it with the Zelle, Venmo, Cash App, PayPal and Apple Cash payments that came in. Clear matches settle by themselves; the rest wait for one click.

> **Use it when** you paid for the tickets, the dinner or the trip and people pay you back in pieces.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/payback-dark.webp">
  <img alt="Payback: two people owe 151 dollars, and two payments wait for one click" src="docs/images/payback-light.webp" width="680">
</picture>

## Buying

### [Buy Check](tools/buy-check)

**What a purchase needs to work with the gear you own.** You list your gear once. Then paste a listing, and it says which cable, bracket, adapter or port is missing, what the whole thing costs with those added, and what to ask the seller. It never signs in and never buys.

> **Use it when** you are about to order a drive bay, monitor, dock or PC part and want it to work the day it arrives.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/buy-check-dark.webp">
  <img alt="Buy Check: a drive enclosure needs two brackets and a power adapter" src="docs/images/buy-check-light.webp" width="680">
</picture>

### [Gift Check](tools/gift-check)

**Compares gifts across whole store catalogs and plans a gift inside a budget.** Reads a store's public catalog into a searchable list, keeps a price history, and builds a gift within a budget with the store's own size and fit rules checked.

> **Use it when** you know the store and the budget, not the gift.

### [Shop Hub](tools/shop-hub)

**Packages, price alerts and return deadlines.** Follows packages by tracking number, watches product pages for a target price, ranks the same item across stores by its real total with shipping and codes, and counts down return windows.

> **Use it when** you have orders from several stores and want one list of what is coming and what can still go back.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/shop-hub-dark.webp">
  <img alt="Shop Hub: the same lamp in four stores, ranked by its real total" src="docs/images/shop-hub-light.webp" width="680">
</picture>

### [Resale Search](tools/resale-search)

**One search across Depop, Grailed, Poshmark, Mercari, Vinted and eBay.** Type an item, size and top price once. It opens the same search on each site, and lists eBay results in its own window when you add an eBay key. Save searches and keep listings to compare by total cost.

> **Use it when** you are looking for something used and do not want to fill in six search forms.

### [Tok Dupe](tools/tok-dupe)

**Turns a TikTok link, text or screenshot into AliExpress and Temu searches.** Pulls the product words out of a caption, a comment or a screenshot (read on your PC) and makes three searches, from exact to broad, that you can edit before opening.

> **Use it when** a video shows something you want and never says what it is called.

## Games

### [Game Night](tools/game-night)

**Picks what to play tonight and remembers how it went.** Brings in your Steam library and game folders, asks who is playing, and picks one game with the reason. Everyone's likes and vetoes count, turns go round, and a controller works from the sofa.

> **Use it when** the evening is going to scrolling instead of playing.

### [Lane Check](tools/lane-check)

**League of Legends and Deadlock companion in one small window.** League: rune pages and summoner spells on lock-in, both teams' ranks and records in game, and player lookup. Deadlock: a hero tier list, hero pages, your profile and player search.

> **Use it when** you play either game and want this information without a heavy overlay app.

### [Museum Wing](tools/museum-wing)

**A pixel-art museum of your games, books and drives, for the TV.** A gallery you walk through with a controller. Your games hang on the walls, your books fill the shelves, and your PC and drives are exhibits. It only reads what other programs already keep.

> **Use it when** you have a TV on the PC and want your collection to be a place, not a list.

### [Card Ledger](tools/card-ledger)

**Pokémon card prices by real condition, from a Collectr CSV export.** Every card starts as unchecked. Pick its real condition and its value follows, priced for the right printing. It flags likely scanner mistakes and says which pile each card belongs in: toploader, binder or box.

> **Use it when** you are sorting a binder and a list that calls every card Near Mint is no help.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/card-ledger-dark.webp">
  <img alt="Card Ledger: what a small collection is worth, sorted into piles" src="docs/images/card-ledger-light.webp" width="680">
</picture>

## Drives and space

### [Library](tools/library)

**Keeps records for an offline library: source, rights and checksums.** For each book, guide or offline Wikipedia file it records where it came from, why you may keep it, and a checksum, then checks later that nothing changed. The app also opens and searches offline Wikipedia files.

> **Use it when** you keep reference material for when there is no internet and want to know it is still intact.

### [Drives](tools/jbod)

**Every drive's health, space and storage errors in one place.** Shows each drive's health, how full it is, what changed since the last reading and which drives dropped out, with the reason for every verdict. Read-only: it never formats, repairs or deletes.

> **Use it when** you have several drives, above all in a USB dock, and something feels slow or went missing.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/drives-dark.webp">
  <img alt="Drives: one drive needs a look, with the reason" src="docs/images/drives-light.webp" width="680">
</picture>

### [Space Hunter](tools/space-hunter)

**What fills a drive, with a ranked plan to free space.** Finds the folders worth acting on, such as caches, build output, old downloads and unfinished installs, says what happens if each is removed, and prints the command. It deletes nothing itself.

> **Use it when** a drive is nearly full and you want to know what is safe to clear first.

### [Cache Mover](tools/cache-mover)

**Moves big caches from a full drive to one with room.** Moves caches that programs can rebuild to another drive and leaves a link in their place, so the programs notice nothing. Every move is a preview until you say yes, and each can be undone.

> **Use it when** your system drive is small and a second drive has room.

### [Drive Flipper](tools/drive-flipper)

**Tests, wipes and certifies a used drive for resale.** Reads the drive's health and every byte of its surface, wipes it with a checked overwrite, and prints a certificate for the buyer. It refuses the Windows drive and any drive you mark as protected. **A wipe cannot be undone.**

> **Use it when** you are selling or giving away a drive and want proof that it works and is empty.

## Health and deadlines

### [Medication Reminders](tools/health-suite)

**Dose reminders, refills and appointments, kept on the PC.** A window and a tray icon show when each dose is due, with Taken, Snooze and Skip on the notification. It counts what is left, says when to refill, and keeps appointments. No account, and nothing leaves the PC. It is a reminder, not medical advice.

> **Use it when** you take something on a schedule and sit at a PC most of the day.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/medications-dark.webp">
  <img alt="Medications: three made-up medications and their next doses" src="docs/images/medications-light.webp" width="480">
</picture>

### [Inbox Ledger](tools/inbox-ledger)

**Deadlines hiding in your inbox, told by a Windows notification.** Keeps return windows, free trials, renewals, bills and failed payments in one list and reminds you before each date. It has no access to your mail: an assistant that can read mail hands it the rows.

> **Use it when** a free trial turned into a charge, or a return window closed, because the date was in an email.

## Claude Code and research

### [Reddit Search](tools/reddit-search)

**Reddit threads as text you can cite, with a searchable cache.** Turns a thread's link into clean text with the author, date and score of each comment, and keeps it in a local cache you can search. It reads a public archive and never contacts Reddit.

> **Use it when** you, or a research agent, want to quote what people said and link to it.

### [Broadcast](tools/broadcast)

**Dated notes that every Claude Code project reads.** Writes short dated notes into one marked block of Claude Code's user settings, so every project sees them at its next start. Notes can expire by themselves.

> **Use it when** you keep telling each project the same thing.

### [Limit Watchdog](tools/limit-watchdog)

**Keeps Claude Code background agents going across usage limits.** Keeps a list of the background agents that were running, waits for the limit to reset, and says which to resume. It stops cleanly at a weekly limit.

> **Use it when** a long run is going overnight and a usage limit would leave it stopped until morning.

### [Release Scrub](tools/release-scrub)

**Finds secrets and personal data in a project before a release.** Looks through the files, and the git history if asked, for keys, tokens, email addresses, user folders, drive letters and words you list. It shows only enough of each to recognize it, and exits with an error so a release script can stop.

> **Use it when** you are about to make a project public.

## Settings, keys and program names

Each tool's own README has its commands, its settings and where it keeps its data. Tools that use an outside service ask for
your own key in their settings; none is included.

<details>
<summary>Which program belongs to which tool</summary>

| Tool | Program |
| --- | --- |
| Launch Deck | `launch-deck` |
| Budget | `peek` |
| Payback | `payback` |
| Buy Check | `buy-personal`, `buy-business`, `buy-check-bg` |
| Gift Check | `gift-check` |
| Shop Hub | `shop` |
| Resale Search | `resale` |
| Tok Dupe | `tok` |
| Game Night | `gamenight` |
| Lane Check | `lane-check` |
| Museum Wing | `museum-wing` |
| Card Ledger | `card-ledger` |
| Library | `library`, `library-app` |
| Drives | `jbod` |
| Space Hunter | `space-hunter` |
| Cache Mover | `cache-mover` |
| Drive Flipper | `drive-flipper` |
| Medication Reminders | `hs-meds`, `meds`, `hs` |
| Inbox Ledger | `deadlines` |
| Reddit Search | `rdt` |
| Broadcast | `broadcast` |
| Limit Watchdog | `lw` |
| Release Scrub | `release-scrub` |

</details>

## Build it yourself

Rust (stable) on Windows 10 or 11:

```
cargo run -- build                 # every tool, into dist\
cargo run -- build space-hunter    # one tool
```

<details>
<summary>How the package is made</summary>

- [tools.toml](tools.toml) names every tool. The list, the launcher settings and the release all come from it.
- `tools\` holds a copy of each tool's source, taken from its own repository by `home-tools sync`. Change a tool in its own
  repository, then sync; a change made here is overwritten.
- `patches\<tool>.patch` is applied to a copy when the tool's own repository does not have that change yet. `~/.home-tools/patches` holds more of them.
- `home-tools sync` reads `~/.home-tools/sync.toml`, which stays on the maintainer's computer: where the tools are, what text
  to replace, and what must not ship. A copy that still holds any of it is refused.
- A version tag (`v0.1.0`) builds and tests every tool, then puts one zip on a draft release.

</details>

## License

MIT. Some tools include third-party data or fonts under their own terms; see each tool's folder.
