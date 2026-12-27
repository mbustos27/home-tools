# tok-dupe

Turns a TikTok link, share text, caption, comment or screenshot into three AliExpress and Temu
searches, specific to broad, that you can edit before opening.

```
tok ui                                   # window at http://127.0.0.1:8792/
tok find <link or words or image> ...    # same, in the terminal
tok paste                                # paste several lines; an empty line finishes
```

`tok find` asks afterwards: `1`-`3` opens that search on AliExpress and Temu, `e1`-`e3` changes
its words, Enter or `q` finishes. `--open N` opens search N without asking.

tok-dupe makes no network requests. TikTok's oEmbed endpoint stopped returning captions and
cover images (checked December 16, 2026), so a bare video link has nothing to search: paste the
share text or caption, or add a screenshot.

## Where the words come from

| Clue | How it is read |
|---|---|
| Link | Title words inside TikTok Shop, Amazon and Temu product links (read as text, never loaded). An AliExpress item link is offered as is. |
| Pasted text | Share text, a comment that names the item, product words you type. |
| Pasted caption | A pasted caption counts only if it names a product; chatter gives no search. |
| Named in a hashtag | A hashtag that repeats caption words run together (`#posturecorrector`) names the product. |
| On screen | Your screenshots, read by the OCR built into Windows. |
| Brand | Brand names become a plain description ("Stanley" becomes "tumbler handle straw lid") and get a "not from the brand" line. |

Slang ("tiktok made me buy it", "run don't walk"), handles and filler hashtags are dropped. A
caption that names no product gives no search instead of a junk one.

## What it never does

Loads TikTok, TikTok Shop, Temu or AliExpress pages; signs in; adds to a cart; buys.

## AliExpress results in the window

Not included yet: it needs an AliExpress affiliate API key. The search links open the results in
your browser.

## Settings

- Data folder: `TOK_DUPE_HOME`, or `.tok-dupe` in your home folder.
- Your own words: `words.json` in the data folder, for example
  `{"slang": ["bougie"], "stop": [], "brands": [["owala", "water bottle straw lid"]], "nouns": ["frother"]}`.

## Build

```
cargo build --release --offline
cargo test --offline
cargo run -p tok_core --example review    # prints the searches for 14 sample captions
```

Test images are made up for the tests; none is from a real post.
