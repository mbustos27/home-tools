//! Turns what was pasted (plus the caption and any on-screen text) into three searches,
//! specific to broad.

use crate::links::{split_links, LinkKind};
use crate::search;
use crate::words::{self, Extra};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// Where a clue came from. The order here is the trust order: a title in a link beats a caption.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum Source {
    Link,
    /// Caption words a hashtag repeats run together (#posturecorrector after "posture corrector").
    Named,
    Brand,
    Pasted,
    Caption,
    Screen,
    Hashtag,
}

impl Source {
    fn weight(self) -> f32 {
        match self {
            Source::Link => 3.0,
            Source::Named => 3.0,
            Source::Brand => 2.5,
            Source::Pasted => 2.0,
            Source::Caption => 2.0,
            Source::Screen => 1.5,
            Source::Hashtag => 1.0,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Source::Link => "Link",
            Source::Named => "Named in a hashtag",
            Source::Brand => "Brand",
            Source::Pasted => "Pasted text",
            Source::Caption => "Caption",
            Source::Screen => "On screen",
            Source::Hashtag => "Hashtags",
        }
    }
}

/// Everything the clue reader gets.
#[derive(Debug, Clone, Default)]
pub struct Input {
    /// What the person pasted or typed: links, share text, a comment, product words.
    pub pasted: String,
    /// The video's caption, from oEmbed.
    pub caption: Option<String>,
    /// Text read from the thumbnail and from screenshots.
    pub screen: Vec<String>,
}

/// One line of "where the words came from", shown so the person can see why a search says what it says.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClueLine {
    pub source: Source,
    pub label: &'static str,
    pub words: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Rung {
    /// Exact, Trait or Broad.
    pub name: &'static str,
    pub query: String,
    pub aliexpress: String,
    pub temu: String,
}

impl Rung {
    pub fn new(name: &'static str, query: &str) -> Rung {
        Rung { name, query: query.to_string(), aliexpress: search::aliexpress(query), temu: search::temu(query) }
    }
}

/// The result: searches, the clues behind them and the warnings to show.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Craft {
    pub ladder: Vec<Rung>,
    pub clues: Vec<ClueLine>,
    pub specs: Vec<String>,
    pub prices: Vec<String>,
    pub hints: Vec<String>,
    /// Brands named, with the plain description used instead.
    pub brands: Vec<(String, String)>,
    pub safety: bool,
    /// AliExpress items linked directly: no search needed.
    pub items: Vec<String>,
}

/// One cleaned piece of text.
#[derive(Debug, Default, PartialEq)]
struct Cleaned {
    words: Vec<String>,
    tag_words: Vec<String>,
    /// Every hashtag that is not slang, as written (letters and digits only).
    tags: Vec<String>,
    hints: Vec<String>,
    specs: Vec<String>,
    prices: Vec<String>,
    brands: Vec<(String, String)>,
}

/// Lower case, apostrophes dropped, punctuation to spaces; keeps `#`, `@`, `$` at a word start
/// and a `.` between digits.
fn normalize(text: &str) -> String {
    let chars: Vec<char> = text.to_lowercase().chars().filter(|c| *c != '\'' && *c != '\u{2019}').collect();
    let mut out = String::with_capacity(chars.len());
    for (i, &c) in chars.iter().enumerate() {
        let prev = if i > 0 { chars[i - 1] } else { ' ' };
        let next = chars.get(i + 1).copied().unwrap_or(' ');
        let keep = c.is_alphanumeric()
            || (matches!(c, '#' | '@' | '$') && (prev.is_whitespace() || out.ends_with(' ') || out.is_empty()))
            || (c == '.' && prev.is_ascii_digit() && next.is_ascii_digit())
            || (c == '-' && prev.is_ascii_digit() && next.is_alphanumeric());
        out.push(if keep { c } else { ' ' });
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Removes a whole-word phrase from space-separated text; returns whether it was there.
fn cut_phrase(text: &mut String, phrase: &str) -> bool {
    cut_phrase_to(text, phrase, "")
}

/// Replaces a whole-word phrase; returns whether it was there.
fn cut_phrase_to(text: &mut String, phrase: &str, with: &str) -> bool {
    let padded = format!(" {text} ");
    let needle = format!(" {phrase} ");
    if !padded.contains(&needle) {
        return false;
    }
    *text = padded.replace(&needle, &format!(" {with} ")).split_whitespace().collect::<Vec<_>>().join(" ");
    true
}

const UNITS: &[&str] = &[
    "oz", "ml", "l", "liter", "litre", "inch", "inches", "in", "cm", "mm", "ft", "pcs", "pc", "pack", "pk",
    "w", "mah", "v", "lb", "lbs", "kg", "qt", "gal", "count", "ct", "piece", "pieces",
];
/// Units that may follow a number as a separate word ("40 oz"). Short ones such as "in" are left
/// out: "2 in 1" is handled on its own.
const SPACED_UNITS: &[&str] = &[
    "oz", "ml", "liter", "litre", "inch", "inches", "cm", "mm", "ft", "pcs", "pack", "mah", "lb", "lbs", "kg",
    "qt", "gal", "count", "ct", "piece", "pieces",
];

/// Words of the TikTok app itself (tabs, buttons, counters) that a screenshot of the feed or a
/// Shop card picks up. A line made only of these goes; so does the "original sound" line.
const APP_WORDS: &[&str] = &[
    "following", "for", "you", "friends", "inbox", "profile", "home", "live", "explore", "shop", "now",
    "share", "search", "add", "comment", "comments", "see", "translation", "sponsored", "buy", "to", "cart",
    "sold", "reviews", "reply", "replies", "view", "more", "less", "ad", "follow", "message", "liked", "by",
];

/// "12.4K" likes or "1.2M" views on the side bar.
fn is_counter(t: &str) -> bool {
    t.strip_suffix(['k', 'm']).is_some_and(|n| is_number(n) && n.contains('.')) || t.strip_suffix('k').is_some_and(is_number)
}

/// "2d", "5h", "3w" after a handle: how long ago it was posted.
fn is_age(t: &str) -> bool {
    t.strip_suffix(['s', 'm', 'h', 'd', 'w', 'y']).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// Drops the app's own text from a screenshot so only what the post shows is left.
fn screen_text(text: &str) -> String {
    let mut out = Vec::new();
    for line in text.lines() {
        let n = normalize(line);
        let toks: Vec<&str> = n.split_whitespace().collect();
        if toks.is_empty() || n.starts_with("original sound") || line.trim_start().starts_with(['♫', '♪']) {
            continue;
        }
        let handle = toks.iter().any(|t| t.starts_with('@'));
        let kept: Vec<&str> = toks
            .iter()
            .copied()
            .filter(|t| !is_counter(t) && t != &"sold" && t != &"reviews" && !(handle && is_age(t)))
            .collect();
        let only_app = kept.iter().all(|t| APP_WORDS.contains(t) || !t.chars().any(char::is_alphabetic));
        if !only_app || kept.iter().any(|t| t.starts_with('$')) {
            out.push(kept.join(" "));
        }
    }
    out.join("\n")
}

fn is_number(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || c == '.') && s.chars().any(|c| c.is_ascii_digit())
}

/// "40oz", "1.2l", "2-pack" → Some("40oz") etc.
fn attached_spec(tok: &str) -> Option<String> {
    let split = tok.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (num, unit) = tok.split_at(split);
    let unit = unit.trim_start_matches('-');
    (is_number(num) && UNITS.contains(&unit) && unit != "in").then(|| spec(num, unit))
}

/// Sizes the way listings write them: "40oz", "380ml", but "2 pack" and "6 pcs".
fn spec(num: &str, unit: &str) -> String {
    let u = short_unit(unit);
    if matches!(u, "pack" | "pcs" | "count") {
        format!("{num} {u}")
    } else {
        format!("{num}{u}")
    }
}

fn short_unit(u: &str) -> &str {
    match u {
        "inches" | "inch" | "in" => "inch",
        "liter" | "litre" => "l",
        "pieces" | "piece" | "pc" => "pcs",
        "pk" => "pack",
        "lbs" => "lb",
        "ct" => "count",
        other => other,
    }
}

struct Tables {
    slang: Vec<String>,
    stop: HashSet<String>,
    brands: Vec<(String, String)>,
    nouns: HashSet<String>,
    vocab: HashSet<String>,
}

impl Tables {
    fn new(extra: &Extra) -> Tables {
        let mut slang: Vec<String> = words::SLANG.iter().map(|s| normalize(s)).chain(extra.slang.iter().map(|s| normalize(s))).collect();
        slang.sort_by_key(|s| std::cmp::Reverse(s.len()));
        let mut brands: Vec<(String, String)> =
            words::BRANDS.iter().map(|(b, d)| (normalize(b), d.to_string())).chain(extra.brands.iter().map(|(b, d)| (normalize(b), d.clone()))).collect();
        brands.sort_by_key(|(b, _)| std::cmp::Reverse(b.len()));
        let nouns: HashSet<String> = words::NOUNS.iter().map(|s| s.to_string()).chain(extra.nouns.iter().map(|s| s.to_lowercase())).collect();
        let vocab = nouns.iter().cloned().chain(words::MODIFIERS.iter().map(|s| s.to_string())).collect();
        Tables {
            slang,
            stop: words::STOP.iter().map(|s| normalize(s)).chain(extra.stop.iter().map(|s| normalize(s))).collect(),
            brands,
            nouns,
            vocab,
        }
    }

    /// Splits a run-together hashtag into known words, or None if any part is unknown.
    fn split_tag(&self, tag: &str) -> Option<Vec<String>> {
        if tag.is_empty() {
            return Some(vec![]);
        }
        // Longest known word first, so "minifridge" is "mini fridge", not "min ifridge".
        for end in (2..=tag.len()).rev() {
            if !tag.is_char_boundary(end) {
                continue;
            }
            let head = &tag[..end];
            if self.vocab.contains(head) {
                if let Some(mut rest) = self.split_tag(&tag[end..]) {
                    rest.insert(0, head.to_string());
                    return Some(rest);
                }
            }
        }
        None
    }

    fn clean(&self, text: &str) -> Cleaned {
        let mut c = Cleaned::default();
        let mut kept = Vec::new();
        for tok in normalize(text).split_whitespace() {
            if let Some(tag) = tok.strip_prefix('#') {
                self.tag(tag, &mut c);
            } else if tok.starts_with('@') {
                // a person's handle: never a product word
            } else if let Some(p) = tok.strip_prefix('$').filter(|p| is_number(p)) {
                c.prices.push(format!("${p}"));
            } else {
                kept.push(tok.to_string());
            }
        }
        let mut body = kept.join(" ");
        for (brand, desc) in &self.brands {
            if cut_phrase(&mut body, brand) {
                c.brands.push((brand.clone(), desc.clone()));
            }
        }
        for s in &self.slang {
            while cut_phrase(&mut body, s) {}
        }
        for cpd in words::COMPOUNDS {
            let joined = cpd.replace(' ', "_");
            while cut_phrase_to(&mut body, cpd, &joined) {}
        }
        let toks: Vec<&str> = body.split_whitespace().collect();
        let mut i = 0;
        while i < toks.len() {
            let t = toks[i];
            let next = toks.get(i + 1).copied();
            // "3 in 1" and "3-in-1" (which arrives as "3-in" "1")
            if is_number(t) && next == Some("in") && toks.get(i + 2) == Some(&"1") {
                c.specs.push(format!("{t} in 1"));
                i += 3;
                continue;
            }
            if let Some(n) = t.strip_suffix("-in").filter(|n| is_number(n)) {
                if next == Some("1") {
                    c.specs.push(format!("{n} in 1"));
                    i += 2;
                    continue;
                }
            }
            if is_number(t) {
                if let Some(u) = next.filter(|u| SPACED_UNITS.contains(u)) {
                    c.specs.push(spec(t, u));
                    i += 2;
                    continue;
                }
            }
            if let Some(s) = attached_spec(t) {
                c.specs.push(s);
            } else if t.chars().count() >= 2 && t.chars().any(|ch| ch.is_alphabetic()) && !self.stop.contains(t) {
                c.words.push(t.to_string());
            }
            i += 1;
        }
        c
    }

    fn tag(&self, tag: &str, c: &mut Cleaned) {
        let tag: String = tag.chars().filter(|ch| ch.is_alphanumeric()).collect();
        if tag.is_empty() || self.slang.iter().any(|s| s.replace(' ', "") == tag) || self.stop.contains(&tag) {
            return;
        }
        c.tags.push(tag.clone());
        if let Some((_, hint)) = words::CATEGORY_TAGS.iter().find(|(t, _)| *t == tag) {
            if !c.hints.iter().any(|h| h == hint) {
                c.hints.push(hint.to_string());
            }
            return;
        }
        if let Some((brand, desc)) = self.brands.iter().find(|(b, _)| b.replace(' ', "") == tag) {
            c.brands.push((brand.clone(), desc.clone()));
            return;
        }
        if let Some(parts) = self.split_tag(&tag) {
            // Only a tag that names a thing counts: #mini alone says nothing.
            if parts.iter().any(|p| self.nouns.contains(p)) {
                c.tag_words.extend(parts);
            }
        }
    }
}

/// Reads every clue and builds the searches.
pub fn craft(input: &Input, extra: &Extra) -> Craft {
    let t = Tables::new(extra);
    let (links, rest) = split_links(&input.pasted);
    // A few typed words ("cloud slides") rather than a pasted caption.
    let typed = rest.split_whitespace().count() <= 5;

    // Each source's words in their written order, strongest source first.
    let mut groups: Vec<(Source, Vec<String>)> = Vec::new();
    let mut specs = Vec::new();
    let mut prices = Vec::new();
    let mut hints = Vec::new();
    let mut brands: Vec<(String, String)> = Vec::new();
    let mut tag_words = Vec::new();
    let mut tags: Vec<String> = Vec::new();

    let link_text: Vec<String> = links.iter().flat_map(|l| l.words.clone()).collect();
    let mut texts: Vec<(Source, String)> = vec![(Source::Link, link_text.join(" ")), (Source::Pasted, rest)];
    if let Some(cap) = &input.caption {
        texts.push((Source::Caption, cap.clone()));
    }
    for s in &input.screen {
        texts.push((Source::Screen, screen_text(s)));
    }
    for (src, text) in texts {
        let c = t.clean(&text);
        specs.extend(c.specs);
        prices.extend(c.prices);
        for h in c.hints {
            if !hints.contains(&h) {
                hints.push(h);
            }
        }
        for b in c.brands {
            if !brands.iter().any(|x| x.0 == b.0) {
                brands.push(b);
            }
        }
        tag_words.extend(c.tag_words);
        tags.extend(c.tags);
        if !c.words.is_empty() {
            groups.push((src, c.words));
        }
    }
    // A hashtag that repeats two or three written words run together names the product.
    let mut named: Vec<String> = Vec::new();
    let mut first_named: Vec<String> = Vec::new();
    for tag in &tags {
        let found = groups.iter().find_map(|(_, ws)| {
            (2..=3).rev().find_map(|n| {
                let i = ws.windows(n).position(|w| w.concat().replace('_', "") == *tag)?;
                Some((ws[i..i + n].to_vec(), i.checked_sub(1).map(|p| ws[p].clone()).filter(|p| !t.nouns.contains(p))))
            })
        });
        if let Some((phrase, before)) = found {
            if !phrase.iter().all(|w| named.contains(w)) {
                if first_named.is_empty() {
                    first_named = phrase.clone();
                }
                // The describing word written just before it belongs to the name ("electric spin scrubber").
                named.extend(before);
                named.extend(phrase);
            }
        }
    }
    if !named.is_empty() {
        groups.push((Source::Named, named));
    }
    // Two brand names for one item (#stanleycup and "Stanley Quencher") describe it once.
    let mut descs: Vec<&str> = Vec::new();
    for (_, d) in &brands {
        if !d.is_empty() && !descs.contains(&d.as_str()) {
            descs.push(d);
        }
    }
    let brand_words: Vec<String> = descs.iter().flat_map(|d| d.split_whitespace().map(String::from)).collect();
    if !brand_words.is_empty() {
        groups.push((Source::Brand, brand_words));
    }
    if !tag_words.is_empty() {
        groups.push((Source::Hashtag, tag_words));
    }
    groups.sort_by(|a, b| b.0.weight().total_cmp(&a.0.weight()));
    dedupe(&mut specs);

    let safety = {
        let all = format!(" {} {} ", input.pasted.to_lowercase(), input.caption.clone().unwrap_or_default().to_lowercase());
        let found: String = groups.iter().flat_map(|g| g.1.iter()).cloned().collect::<Vec<_>>().join(" ");
        let all = format!("{all} {found} ");
        words::SAFETY.iter().any(|s| all.contains(&format!(" {s} ")) || all.contains(&format!(" {s}s ")))
    };

    let ladder = ladder(&groups, typed, &first_named, &specs, &hints, &t.nouns);
    let items = links
        .iter()
        .filter_map(|l| match &l.kind {
            LinkKind::AliExpressItem { id } => Some(search::aliexpress_item(id)),
            _ => None,
        })
        .collect();
    let clues = groups.iter().map(|(s, w)| ClueLine { source: *s, label: s.label(), words: w.iter().map(|x| x.replace('_', " ")).collect() }).collect();
    Craft { ladder, clues, specs, prices, hints, brands, safety, items }
}

fn dedupe(v: &mut Vec<String>) {
    let mut seen = HashSet::new();
    v.retain(|x| seen.insert(x.clone()));
}

/// Exact: the six best words and up to two sizes. Trait: the four best words. Broad: the
/// product named by a hashtag, or the product noun and the word before it. Words keep the
/// order they were written in.
fn ladder(groups: &[(Source, Vec<String>)], typed: bool, named: &[String], specs: &[String], hints: &[String], nouns: &HashSet<String>) -> Vec<Rung> {
    let is_noun = |w: &str| nouns.contains(w) || w.contains('_');
    let mut score: HashMap<&str, f32> = HashMap::new();
    let mut order: Vec<&str> = Vec::new();
    for (src, ws) in groups {
        let mut seen_here = HashSet::new();
        for w in ws {
            if !seen_here.insert(w.as_str()) {
                continue;
            }
            let bonus = if is_noun(w) { 1.5 } else { 1.0 };
            *score.entry(w).or_default() += src.weight() * bonus;
            if !order.contains(&w.as_str()) {
                order.push(w);
            }
        }
    }
    let pos = |w: &str| order.iter().position(|x| *x == w).unwrap_or(usize::MAX);
    let mut ranked: Vec<&str> = order.clone();
    ranked.sort_by(|a, b| score[b].total_cmp(&score[a]).then(pos(a).cmp(&pos(b))));

    // Words that score under a third of the best one are chatter next to a strong clue.
    let best = ranked.first().map(|w| score[w]).unwrap_or(0.0);
    let pick = |n: usize| -> Vec<&str> {
        let mut top: Vec<&str> = ranked.iter().filter(|w| score[**w] * 3.0 >= best).take(n).copied().collect();
        top.sort_by_key(|w| pos(w));
        top
    };
    let words = |ws: Vec<&str>| ws.join(" ").replace('_', " ");

    let mut rungs: Vec<Rung> = Vec::new();
    let mut push = |name: &'static str, q: String| {
        let q = q.trim().to_string();
        if !q.is_empty() && !rungs.iter().any(|r| r.query == q) {
            rungs.push(Rung::new(name, &q));
        }
    };
    // Text that names no product is chatter ("my coworker asked about this"): searching it finds
    // nothing useful. Words from a link, a brand or a hashtag are trusted, and so are a few words
    // the person typed ("cloud slides"); a pasted caption is not.
    let trusted = groups.iter().any(|(s, ws)| match s {
        Source::Caption | Source::Screen => false,
        Source::Pasted => typed && !ws.is_empty(),
        _ => true,
    });
    if ranked.is_empty() || (!trusted && !ranked.iter().any(|w| is_noun(w))) {
        if let Some(h) = hints.first() {
            push("Broad", h.clone());
        }
        return rungs;
    }
    let mut exact = words(pick(6));
    for s in specs.iter().take(2) {
        exact.push(' ');
        exact.push_str(s);
    }
    push("Exact", exact);
    push("Trait", words(pick(4)));

    let broad = if !named.is_empty() {
        words(named.iter().map(String::as_str).collect())
    } else if let Some(h) = ranked.iter().find(|w| is_noun(w)).copied() {
        // In "thermal label printer" the item is the last noun of the run: "label printer".
        // The first place it has a word before it wins: a screenshot can say "lamp" in the caption
        // and "sunset projection lamp" on the Shop card.
        let mut best_pair: Option<(&str, &str)> = None;
        'find: for (_, ws) in groups {
            for i in ws.iter().enumerate().filter(|(_, w)| *w == h).map(|(i, _)| i) {
                let mut j = i;
                while j + 1 < ws.len() && is_noun(&ws[j + 1]) {
                    j += 1;
                }
                let before = if j > 0 { ws[j - 1].as_str() } else { "" };
                if best_pair.is_none() || !before.is_empty() {
                    best_pair = Some((ws[j].as_str(), before));
                }
                if !before.is_empty() {
                    break 'find;
                }
            }
        }
        match best_pair {
            Some((head, "")) => words(vec![head]),
            Some((head, before)) => words(vec![before, head]),
            None => words(vec![h]),
        }
    } else {
        words(pick(2))
    };
    push("Broad", broad);
    rungs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(pasted: &str, caption: Option<&str>) -> Craft {
        craft(&Input { pasted: pasted.into(), caption: caption.map(String::from), screen: vec![] }, &Extra::default())
    }

    fn queries(c: &Craft) -> Vec<String> {
        c.ladder.iter().map(|r| r.query.clone()).collect()
    }

    #[test]
    fn slang_and_hashtags_never_reach_the_search() {
        let c = run("", Some("TikTok made me buy it 😭 this mini blender is a game changer #tiktokmademebuyit #kitchenfinds #fyp"));
        let q = queries(&c).join(" | ");
        for bad in ["tiktok", "game", "changer", "fyp", "kitchenfinds", "buy"] {
            assert!(!q.contains(bad), "{bad} in {q}");
        }
        assert_eq!(c.ladder[0].query, "mini blender");
        assert_eq!(c.hints, ["kitchen gadget"]);
    }

    #[test]
    fn hashtags_before_or_after_the_words_give_the_same_searches() {
        let a = run("", Some("#kitchenfinds #fyp portable blender 380ml usb rechargeable"));
        let b = run("", Some("portable blender 380ml usb rechargeable #kitchenfinds #fyp"));
        assert_eq!(queries(&a), queries(&b));
        assert_eq!(a.ladder[0].query, "portable blender usb rechargeable 380ml");
    }

    #[test]
    fn link_before_or_after_share_text_gives_the_same_searches() {
        let link = "https://www.tiktok.com/shop/pdp/magnetic-phone-holder-car-mount/1729384756102938";
        let a = run(&format!("{link} Check out this magnetic car phone mount on TikTok Shop!"), None);
        let b = run(&format!("Check out this magnetic car phone mount on TikTok Shop! {link}"), None);
        assert_eq!(queries(&a), queries(&b));
    }

    #[test]
    fn brand_is_swapped_for_a_plain_description_and_flagged() {
        let c = run("", Some("Stanley dupe for $12?? run don't walk #stanley"));
        assert_eq!(c.brands.len(), 1);
        assert_eq!(c.brands[0].0, "stanley");
        assert!(!queries(&c).join(" ").contains("stanley"));
        assert_eq!(c.ladder[0].query, "tumbler handle straw lid");
        assert_eq!(c.prices, ["$12"]);
    }

    #[test]
    fn sizes_are_kept_once_in_the_exact_search() {
        let c = run("40 oz tumbler, 40oz, 2-pack", None);
        assert_eq!(c.specs, ["40oz", "2 pack"]);
        assert_eq!(c.ladder[0].query, "tumbler 40oz 2 pack");
    }

    #[test]
    fn run_together_hashtag_names_the_product() {
        let c = run("", Some("obsessed with this 😍 #minifridge #fyp"));
        assert_eq!(c.ladder[0].query, "mini fridge");
    }

    #[test]
    fn nothing_useful_gives_no_searches_or_only_the_category() {
        assert!(run("", Some("omg you need this #fyp #viral")).ladder.is_empty());
        let c = run("", Some("you need this #cleaningtok"));
        assert_eq!(queries(&c), ["cleaning tool"]);
    }

    #[test]
    fn caption_chatter_with_no_product_gives_no_search() {
        assert!(run("", Some("wait for it 😂 my coworker asked about this at the office #fyp #viral")).ladder.is_empty());
        // A pasted caption is held to the same rule; a few typed words are searched.
        assert!(run("wait for it my coworker asked about this at the office #fyp", None).ladder.is_empty());
        assert_eq!(run("cloud slides", None).ladder[0].query, "cloud slides");
    }

    #[test]
    fn hashtag_that_repeats_caption_words_names_the_product() {
        let c = run(
            "",
            Some("I've been looking for something to help with my back pain from sitting at a desk all day and this posture corrector has been a lifesaver #posturecorrector #wfh"),
        );
        assert_eq!(c.ladder.last().unwrap().query, "posture corrector");
        assert!(c.ladder[0].query.starts_with("posture corrector"), "{:?}", c.ladder);
        let c = run("", Some("This 2-in-1 electric spin scrubber with 8 brush heads #cleaninghacks #spinscrubber"));
        assert_eq!(queries(&c), ["electric spin scrubber brush 2 in 1", "electric spin scrubber brush", "spin scrubber"]);
    }

    #[test]
    fn two_word_names_stay_together() {
        let c = run("https://www.temu.com/us/car-trash-can-with-lid-leakproof-mini-g-601099523456789.html", None);
        assert!(c.ladder[0].query.contains("trash can"), "{:?}", c.ladder);
        let c = run("omg what is the name of that bluetooth thermal label printer", None);
        assert_eq!(c.ladder.last().unwrap().query, "label printer");
    }

    #[test]
    fn three_in_one_is_a_size() {
        let c = run("3-in-1 wireless charging station", None);
        assert_eq!(c.specs, ["3 in 1"]);
        assert!(c.safety, "charging gets the safety line");
    }

    #[test]
    fn aliexpress_item_link_is_offered_as_is() {
        let c = run("https://www.aliexpress.com/item/3256805123456789.html?spm=x", None);
        assert_eq!(c.items, ["https://www.aliexpress.com/item/3256805123456789.html"]);
    }

    #[test]
    fn user_word_lists_add_to_the_built_in_ones() {
        let extra = Extra { slang: vec!["bougie".into()], nouns: vec!["frother".into()], ..Default::default() };
        let c = craft(&Input { pasted: "bougie milk frother".into(), ..Default::default() }, &extra);
        assert_eq!(c.ladder.last().unwrap().query, "milk frother");
        assert!(!c.ladder[0].query.contains("bougie"));
    }

    fn screen(text: &str) -> Craft {
        craft(&Input { screen: vec![text.into()], ..Default::default() }, &Extra::default())
    }

    #[test]
    fn feed_screenshot_leaves_out_the_app_text() {
        let c = screen(
            "Following  For You\nLIVE\n12.4K\nShare\n@cozyfinds · 2d\nthis lamp is everything\n♫ original sound - cozyfinds\n\
             Sunset Projection Lamp\n$12.99 · 5.2K sold\nShop now\nHome  Friends  +  Inbox  Profile\nAdd comment...",
        );
        let all = queries(&c).join(" | ");
        for junk in ["following", "live", "12.4k", "2d", "sold", "original", "cozyfinds", "inbox", "comment"] {
            assert!(!all.split([' ', '|']).any(|w| w == junk), "{junk} in {all}");
        }
        assert_eq!(c.ladder.last().unwrap().query, "projection lamp");
        assert_eq!(c.prices, ["$12.99"]);
    }

    #[test]
    fn screenshot_sizes_and_3d_stay() {
        // "3d" and "5m" are only post ages and view counts next to a handle.
        let q = queries(&screen("3D Printer Pen\nLED Strip Lights 5m")).join(" | ");
        assert!(q.contains("3d") && q.contains("printer") && q.contains("strip"), "{q}");
    }
}
