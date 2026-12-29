# shop-hub

A local, private, read-only shopping manager for one person on Windows, inspired by Shopify's
Shop app:

- **Packages.** Orders and tracking numbers from your own receipt emails (Claude reads Gmail
  following [docs/SCAN.md](docs/SCAN.md) and writes `orders.json`; the program never reads
  mail), or typed in. The carrier comes from the number; each package gets the carrier's own
  tracking link, and live status where you have put in your own API keys.
- **Watchlist and price alerts.** Save a product page from any store. Each check is one product
  read, at most every 6 hours per item (default 12), with jitter. Alerts at or below your
  target, on a real drop, when it is back in stock, and when a store says no.
- **Best real price.** Offers for one exact product across stores, ranked by the real total
  (code shown on the page, shipping when stated, unknown shipping stays unknown), with reasons.
- **Gear, gifts and secondhand.** Buy Check, Gift Check and Resale Search open from the window and
  run as `shop gear`, `shop gift` and `shop resale`, on the same saved data as before.
- **Returns and warranties.** A return deadline per order (from delivery when known, otherwise
  an estimate from the order date) and a warranty deadline, with reminders 7 and 2 days before.

## Rules (enforced in code and tested)

- **Read-only.** It never buys, never touches a cart or checkout, never signs in to a store,
  never creates an account, never posts a form, and never connects to an Amazon account.
- **One honest identity** (`shop-hub/<version> (personal shopping manager; one user; read-only)`),
  no browser headers, no proxies, no headless browser.
- **robots.txt first**, at least **5 s between requests** to one host, one at a time. A 429 is
  waited out once (at most 120 s); a second one stops. A **bot check, CAPTCHA or challenge page
  stops at once**: the item gets one "checks paused" alert telling you to open the page in your
  own browser, and the store is left alone for a day. shop-hub never retries around a "no".
- Shopify stores are read through the documented one-product route (`/products/<handle>.js`),
  **never** `/products.json` catalog paging. Shopify Global Catalog results (`shop find`) are
  shown live and never stored. Amazon pages are never fetched.
- **Keys are never printed**, logged, put in a URL, or sent anywhere but their own API host.
- **Email privacy:** only merchant, order number, dates, items, totals, tracking numbers,
  return terms and the message id are kept. No email bodies, addresses or payment details.

The full design is docs/DESIGN.md.

## Quickstart

Build (GNU toolchain; PATH needs `~/.cargo/bin` and `%LOCALAPPDATA%\Programs\winlibs\mingw64\bin`):

```
cargo build --release
```

The program is `target\release\shop.exe`.

```
shop watch add https://gadgetgeek.test/products/bright-lamp9-v2-solid-body-2-2-lamp --variant "Matte Black" --target 50
shop watch check --id 1          # one read now: robots.txt plus the product
shop watch list

shop offers import offers.json   # a research agent's or your own JSON (format: crates/core/src/ingest.rs)
shop offers show lamp9-solid-black

shop orders ingest orders.json   # written by Claude from your receipt emails (docs/SCAN.md)
shop orders list
shop track add 1Z5R89390357567127 [--order order:example-store.com:1001]
shop deadlines [--days 14]       # and: shop deadlines done <id>
shop inbox [list]                # deadlines from email; shop inbox help for all of them
                                 # the window shows both as one list, each return once
shop gear [--business] ...       # Buy Check: what a purchase needs to work with your gear
shop gift ...                    # Gift Check: gifts across store catalogs, within a budget
shop resale ...                  # Resale Search: one search across resale sites
shop today [--json]              # packages by tomorrow and deadlines within 7 days; --json for a launcher

shop check                       # everything due: watched items, package lookups, reminders
shop alerts [--all]              # and: shop alerts seen <id|all>
shop restore                     # the daily copies of the database; shop restore 1 --yes puts one in place
shop ui [--port 8783] [--no-open]
```

List commands take `--json`. `shop <command> --help` explains each one.

### `shop check`

Reads every watched item that is due (one product read each), looks up packages not yet
delivered where you have a key (at most every 6 hours; `shop track refresh` does it now), and
stores deadline reminders. It prints a short summary. New alerts become one Windows toast once
toasts are set up; until then they are printed. Running it twice changes nothing the second
time. It is meant for a scheduled task (for example every few hours).

### Toasts

`shop toasts register` writes one per-user registry value,
`HKCU\Software\Classes\AppUserModelId\ShopHub.Shop` `DisplayName = "shop-hub"` (no admin), so
Windows will show shop-hub's toasts. `shop toasts unregister` removes exactly that value (and the
key when nothing else is in it). `shop toasts status` says which is in force. Nothing is
registered until you run it.

## Where things live

- Data: `%APPDATA%\shop-hub\` (`shop.db`, SQLite; a copy for each of the last seven days it was used in `copies`). Set `SHOP_HUB_DATA_DIR` to use another folder
  (tests and portable use).
- Settings: `%APPDATA%\shop-hub\config.toml`:

  ```toml
  ucp_agent_profile_url = "https://..."   # your own agent profile, needed for `shop find`
  default_check_hours = 12                # for new watch items (6 to 720)
  ```

- Keys: `%APPDATA%\shop-hub\keys.toml` (`shop keys status` says which are set, never the values):

  ```toml
  [ups]
  client_id = "..."
  client_secret = "..."
  [fedex]
  client_id = "..."
  client_secret = "..."
  [dhl]
  api_key = "..."
  [ship24]
  api_key = "..."
  monthly_shipments = 10   # optional; the free plan's 10 new packages a month
  ```

  Environment variables override the file field by field: `SHOP_HUB_UPS_CLIENT_ID`,
  `SHOP_HUB_UPS_CLIENT_SECRET`, `SHOP_HUB_FEDEX_CLIENT_ID`, `SHOP_HUB_FEDEX_CLIENT_SECRET`,
  `SHOP_HUB_DHL_KEY`, `SHOP_HUB_SHIP24_KEY`. eBay keys are buy-check's (`EBAY_CLIENT_ID` and
  `EBAY_CLIENT_SECRET`, or buy-check's `ebay-keys.toml`). USPS has no client: since 1 April 2026
  its API serves only the shipper; USPS packages get the USPS link (or Ship24 status with a key).

## Crates

| Crate | What it does |
|---|---|
| `shop_core` | model, SQLite storage, ingest, deadlines, ranking, alert rules (no network) |
| `shop_sources` | the polite fetcher, product reads, Shopify UCP, eBay |
| `shop_track` | tracking-number detection, carrier links, carrier and Ship24 clients |
| `shop_ui` | the window on 127.0.0.1 |
| `shop-hub` (`crates/cli`, binary `shop`) | the commands, the check runner, adapters between the crates, toasts |

## Tested, and not yet tried live

`cargo test --workspace` runs offline with invented fixtures and fake transports and clocks
(never real people's data or email text). `cargo clippy --workspace --all-targets -- -D warnings`
is clean.

Tried live on 2026-11-17: one Shopify product read (`gadgetgeek.test`, robots.txt plus the product's
`.js`), offers import and ranking, tracking-number detection and links, and the window on a
local port.

**Not yet run against the live services:**

- Every tracking client (UPS, FedEx, DHL, Ship24): built from their documentation, tested with
  invented answers shaped like the docs; no keys yet.
- Shopify Global Catalog search (`shop find`): needs your own agent profile URL.
- eBay offers through the Browse API: needs your eBay developer keys.
- Walmart product pages (the price in the page's own data, only when Walmart is the seller) were
  read live on 2026-12-25. Its search is closed to programs by robots.txt, so an item needs its link.
- WooCommerce Store API and JSON-LD / Open Graph page reads: tested with fixtures only.
- A real Windows toast: `shop toasts register` has not been run; the toast XML is checked by
  Windows' own parser in a test, and delivery is tested through a file hook.
