# The shelf list

A shelf list says what the library is meant to hold. `library plan` compares it with what is there, and `library fetch` downloads a batch you name.

## Columns

`id, shelf, name, method, url, bytes, basis, note, dest, sum`

- `method` is `download`, `rsync`, `mirror` or `manual`. `fetch` runs `download` rows only.
- `bytes` is an estimate. Leave it empty when the size is not known.
- `sum` is the address of a `.sha256` or `.md5` file, when the site publishes one.

## The starter list

`shelves/starter.csv` is an example: Wikipedia and its sister wikis, some Stack Exchange sites, public first aid and preparedness guides, and two ebook collections, with the Kiwix file names and rounded sizes listed on 2026-10-30. Newer editions replace old ones on the Kiwix site, so check a file name before fetching. Copy the list, keep what you want and add your own rows.

```
library plan --root C:\library --shelves shelves\starter.csv --budget-gb 250
```

- Wikipedia "top" and "simple" are small samples. The full no-pictures Wikipedia contains most of what they hold.
- Project Gutenberg's own command uses `--del`, so point it only at a dedicated empty folder, and take a subset rather than the whole tree.
- A basis of `unknown` keeps `verify` at "attention" until `library settle` records what the license is.

## Rules of thumb for the rights basis (US, not legal advice)

- Published **1930 or earlier**: public domain in the US since 1 January 2026.
- Published **1931 to 1963** without a renewed copyright: public domain. Check the renewal records per work.
- **US federal government works**: no copyright (`government-work`).
- **Other countries** use other terms, often life plus 70 years, sometimes plus 50.
- A **translation, edition, foreword or set of illustrations** can carry its own copyright even when the original text is old. The note should name the edition.
- Wikipedia, Stack Exchange and most Kiwix content are **CC BY-SA**: keep the credit and share alike. OpenStreetMap data is **ODbL**.
- When unsure, record `unknown`.
