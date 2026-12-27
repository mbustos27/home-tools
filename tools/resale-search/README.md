# resale-search

One search across Depop, Grailed, Poshmark, Mercari and eBay (Vinted and Facebook Marketplace are there,
off unless picked). Search only: it never sells, signs in, adds to a cart, messages or buys.

```
resale ui                                            # window at http://127.0.0.1:8796/
resale find wool overcoat --size L --max 80 --open
resale find ... --save Coat                        # then: resale run Coat --open
resale find ... --pictures                           # one Google Images page covering every site
resale keep <listing link> --price 35 --shipping 7   # then: resale kept
```

## From TikTok to AliExpress and Temu

`resale dupe <link, words or screenshot files>` turns a TikTok link with its share text, a caption, a comment or a
screenshot into three searches, specific to broad. `resale dupe` alone reads pasted lines. The window has the same,
and can use the words on the resale sites too. TikTok, AliExpress and Temu pages are never loaded; screenshots are read
by the OCR built into Windows. This is the tok-dupe tool, carried here.

`saved`, `forget`, `drop`, `undo` and `sites` do the rest. `undo` also brings the lists back when `data.json` is damaged. `find`, `run`, `saved` and `kept` take `--json`.

## What each site gets

| Site | How | Carried in the link |
|---|---|---|
| Depop, Poshmark, Mercari, Vinted, Facebook | Its own search opens in the browser | Words, price, order |
| Grailed | Its own search opens in the browser | Words only |
| eBay | Link, plus results in the window through eBay's Browse API | Words, price, order, pre-owned |

The size is added to the search words. Depop's and Grailed's terms forbid automated reading of their
pages, so this program never loads a resale site's pages. It only builds links.

## eBay results

Set `EBAY_CLIENT_ID` and `EBAY_CLIENT_SECRET`, or put `client_id` and `client_secret` in
`ebay-keys.toml` in the data folder. One search is one Browse call plus one token call; the default
limit is 5,000 Browse calls a day. Without keys everything else works.

## Settings

Data folder: `RESALE_SEARCH_HOME`, or `.resale-search` in the home folder. `config.toml` there can add a
site, or replace one if it changes its link. The format is in `src/sites.toml`:

```
[[site]]
id = "example"
name = "Example"
url = "https://example.com/search"
words = "q"
max = "price_max"
newest = "sort=new"
```
