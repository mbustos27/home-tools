# Inbox ledger

Deadlines hiding in your inbox, kept in one local file and told by a Windows toast:

- return windows closing (stated, or guessed from the store's usual window or its holiday return dates, and marked as a guess)
- free trials turning into paid plans
- subscription renewals, with a flag when the price went up since the last charge
- bills with due dates, and payments that failed
- a charge from a merchant **after** a confirmed cancellation
- credit, gift cards and points that expire, warranties that end

The program never reads mail. Claude reads Gmail (search and read only) following [docs/SCAN.md](docs/SCAN.md)
and hands the rows to `deadlines ingest`. Running the same scan twice changes nothing; rows you mark done stay done.

Rows close by themselves when a return window, trial or renewal date has passed, when a later email says a bill or failed payment
was charged within 31 days, or when a payment failed again (the newer row stays). A bill that is only late stays open.
`deadlines list --all` shows closed rows with the reason, and `deadlines reopen <id>` keeps one open.

## Use

```
deadlines due                 what is due in the next 7 days, plus anything flagged
deadlines today [--json]      the three soonest within 7 days, without amounts (--json for a launcher: up to 20)
deadlines digest              everything, as Markdown (also saved as digest.md)
deadlines done 4              handled
deadlines snooze 4 2026-11-20
deadlines notify --register   once, to allow toasts (writes one per-user registry key; --unregister removes it)
deadlines policies            the return windows used for guesses
```

Data: `%LOCALAPPDATA%\inbox-ledger\ledger.json` (previous version kept as `ledger.json.bak`; `deadlines undo` puts it back).
Your own return windows go in `policies.json` there, e.g. `[{"merchant":"Best Buy","days":60,"note":"Plus member"}]`.

Holiday return dates are a dated table in `src/holidays.rs` (Amazon, Best Buy, Walmart, Target, Apple), each with the store page it came from.
The later of the usual window and the holiday date is used; an item that could be an exception (an Apple product from Amazon) gets the exception's date.
The rows cover fall 2026 only; add the next season's rows when stores publish them.

## Build

PATH needs `~/.cargo/bin` and WinLibs `%LOCALAPPDATA%\Programs\winlibs\mingw64\bin`.

```
cargo test
cargo clippy --all-targets
cargo build --release
```

Tests run the binary in a temporary folder with a fixed date and a toast test hook (`INBOX_LEDGER_TOAST_FILE`), so they never show a toast or touch the registry.
