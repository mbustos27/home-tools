//! Just enough HTML reading for product data: `<script>` blocks of one type, `<meta>` tags and
//! the `<title>`. No parser crate; tolerant of attribute order, quoting style, case and
//! whitespace. Searches run on an ASCII-lower-cased copy, which keeps byte offsets.

/// How much of a page is scanned (pages are already capped at 8 MB when read).
const SCAN_LIMIT: usize = 8 * 1024 * 1024;

fn scan_part(html: &str) -> &str {
    let mut cut = html.len().min(SCAN_LIMIT);
    while !html.is_char_boundary(cut) {
        cut -= 1;
    }
    &html[..cut]
}

/// Attributes of a tag's inside (`script type="x" id=y async`): names lower-cased, values with
/// entities decoded. A bare attribute has an empty value.
pub fn attributes(inner: &str) -> Vec<(String, String)> {
    let b = inner.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let n = b.len();
    while i < n {
        while i < n && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        let start = i;
        while i < n && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'/' && b[i] != b'>' {
            i += 1;
        }
        if i == start {
            i += 1;
            continue;
        }
        let name = inner[start..i].to_ascii_lowercase();
        let mut j = i;
        while j < n && b[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < n && b[j] == b'=' {
            j += 1;
            while j < n && b[j].is_ascii_whitespace() {
                j += 1;
            }
            let value;
            if j < n && (b[j] == b'"' || b[j] == b'\'') {
                let q = b[j];
                let vs = j + 1;
                let mut k = vs;
                while k < n && b[k] != q {
                    k += 1;
                }
                value = &inner[vs..k];
                i = (k + 1).min(n);
            } else {
                let vs = j;
                let mut k = vs;
                while k < n && !b[k].is_ascii_whitespace() && b[k] != b'>' {
                    k += 1;
                }
                value = &inner[vs..k];
                i = k;
            }
            out.push((name, decode_entities(value)));
        } else {
            out.push((name, String::new()));
        }
    }
    out
}

/// The end of a tag that starts at `from` (just after `<name`): the index of its `>`, skipping
/// any `>` inside quoted attribute values.
fn tag_end(b: &[u8], from: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (i, &c) in b.iter().enumerate().skip(from) {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == b'"' || c == b'\'' => quote = Some(c),
            None if c == b'>' => return Some(i),
            None => {}
        }
    }
    None
}

/// Every `<name ...>` tag: (attribute text, index just after the `>`).
fn tags<'h>(html: &'h str, lower: &'h str, name: &str) -> Vec<(&'h str, usize)> {
    let needle = format!("<{name}");
    let b = lower.as_bytes();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = lower[from..].find(&needle) {
        let start = from + at + needle.len();
        from = start;
        // `<scripts>` or `<metadata>` are other tags.
        if !b.get(start).is_some_and(|c| c.is_ascii_whitespace() || *c == b'>' || *c == b'/') {
            continue;
        }
        let Some(end) = tag_end(b, start) else { break };
        out.push((&html[start..end], end + 1));
        from = end + 1;
    }
    out
}

/// The contents of every `<script>` whose type is `wanted` (e.g. "application/ld+json"),
/// ignoring case, whitespace and parameters like "; charset=utf-8".
pub fn scripts(html: &str, wanted: &str) -> Vec<String> {
    let html = scan_part(html);
    let lower = html.to_ascii_lowercase();
    let b = lower.as_bytes();
    let mut out = Vec::new();
    let mut from = 0;
    // Each script is skipped whole, so "<script" inside another script's code isn't a tag.
    while let Some(at) = lower[from..].find("<script") {
        let start = from + at + "<script".len();
        from = start;
        if !b.get(start).is_some_and(|c| c.is_ascii_whitespace() || *c == b'>' || *c == b'/') {
            continue;
        }
        let Some(end) = tag_end(b, start) else { break };
        let body_start = end + 1;
        let Some(len) = lower[body_start..].find("</script") else { break };
        from = body_start + len;
        let ty = attributes(&html[start..end]).into_iter().find(|(k, _)| k == "type").map(|(_, v)| v.trim().to_ascii_lowercase()).unwrap_or_default();
        if ty.split(';').next().unwrap_or("").trim() == wanted {
            out.push(html[body_start..body_start + len].to_string());
        }
    }
    out
}

/// Every `<meta>` with a `property`, `name` or `itemprop` and a `content`: (key lower-cased,
/// content with entities decoded). A tag with several of those keys gives one pair per key.
pub fn metas(html: &str) -> Vec<(String, String)> {
    let html = scan_part(html);
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    for (inner, _) in tags(html, &lower, "meta") {
        let attrs = attributes(inner);
        let Some(content) = attrs.iter().find(|(k, _)| k == "content").map(|(_, v)| v.trim().to_string()) else { continue };
        for (k, v) in &attrs {
            if matches!(k.as_str(), "property" | "name" | "itemprop") && !v.trim().is_empty() {
                out.push((v.trim().to_ascii_lowercase(), content.clone()));
            }
        }
    }
    out
}

/// The page's `<title>`, whitespace collapsed.
pub fn title(html: &str) -> Option<String> {
    let html = scan_part(html);
    let lower = html.to_ascii_lowercase();
    let (_, start) = tags(html, &lower, "title").into_iter().next()?;
    let len = lower[start..].find("</title")?;
    let t = collapse(&decode_entities(&html[start..start + len]));
    (!t.is_empty()).then_some(t)
}

pub fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The common HTML entities: named basics and numeric (`&#39;`, `&#x27;`).
pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // The ';' within the next 12 bytes. Searched byte-wise: slicing at byte 12 could cut a
        // multi-byte character in half ("&amp;日本語").
        let semi = rest.bytes().take(12).position(|b| b == b';');
        let decoded = semi.and_then(|end| {
            let ent = &rest[1..end];
            let ch = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                _ => {
                    let num = ent.strip_prefix('#')?;
                    let code = match num.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => num.parse().ok()?,
                    };
                    char::from_u32(code)
                }
            };
            ch.map(|c| (c, end))
        });
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_blocks_in_any_attribute_style() {
        let html = r#"<html><head>
          <SCRIPT id="a" TYPE = 'application/ld+json' >{"a":1}</SCRIPT>
          <script type="text/javascript">var x = "<script type='application/ld+json'>";</script>
          <script
             data-x=">" type=application/ld+json>{"b":2}</script >
          <script type="application/ld+json; charset=utf-8">{"c":3}</script>
          <scripts type="application/ld+json">no</scripts>
        </head></html>"#;
        let s = scripts(html, "application/ld+json");
        assert_eq!(s, vec![r#"{"a":1}"#.to_string(), r#"{"b":2}"#.to_string(), r#"{"c":3}"#.to_string()]);
    }

    #[test]
    fn meta_tags_and_title() {
        let html = "<head><title>\n  Lamp &amp; Co  </title><meta content=\"59.99\" property=\"product:price:amount\">\
                    <META PROPERTY='og:title' CONTENT='The &quot;LAMP9&quot;'/><meta name=description content=x></head>";
        let m = metas(html);
        assert!(m.contains(&("product:price:amount".into(), "59.99".into())));
        assert!(m.contains(&("og:title".into(), "The \"LAMP9\"".into())));
        assert!(m.contains(&("description".into(), "x".into())));
        assert_eq!(title(html).as_deref(), Some("Lamp & Co"));
    }

    #[test]
    fn entities() {
        assert_eq!(decode_entities("a &amp; b &#39;c&#x27; &bogus; &"), "a & b 'c' &bogus; &");
    }

    #[test]
    fn entities_next_to_non_ascii_text_never_panic() {
        assert_eq!(decode_entities("Café &amp; Crème brûlée"), "Café & Crème brûlée");
        assert_eq!(decode_entities("Café &amp; brûlée"), "Café & brûlée");
        assert_eq!(decode_entities("&amp;日本語のお茶"), "&日本語のお茶");
        assert_eq!(decode_entities("お茶 & 日本語の急須"), "お茶 & 日本語の急須");
        assert_eq!(decode_entities("&#x65e5;&#26412;"), "日本");
        // An ampersand followed by any number of ASCII letters, then multi-byte text: the
        // 12-byte look-ahead for ';' lands inside a character at some length.
        for n in 0..16 {
            let s = format!("x &{}é日本語;", "a".repeat(n));
            assert_eq!(decode_entities(&s), s, "{s}");
        }
        assert_eq!(title("<title>Thé &amp; café</title>").as_deref(), Some("Thé & café"));
        assert_eq!(metas("<meta property=\"og:title\" content=\"&amp;日本語\">"), vec![("og:title".to_string(), "&日本語".to_string())]);
    }
}
