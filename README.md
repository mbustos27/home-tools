<div align="center">

<img alt="A house built from 14 tool icons" src="docs/images/house.svg" width="200">

# Home Tools

**14 small tools for a Windows PC, free and without an account.**<br>See what you can spend this week. Track your packages. Pick tonight's game.<br>Find out what is filling your drive. Install all of them, or only the one you want.

<a href="../../releases/latest/download/home-tools-setup.exe"><img alt="Download for Windows" src="docs/images/download.svg"></a>

<sub>Windows 10 and 11 · [See every tool](#find-a-tool) · [How to install](#install)</sub>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/home-dark.webp">
  <img alt="Budget in front, with 490 dollars left this week, and Drives behind it" src="docs/images/home-light.webp" width="760">
</picture>

<sub>Budget and Drives. Everything in the pictures on this page is made up.</sub>

</div>

## Why these

- **Your data stays on your PC.** There is no account and no ads. A tool goes online only to look something up, such as a price or a player's rank, or for an extra you turn on yourself.
- **Take only what you want.** Every tool has its own window and works without the others.
- **Nothing is deleted or wiped by surprise.** You see what would happen first, and it waits for your yes.
- **Open source.** All the code is on this page, and GitHub builds the downloads from it.

## Find a tool

| If you ask yourself | Use |
| --- | --- |
| What can I still spend this week? Who owes me money? | [Budget](#budget) |
| Where is my package, and can I still return it? | [Shop&nbsp;Hub](#shop-hub) |
| Did I take my medication? | [Medication&nbsp;Reminders](#medication-reminders) |
| How do I open anything without hunting for its icon? | [Launch&nbsp;Deck](#launch-deck) |
| What should we play tonight? | [Game&nbsp;Night](#game-night) |
| Which runes do I use, and who am I up against? | [Lane&nbsp;Check](#lane-check) |
| How do I show my game collection on the TV? | [Museum&nbsp;Wing](#museum-wing) |
| What are my Pokémon cards worth? | [Card&nbsp;Ledger](#card-ledger) |
| What is filling up my drive? | [Space&nbsp;Hunter](#space-hunter) |
| Is one of my drives failing? | [Drives](#drives) |
| How do I sell a used drive safely? | [Drive&nbsp;Flipper](#drive-flipper) |
| How do I read Wikipedia without internet? | [Library](#library) |
| What do people on Reddit say about it? | [Reddit&nbsp;Search](#reddit-search) |
| Is my project safe to publish? | [Broadcast](#broadcast) |

## Install

1. [Download the installer](../../releases/latest/download/home-tools-setup.exe) and open it. Windows may say it does not know the publisher, because
   the programs are not signed. **More info**, then **Run anyway**, opens it.
2. Choose **Everything**, or a set: **Every day**, **Games**, **Drives**, or **Claude and research**. **Choose tools** lets you pick them one by one.
3. Open a tool from the Start menu. If you installed Launch Deck, open it once; after that, **Alt+Space** finds the rest.

**Want only one?** Use the install link under that tool. Each is 3 to 11 MB, and you can add others later.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/setup-dark.webp">
  <img alt="The installer: the start screen with its sets of tools, and the house lighting up tile by tile while they install" src="docs/images/setup-light.webp">
</picture>

It needs no administrator rights. A newer installer updates the tools and keeps your data and settings.

<details>
<summary>Removing it, checking the download, using it without installing</summary>

- **Remove it** in Windows Settings, under Installed apps: all the tools, or the ones you choose. What you saved in them stays on the PC.
- **Check the download:** each release lists checksums in `SHA256SUMS.txt`, and
  `gh attestation verify home-tools-setup.exe --repo mbustos27/home-tools` shows that GitHub built the file from this code.
- **Without installing:** [download the zip](../../releases/latest), unpack it and run `.\home-tools.exe start` in that folder.
- **If you already use Launch Deck,** its settings are left as they are. `home-tools config` prints the lines that add these tools. Settings
  written by version 0.3.0 name programs that are now part of another tool, so replace their `[[tool]]` blocks with the printed ones.
- **From a script:** `home-tools-setup.exe --quiet`, with `--dir`, `--profile games`, `--tools budget-peek,shop-hub`, `--no-startup`,
  `--no-start-menu` or `--desktop`.

</details>

## Every day

### [Launch Deck](tools/launch-deck)

**Press Alt+Space and type a few letters to open any app, game or folder.** Windows search mixes in web results, and pinned icons run out of room. This box finds only what is on your PC: installed apps, Steam and Epic games, your project folders, and the other tools on this page. It also shows which of these tools are running, and can list what is due today.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/launch-deck-dark.webp">
  <img alt="Launch Deck: a search box over a list of tools, some of them running, with what is due today" src="docs/images/launch-deck-light.webp" width="560">
</picture>

- **Good for you if** you have more apps and games than you want icons for.
- **Needs** nothing else.

**[Install Launch Deck](../../releases/latest/download/launch-deck-setup.exe)** · [Details](tools/launch-deck)

### [Budget](tools/budget-peek)

**What you can still spend this week, and who owes you money.** One number: what is left this week after bills and savings. Below it are what you spent and on what, and the bills due before your next paycheck. Type a price into “If I buy this” to see what would be left.

- **Your bank password stays with you.** It reads the file your bank lets you download: Chase, Bank of America, Wells Fargo, Capital One, Discover, or the OFX, QFX or QBO file of any other bank.
- **Who owes you** is a page of its own. It lists what friends owe you and matches it with the Zelle, Venmo, Cash App, PayPal and Apple Cash payments that came in.
- **Automatic updates are optional.** [SimpleFIN Bridge](https://beta-bridge.simplefin.org), a separate paid service, can read your bank for you. It listed $1.50 a month or $15 a year, plus tax, in December 2026. It also needs [Node.js](https://nodejs.org) and the script in the zip: `node budget-peek-tools/simplefin.mjs setup`. [Setup steps](tools/budget-peek/docs/BANKS.md#paid-simplefin-bridge-for-automatic-updates).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/budget-dark.webp">
  <img alt="Budget: 490 dollars left this week, with balances and the bills coming up" src="docs/images/budget-light.webp" width="680">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/payback-dark.webp">
  <img alt="Who owes you: two people owe 153.60 dollars, and two payments wait for one click" src="docs/images/payback-light.webp" width="680">
</picture>

- **Good for you if** you want to know whether you can afford something before you buy it.
- **Needs** your pay, your bills, and a file from your bank. It opens with made-up numbers, so you can look around first.

**[Install Budget](../../releases/latest/download/budget-setup.exe)** · [Details](tools/budget-peek)

### [Shop Hub](tools/shop-hub)

**Packages, price drops, return deadlines, and checks before you buy.** Everything around an order in one list: where the package is, how long you can still return it, and whether another store sells it for less. Prices are compared by the real total, with shipping and codes. It never signs in to a store and never buys anything.

- **Price alerts.** Save a product page and set a target price. It tells you when the price drops or the item is back in stock.
- **Will it fit my gear?** List your gear once, then paste a listing. It says which cable, bracket, adapter or port is missing, and what the whole thing costs with those added.
- **Gift planner.** Builds a gift from a store's catalog within your budget, and checks sizes and what fits together.
- **Secondhand and dupes.** One search across Depop, Grailed, Poshmark, Mercari, Vinted and eBay. It also turns a TikTok caption or screenshot into AliExpress and Temu searches.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/shop-hub-dark.webp">
  <img alt="Shop Hub: the same lamp in four stores, ranked by its real total" src="docs/images/shop-hub-light.webp" width="680">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/buy-check-dark.webp">
  <img alt="Buy Check: a drive enclosure needs two brackets and a power adapter" src="docs/images/buy-check-light.webp" width="680">
</picture>

- **Good for you if** you order from several stores and lose track of what is coming and what can still go back.
- **Needs** the tracking numbers or product pages you give it. It cannot read your email. To fill in orders and deadlines from email, an assistant such as Claude has to read the mail and pass them on. Live package status and eBay prices need your own keys for those services.

**[Install Shop Hub](../../releases/latest/download/shop-hub-setup.exe)** · [Details](tools/shop-hub)

### [Medication Reminders](tools/health-suite)

**Reminds you when a dose is due and counts what is left.** A Windows notification appears when a dose is due and stays until you press Taken, Snooze or Skip. The list shows the next dose of each medication, how many are left and when to refill, plus your appointments. Names and doses are stored encrypted on your PC. It is a reminder, not medical advice.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/medications-dark.webp">
  <img alt="Medications: three made-up medications and their next doses" src="docs/images/medications-light.webp" width="480">
</picture>

- **Good for you if** you take something on a schedule and are at your PC most of the day.
- **Needs** nothing else. Reminders show while the PC is on.

**[Install Medication Reminders](../../releases/latest/download/medication-reminders-setup.exe)** · [Details](tools/health-suite)

## Games

### [Game Night](tools/game-night)

**Picks what to play tonight, so the evening is not spent choosing.** Say who is playing, press one button, and it picks a game from the ones you own and says why. Everyone's likes and vetoes count, the choice goes round the group, and it remembers how each night went. A controller works from the sofa.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/game-night-dark.webp">
  <img alt="Game Night suggests a made-up game, with buttons to play it, see another or skip it tonight" src="docs/images/game-night-light.webp" width="680">
</picture>

- **Good for you if** you own plenty of games and spend the evening scrolling through them.
- **Needs** a few games. It finds Steam, Epic and GOG libraries by itself, and you can add others by hand.

**[Install Game Night](../../releases/latest/download/game-night-setup.exe)** · [Details](tools/game-night)

### [Lane Check](tools/lane-check)

**Runes, player ranks and hero stats for League of Legends and Deadlock.** A small window next to the game.

- **League of Legends:** sets your rune page and summoner spells when you lock in a champion, and shows the rank and recent record of everyone in the match.
- **Deadlock:** ranks the heroes by win rate, shows each hero's best items and matchups, and looks up players.

<img alt="Lane Check: both teams of a League of Legends match with made-up players, their ranks and records" src="docs/images/lane-check.webp" width="680">

- **Good for you if** you play either game and keep a browser open for builds and player stats.
- **Needs** League of Legends or Deadlock on the same PC. Setting runes was tried in the real game; scouting has only been tried in the practice tool, not in a full 10-player match.

**[Install Lane Check](../../releases/latest/download/lane-check-setup.exe)** · [Details](tools/lane-check)

### [Museum Wing](tools/museum-wing)

**Walk through your game collection as a pixel-art museum on your TV.** Each console has its own hall. Your games hang on the walls as framed box art, and you walk past them with a controller and start one from its frame. There is a library for your books and a room for your PC and its drives. It changes nothing in your collection.

<img alt="Museum Wing: a skeleton in a top hat walks past fifteen framed, made-up games" src="docs/images/museum-wing.webp" width="680">

- **Good for you if** you have a PC on the TV and want to stroll through your games instead of scrolling a list.
- **Needs** games set up in [ES-DE](https://es-de.org), a free front end for emulators. Books come from Library, and the drives from Drives.

**[Install Museum Wing](../../releases/latest/download/museum-wing-setup.exe)** · [Details](tools/museum-wing)

### [Card Ledger](tools/card-ledger)

**What your Pokémon cards are worth in the condition they are really in.** Collection apps list every card as Near Mint, which is rarely true. Here every card starts as unchecked. You pick its real condition and its value follows, for the right printing. It also flags likely scanning mistakes and says which cards belong in a toploader, a binder or the bulk box.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/card-ledger-dark.webp">
  <img alt="Card Ledger: what a small collection is worth, sorted into piles" src="docs/images/card-ledger-light.webp" width="680">
</picture>

- **Good for you if** you are selling, insuring or sorting a collection and need honest numbers.
- **Needs** a CSV export from the Collectr app, which is part of its paid plan. Exact prices by condition need your own free JustTCG key; without one they are estimates.

**[Install Card Ledger](../../releases/latest/download/card-ledger-setup.exe)** · [Details](tools/card-ledger)

## Drives and space

### [Library](tools/library)

**Offline Wikipedia, books and guides, with a check that no file was damaged.** Opens and searches Wikipedia and other reference works with no internet. For every file it keeps where it came from and why you may keep a copy, and it can check later that nothing on the drive was lost or damaged.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/library-dark.webp">
  <img alt="Library: a list of offline Wikipedia and reference files with their sizes" src="docs/images/library-light.webp" width="680">
</picture>

- **Good for you if** you keep reference material for trips, outages or a place without internet.
- **Needs** files you download yourself, such as the free offline Wikipedia from [Kiwix](https://library.kiwix.org) (ZIM files). None are included. Adding files is done with commands.

**[Install Library](../../releases/latest/download/library-setup.exe)** · [Details](tools/library)

### [Drives](tools/jbod)

**Which of your drives needs attention, and why.** Lists every drive in and around the PC with a plain verdict and the reason for it: how full it is, whether Windows logged errors, and whether it dropped out. It only looks: it never formats, repairs or deletes anything.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/drives-dark.webp">
  <img alt="Drives: one drive needs a look, with the reason" src="docs/images/drives-light.webp" width="680">
</picture>

- **Good for you if** you have several drives, above all in a USB dock, and one is slow or keeps disappearing.
- **Needs** nothing for space, errors and dropouts. Health readings from inside the drive come from [a list you keep](tools/jbod#what-it-reads); without it, health shows as unknown.

**[Install Drives](../../releases/latest/download/drives-setup.exe)** · [Details](tools/jbod)

### [Space Hunter](tools/space-hunter)

**Shows what is filling a drive and how to get the space back.** Lists what can go, biggest first: old downloads, temporary files, caches, unfinished game installs. For each one it says what happens if you remove it and gives you the command. It deletes nothing itself.

- **Moving instead of deleting.** It can move big caches to another drive and leave a link behind, so your programs keep working. You see the plan before anything moves, and each move can be undone.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/space-hunter-dark.webp">
  <img alt="Space Hunter: a drive at 84 percent, and a plan that frees 92 GB" src="docs/images/space-hunter-light.webp" width="680">
</picture>

- **Good for you if** a drive is nearly full and you do not know what is safe to remove.
- **Needs** nothing else.

**[Install Space Hunter](../../releases/latest/download/space-hunter-setup.exe)** · [Details](tools/space-hunter)

### [Drive Flipper](tools/drive-flipper)

**Tests and wipes a used drive, then makes a certificate for the buyer.** Reads the drive's own health data and every part of its surface, overwrites everything and checks the result, then makes a certificate with a grade that you can print. It refuses to wipe the drive Windows is on and any drive you mark as protected. **A wipe cannot be undone.**

<img alt="A drive health certificate: grade A, health readings, surface test and wipe" src="docs/images/drive-flipper.webp" width="460">

- **Good for you if** you are selling or giving away a drive, and the buyer wants proof that it works and is empty.
- **Needs** the free [smartmontools](https://www.smartmontools.org). Testing and wiping are commands in an administrator terminal; the window shows the results. A full test takes hours.

**[Install Drive Flipper](../../releases/latest/download/drive-flipper-setup.exe)** · [Details](tools/drive-flipper)

## Claude Code and research

### [Reddit Search](tools/reddit-search)

**Saves Reddit threads as clean text you can search and quote.** Give it a thread's link and it saves the post and its best comments, each with author, date, score and link. Everything saved can be searched later, also offline. It reads a public archive, Arctic Shift, so you need no Reddit account.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/reddit-search-dark.webp">
  <img alt="Reddit Search: a saved, made-up thread with its comments, dates and scores" src="docs/images/reddit-search-light.webp" width="680">
</picture>

- **Good for you if** you are researching a product or a problem and want to quote what people said, with links.
- **Needs** links to threads, added with a command. The window searches what is saved. It also works as a tool for an AI assistant.

**[Install Reddit Search](../../releases/latest/download/reddit-search-setup.exe)** · [Details](tools/reddit-search)

### [Broadcast](tools/broadcast)

**One note that every Claude Code project reads, and a check for leaked secrets.** For people who use Claude Code, Anthropic's coding assistant. Write an instruction once and every project on your PC reads it at its next start. A note can have an end date.

- **Release check.** Before you publish a project, it looks for passwords, keys, email addresses and folder names in the files, and in earlier versions if you ask.
- **Usage limits.** Shows when Claude Code hit a usage limit. The included program `lw` helps background work continue afterward.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/broadcast-dark.webp">
  <img alt="Broadcast: the release check found a key, a password, an email address and a user folder" src="docs/images/broadcast-light.webp" width="680">
</picture>

- **Good for you if** you repeat the same instructions in every project, or are about to make a project public.
- **Needs** [Claude Code](https://claude.com/claude-code). The release check works without it, on any project in git.

**[Install Broadcast](../../releases/latest/download/broadcast-setup.exe)** · [Details](tools/broadcast)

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
