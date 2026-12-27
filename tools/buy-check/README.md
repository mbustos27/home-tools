# buy-check

Before you buy something, works out what else it needs to actually work with the gear you
own: brackets, cables, power, the right port. Gives you a short list with clean links,
then **you** add to cart and pay, signed in on your own.

- Two programs from one core:
  - **`buy-personal`** for your own purchases.
  - **`buy-business`** for the office. It also checks the approval limit, whether the
    seller provides a business invoice, and which expense account the purchase goes to.

  Each has its own folder, setup and ledger. They never read each other's files.
- **Offline, except `ebay` commands.** The checks have no network code. The only part
  that goes online is the separate `buy_check_ebay` crate, and only when you run an
  `ebay` command. It reads public listings through eBay's official Browse API using
  your developer keys (an app token). It never signs in to eBay, never bids, never buys.
  A test fails if a network library is ever added to the core.
- **Never signs in anywhere, never adds to cart, never buys.** No Amazon account, personal or business.
- **No guessing.** A fact the listing doesn't state becomes a "check before buying" question.

## While you browse: the extension

`extension/` is a browser extension for Chrome, Edge, Opera and other Chromium browsers. On a product page
(Amazon, eBay, Newegg, Best Buy, B&H, Walmart, Micro Center) a small panel shows the
verdict for your gear: brackets, cables, port speed, revision limits, and whether you
already own it.
- It reads only product facts, never your account, cart, orders, name or address.
- It sends them only to buy-check on 127.0.0.1, and only after you allow it in the window.

Install steps are in `extension/README.md`. The window must be running (`buy-personal ui`).

## The window

```
buy-personal ui        # opens http://127.0.0.1:8772 in your browser (business: 8773)
```

The window has four tabs:
- **Check:** paste a link or a listing's text, fix or fill in what's missing, and the result updates as you type.
- **eBay:** search, then pick a listing to check.
- **My gear:** your ports, drives and accessories, plus *Detect from this PC*.
- **History:** record purchases and read saved reports.

The window is served on 127.0.0.1 only. It refuses other hosts and only takes changes from its own page.

## Facebook, OfferUp and Craigslist listings

These sites have no API buy-check may use, so nothing is fetched. Copy the listing's
title, price and description, then paste it into the link box on the Check tab. It fills
in the form and lists what it read. From the command line:

```
Get-Clipboard | buy-personal paste --url "<link>"      # or: paste listing.txt
buy-personal paste listing.txt --out item.json         # also writes an item file to finish by hand
```

A private seller's name isn't kept, and neither is the description. "Like new" counts as
used, and a fact the text doesn't state stays a question.

## Running in the background

```
buy-personal autostart on     # starts with Windows, no window; serves personal (8772) and business (8773)
buy-personal autostart off
```

`autostart on` copies `buy-check-bg.exe` to `%LOCALAPPDATA%\buy-check\bin`, so rebuilding
never collides with the running copy. It then adds a Startup shortcut, which Windows
also lists under Settings → Apps → Startup, and starts it. Errors go to
`buy-check.log` in the data folder. The window's My gear tab has the same switch and
a Stop button. After rebuilding, run `autostart on` again to install the new build.

## Fits inside my PC

`detect --apply` also records what's inside the PC in `hardware.toml`:
- processor
- memory sticks, with their rated speed read from the part number
- NVMe and SATA drives
- graphics card
- Bluetooth

The program writes that file itself; your own `setup.toml` is separate. Together with the
board's published specs in `data/boards.toml`, the checks cover:

- **Memory:** DDR4 vs DDR5, laptop SO-DIMM, free slots vs the kit, the board's
  maximum, all 4 slots filled (slower DDR5), mixing kits, and whether EXPO is on.
- **M.2 SSDs:** length vs each slot, free slots, PCIe generation per slot (taking your
  CPU into account), M.2 SATA.
- **Graphics cards:** the PCIe slot, the card you already have, the recommended power
  supply vs yours (`kind = "psu"`, `watts`), and length vs your case
  (`kind = "case"`, `max_gpu_mm`).
- **Internal SATA drives:** free SATA ports.
- **Keyboards, mice, headsets, controllers, hubs, webcams:** Bluetooth vs a USB receiver vs wired.

## Cheaper elsewhere

On a product page with a model number, the extension asks buy-check to search eBay
through the official API for the same model, new. Listings must carry that model number
in their title, and the panel shows the cheapest total delivered and the saving. Amazon
pages also get a camelcamelcamel price-history link. That's only a link: nothing is
fetched from camelcamelcamel.

## Your ports, worked out for you

```
buy-personal detect --apply
```

This reads the motherboard model from Windows (or Linux), looks up its rear-panel ports in `data/boards.toml` (from the maker's spec page), and writes them into setup.toml. A backup of the old file is kept. For a board that isn't in the table yet, add an entry to `boards.toml` in the data folder.

## Revisions

When a product is sold in several revisions, record what differs and the check works out whether it matters:

```json
"revisions": [{"model": "D4-100200A", "max_drive_tb": 22}, {"model": "D4-100200C", "max_drive_tb": 32}]
```

With `capacity_gb` on your drives in setup.toml, it compares the limit with your largest drive. It also tells which revision the listing is, from its model number.

## Use

```
buy-personal init                    # writes setup.toml to the data folder; edit it to list your gear
buy-personal check item.json         # report + saved copy; recommended accessories go in the ledger
buy-personal paste listing.txt       # the same check from a listing's copied text
buy-personal bought "drive brackets" --kind bracket-2.5-to-3.5 --qty 4 --price 17.99
buy-personal used "drive brackets" --kind bracket-2.5-to-3.5 --qty 4   # fitted elsewhere, no longer spare
buy-personal owned                   # what the checks count as already owned
buy-personal link "<amazon url>"     # https://www.amazon.com/dp/ASIN, tracking and affiliate tags removed
buy-personal sources                 # where item facts can come from (see docs/ROADMAP.md)
```

### eBay

1. Get keys at developer.ebay.com → Application Keys. The Production keyset reads real
   listings; the Sandbox keyset only sees test data.
2. Give them to the tool in one of two ways. Either set environment variables,
   `EBAY_CLIENT_ID` and `EBAY_CLIENT_SECRET` (plus `EBAY_SANDBOX=1` for sandbox keys),
   or create `%APPDATA%\buy-check\ebay-keys.toml`:
   ```
   client_id = "…"
   client_secret = "…"
   sandbox = false
   ```
   Both editions share one keys file. The secret is never printed, logged, or written into reports or item files.
3. Use it:
   ```
   buy-personal ebay status
   buy-personal ebay search dockmate 4 bay enclosure --used --max 90
   buy-personal ebay search 4 bay enclosure --near 90012 --radius 15   # local pickup only
   buy-personal ebay item "https://www.ebay.com/itm/315123456789" --check
   ```
   `ebay item` writes an item file to `<edition>\items\` and, with `--check`, runs the
   check on it. eBay's data doesn't include the category, bays, connection or box
   contents. Add those to the item file from the listing; until you do, the report asks about each.

`buy-business` takes the same commands. Data lives in `%APPDATA%\buy-check\<edition>\`
(or `$XDG_DATA_HOME/buy-check/<edition>`). Set `BUY_CHECK_HOME` to override the base folder.

Item files: see `examples/items/`. Unknown fields are refused, so a typo can't silently
switch a check off.

## What it checks

- Drive bays vs your drives: 2.5" drives in 3.5" bays need brackets (minus the ones you
  own or bought); 3.5" in 2.5" bays, NVMe in SATA bays and M.2 are blockers.
- Connection vs your computer's ports, including slower-port warnings and USB-C to USB-A cables.
- What should be in the box for the category (cable, power adapter).
- Delivery date vs when you need it; condition; who sells and ships it; revisions.
- Already-owned products (setup or ledger).
- Business: approval limit, invoice, expense account, preferred sellers.

## Build

```
cargo test
cargo clippy --all-targets
cargo build --release      # target/release/buy-personal(.exe), buy-business(.exe)
```

MIT licence.
