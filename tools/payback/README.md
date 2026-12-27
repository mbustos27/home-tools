# payback

**Who owes you, who paid you back, and which payments still need sorting.** One page on your own computer.

- **Payments come from your emails.** Zelle, Venmo, Cash App, PayPal and Apple Cash. The program has no mail access; an
  assistant reads the mail by [docs/SCAN.md](docs/SCAN.md) and hands over the rows.
- **Sorted when it is clear.** A memo that says "reimburse" is a payback. A payment with the same name and amount as
  something owed settles it. The rest wait for one click.
- **Checked against the bank.** An email can be faked. A payment says "email only" until a bank row matches, and turns red
  when the bank covers that day and has no such deposit (Zelle only).
- **Pick, not type.** Load recent purchases and choose the one someone owes you for: all of it, half or a third.
- **Reminders.** "Copy a reminder" puts a message with everything one person owes on the clipboard. Nothing is sent.
- **Undo.** Every change can be taken back.

## Start

Needs [Rust](https://rustup.rs).

```
cargo install --path .
payback ui
```

The page is at <http://127.0.0.1:8795> and only that computer can open it.

| Command | |
|---|---|
| `payback owe Sam 40 "concert ticket" --date 2026-12-01` | someone owes you |
| `payback show` | the page as text, with the numbers the commands use |
| `payback today` | how many payments wait to be sorted, without amounts; `--json` for a launcher |
| `payback back 12 --toward 4` | payment 12 pays back item 4 (`not 12`: it is not a payback) |
| `payback paid 4 20` | $20 of item 4 came in cash |
| `payback write-off 4` | stop counting item 4 |
| `payback ingest rows.json` | payments from emails |
| `payback bank activity.csv` | confirm them with a bank CSV (date, description, amount) |
| `payback purchases activity.csv` | the last 60 days of purchases, to pick from in the window |
| `payback undo` | take the last change back; also the way back from a damaged `ledger.json` |

## Your data

`~/.payback` (or `PAYBACK_HOME`) holds `ledger.json` and the version before the last change. An optional `config.json`
accepts more senders: `{"senders": {"Zelle": ["mybank.com"]}}`.

## Checks

```
cargo test
cargo clippy --all-targets -- -D warnings
```

[MIT license](LICENSE). Not affiliated with any service or bank named here.
