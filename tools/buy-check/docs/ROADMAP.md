# Roadmap: where item facts can come from

buy-check never signs in to a store and never buys. Today every item arrives as a JSON
item file, written by hand or by the price-scout agent from a public, signed-out listing.
A marketplace gets automated support only if it offers an official API we're allowed
to use. Researched 2026-10-24.

| Marketplace | Official API? | Plan |
|---|---|---|
| Amazon | Not for shoppers; terms forbid scraping | Manual: price-scout reads the public page and writes the item file. Never connect any Amazon account, personal or business. |
| eBay | **Yes**: Browse API, free developer keys, app-only token (no eBay user sign-in) | **Done (0.2.0):** `ebay search` (new or used, max price, local pickup with `--near ZIP --radius`) and `ebay item` (listing → item file, `--check`). Not yet run against live eBay: it's built from the published spec and tested with recorded-shape replies. One developer report says item location data is often missing, so treat local results as a hint. The old Finding API was shut down in Feb 2025; this uses Browse only. |
| OfferUp | No. Terms (section 7) forbid bots, scrapers and unapproved third-party apps | **Done (0.6.0):** paste the listing's copied text. Third-party "OfferUp scraper" services exist; we don't use them. |
| Facebook Marketplace | No public API; listings need a login; Meta forbids scraping | **Done (0.6.0):** paste the listing's copied text. |
| Mercari, Poshmark, Craigslist | No official listing API found | **Done (0.6.0):** paste the listing's copied text. |
| Reverb (music gear) | Has an API, but it needs an auth token from a Reverb account | Maybe later, only if the user wants it and creates a token themselves. |

## Ideas
- A used-item check: for marketplace listings, flag missing serial/model photos, "for
  parts", no-returns, and prices far below the new price (scam pattern).
- Watchlist sync with price-scout's `watchlist.json`.
- Compatibility rules for more categories (monitors: input vs GPU outputs; controllers:
  wired/wireless and platform; RAM: generation and speed; M.2 enclosures: key and length).
