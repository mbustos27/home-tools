# Changelog

## 0.5.2

- **An installer**, `home-tools-setup.exe`. It installs all the tools or the ones you choose, without administrator rights, puts them in
  the Start menu with their own icons, and can start Launch Deck with Windows.
- **Profiles** on its first screen: everything, or Launch Deck with the everyday, games, drives, or Claude and research tools.
- **A small installer for each tool**, such as `budget-setup.exe`, for when you want only one. A second one joins the first, and Launch
  Deck lists tools added later.
- A newer installer updates the tools in place. If something goes wrong halfway, the old version is put back.
- Tools open from the Start menu without a console window.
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
