//! Reads links out of pasted text and the product words some links carry in their path.
//! Links are only read as text here; nothing is fetched.

use url::Url;

/// What a link is, as far as tok-dupe cares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkKind {
    /// A TikTok video or photo post with its numeric ID: oEmbed can read its caption.
    TikTokVideo { id: String },
    /// A TikTok short link (vm.tiktok.com, vt.tiktok.com, tiktok.com/t/...): oEmbed is tried with it as is.
    TikTokShort,
    /// A TikTok Shop product page. `words` come from the title part of the link, when it has one.
    TikTokShop { id: String },
    /// An Amazon product page; the title part of the link has the product words.
    Amazon,
    /// An AliExpress item page: no search needed, the item itself can be opened.
    AliExpressItem { id: String },
    /// A Temu product page; the link carries the product title.
    Temu,
    /// Any other link: kept out of the search words.
    Other,
}

/// One link found in the pasted text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub url: String,
    pub kind: LinkKind,
    /// Product words read from the link's path (empty when the link has none).
    pub words: Vec<String>,
}

/// Pulls every link out of `text` and returns them with the text that is left.
/// A link may be written with or without `https://` (TikTok share text sometimes drops it).
pub fn split_links(text: &str) -> (Vec<Link>, String) {
    let mut links = Vec::new();
    let mut rest = String::new();
    for token in text.split_whitespace() {
        let trimmed = token.trim_matches(|c: char| matches!(c, '(' | ')' | '<' | '>' | '"' | '\'' | ',' | '!' | '\u{201c}' | '\u{201d}'));
        if let Some(link) = parse_link(trimmed) {
            if !links.iter().any(|l: &Link| l.url == link.url) {
                links.push(link);
            }
        } else {
            rest.push_str(token);
            rest.push(' ');
        }
    }
    (links, rest.trim_end().to_string())
}

fn looks_like_link(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://") || {
        let host = l.split('/').next().unwrap_or("");
        l.contains('/') && host.contains('.') && KNOWN_HOSTS.iter().any(|h| host == *h || host.ends_with(&format!(".{h}")))
    }
}

const KNOWN_HOSTS: &[&str] = &["tiktok.com", "amazon.com", "amzn.to", "a.co", "aliexpress.com", "aliexpress.us", "temu.com"];

/// Parses one token as a link, or returns None if it is not one.
pub fn parse_link(token: &str) -> Option<Link> {
    if !looks_like_link(token) {
        return None;
    }
    let full = if token.to_ascii_lowercase().starts_with("http") { token.to_string() } else { format!("https://{token}") };
    let url = Url::parse(&full).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    let segs: Vec<String> = url.path_segments().map(|s| s.filter(|x| !x.is_empty()).map(decode).collect()).unwrap_or_default();
    let (kind, words) = classify(&host, &segs);
    Some(Link { url: canonical(&url, &kind), kind, words })
}

fn decode(s: &str) -> String {
    url::form_urlencoded::parse(s.as_bytes()).map(|(k, v)| if v.is_empty() { k.into_owned() } else { format!("{k}={v}") }).collect::<Vec<_>>().join("&")
}

fn is_host(host: &str, base: &str) -> bool {
    host == base || host.ends_with(&format!(".{base}"))
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn classify(host: &str, segs: &[String]) -> (LinkKind, Vec<String>) {
    if is_host(host, "tiktok.com") {
        if host.starts_with("vm.") || host.starts_with("vt.") || segs.first().is_some_and(|s| s == "t") {
            return (LinkKind::TikTokShort, vec![]);
        }
        // www.tiktok.com/@user/video/123 and /@user/photo/123
        if let Some(i) = segs.iter().position(|s| s == "video" || s == "photo") {
            if let Some(id) = segs.get(i + 1).filter(|s| digits(s)) {
                return (LinkKind::TikTokVideo { id: id.clone() }, vec![]);
            }
        }
        // www.tiktok.com/shop/pdp/<title-slug>/<id>, shop.tiktok.com/view/product/<id>
        if segs.iter().any(|s| s == "pdp" || s == "product") || host.starts_with("shop.") {
            let id = segs.iter().rev().find(|s| digits(s)).cloned().unwrap_or_default();
            let words = segs
                .iter()
                .skip_while(|s| *s != "pdp")
                .skip(1)
                .filter(|s| !digits(s))
                .flat_map(|s| slug_words(s))
                .collect();
            return (LinkKind::TikTokShop { id }, words);
        }
        return (LinkKind::Other, vec![]);
    }
    if is_host(host, "amazon.com") || host == "amzn.to" || host == "a.co" {
        // amazon.com/<Title-Words>/dp/<ASIN>
        let words = match segs.iter().position(|s| s == "dp") {
            Some(i) if i > 0 => slug_words(&segs[i - 1]),
            _ => vec![],
        };
        return (LinkKind::Amazon, words);
    }
    if is_host(host, "aliexpress.com") || is_host(host, "aliexpress.us") {
        if let Some(i) = segs.iter().position(|s| s == "item") {
            if let Some(id) = segs.get(i + 1).and_then(|s| s.strip_suffix(".html")).filter(|s| digits(s)) {
                return (LinkKind::AliExpressItem { id: id.to_string() }, vec![]);
            }
        }
        return (LinkKind::Other, vec![]);
    }
    if is_host(host, "temu.com") {
        // temu.com/<title-words>-g-601099512345678.html (sometimes under a country folder such as /us/)
        let last = segs.last().map(String::as_str).unwrap_or("");
        let stem = last.strip_suffix(".html").unwrap_or(last);
        let words = match stem.rfind("-g-") {
            Some(i) if digits(&stem[i + 3..]) => slug_words(&stem[..i]),
            _ => vec![],
        };
        return (LinkKind::Temu, words);
    }
    (LinkKind::Other, vec![])
}

/// Splits a title slug such as `Portable-Blender-USB-Rechargeable` into lower-case words.
pub fn slug_words(slug: &str) -> Vec<String> {
    slug.split(|c: char| c == '-' || c == '_' || c == '+' || c == ' ' || c == '%')
        .map(|w| w.trim().to_lowercase())
        .filter(|w| !w.is_empty() && w.chars().any(|c| c.is_alphanumeric()))
        .collect()
}

/// The link as shown and used: tracking parameters dropped, except on short links, which
/// carry nothing else.
fn canonical(url: &Url, kind: &LinkKind) -> String {
    let mut u = url.clone();
    u.set_fragment(None);
    match kind {
        LinkKind::TikTokShort | LinkKind::Other => {}
        _ => u.set_query(None),
    }
    u.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiktok_video_link_gives_its_id() {
        let l = parse_link("https://www.tiktok.com/@someone/video/7312345678901234567?is_from_webapp=1&sender_device=pc").unwrap();
        assert_eq!(l.kind, LinkKind::TikTokVideo { id: "7312345678901234567".into() });
        assert_eq!(l.url, "https://www.tiktok.com/@someone/video/7312345678901234567");
    }

    #[test]
    fn short_links_are_kept_whole() {
        for s in ["https://vm.tiktok.com/ZMabc123/", "vt.tiktok.com/ZSxyz/", "https://www.tiktok.com/t/ZT8abc/"] {
            assert_eq!(parse_link(s).unwrap().kind, LinkKind::TikTokShort, "{s}");
        }
    }

    #[test]
    fn tiktok_shop_slug_becomes_words() {
        let l = parse_link("https://www.tiktok.com/shop/pdp/portable-mini-blender-usb-rechargeable/1729384756102938").unwrap();
        assert_eq!(l.kind, LinkKind::TikTokShop { id: "1729384756102938".into() });
        assert_eq!(l.words, ["portable", "mini", "blender", "usb", "rechargeable"]);
    }

    #[test]
    fn amazon_and_temu_slugs_become_words() {
        let a = parse_link("https://www.amazon.com/Sunrise-Alarm-Clock-Wake-Light/dp/B0ABCDEF12/ref=sr_1_3?keywords=x").unwrap();
        assert_eq!(a.words, ["sunrise", "alarm", "clock", "wake", "light"]);
        let t = parse_link("https://www.temu.com/us/magnetic-phone-holder-car-mount-g-601099512345678.html?_x_sessn_id=abc").unwrap();
        assert_eq!(t.kind, LinkKind::Temu);
        assert_eq!(t.words, ["magnetic", "phone", "holder", "car", "mount"]);
        assert!(!t.url.contains("sessn"), "tracking dropped: {}", t.url);
    }

    #[test]
    fn aliexpress_item_link_gives_the_item() {
        let l = parse_link("https://www.aliexpress.us/item/3256805123456789.html?spm=a2g0o").unwrap();
        assert_eq!(l.kind, LinkKind::AliExpressItem { id: "3256805123456789".into() });
    }

    #[test]
    fn link_and_words_split_in_either_order() {
        let (a, ra) = split_links("Check this out! https://vm.tiktok.com/ZMabc123/ mini blender");
        let (b, rb) = split_links("https://vm.tiktok.com/ZMabc123/ Check this out! mini blender");
        assert_eq!(a, b);
        assert_eq!(ra, "Check this out! mini blender");
        assert_eq!(rb, "Check this out! mini blender");
    }

    #[test]
    fn plain_words_with_dots_are_not_links() {
        let (links, rest) = split_links("it's 4.5 stars... so good");
        assert!(links.is_empty());
        assert_eq!(rest, "it's 4.5 stars... so good");
    }
}
