//! Plaque text from the offline Wikipedia. `museum plaques` opens the ZIM once,
//! pulls the opening of each console's article and saves it to a small cache file, so the
//! museum itself never needs it again. Read-only on the ZIM.

use crate::catalog::fold_ascii;
use crate::consoles::CONSOLES;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_LEN: usize = 250;

/// Decodes the HTML entities Wikipedia pages actually use.
fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(end) = tail.bytes().take(12).position(|b| b == b';') else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let ent = &tail[1..end];
        let rep = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "nbsp" | "#160" => Some(' '),
            "ndash" | "mdash" => Some('-'),
            _ if ent.starts_with("#x") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32),
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match rep {
            Some(c) => {
                out.push(c);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Strips tags; drops `<sup>` (reference markers) and `<style>` contents entirely.
fn strip_tags(html: &str) -> String {
    let mut out = String::new();
    let mut skip_depth = 0usize;
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        if skip_depth == 0 {
            out.push_str(&rest[..lt]);
        }
        let Some(gt) = rest[lt..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[lt + 1..lt + gt].trim().to_ascii_lowercase();
        let name: String = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if matches!(name.as_str(), "sup" | "style" | "script") {
            if tag.starts_with('/') {
                skip_depth = skip_depth.saturating_sub(1);
            } else if !tag.ends_with('/') {
                skip_depth += 1;
            }
        }
        rest = &rest[lt + gt + 1..];
    }
    if skip_depth == 0 {
        out.push_str(rest);
    }
    out
}

/// The first real paragraph of an article, as plain ASCII text cut at a sentence end.
pub fn lead_paragraph(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut from = 0;
    let mut acc = String::new();
    while let Some(p) = lower[from..].find("<p") {
        let start = from + p;
        let next = lower.as_bytes().get(start + 2).copied();
        if !matches!(next, Some(b'>') | Some(b' ')) {
            from = start + 2;
            continue;
        }
        let Some(body_start) = lower[start..].find('>').map(|i| start + i + 1) else { break };
        let end = lower[body_start..].find("</p>").map(|i| body_start + i).unwrap_or(lower.len());
        let text = decode_entities(&strip_tags(&html[body_start..end]));
        let text = fold_ascii(&text);
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let text = text.replace(" ,", ",").replace(" .", ".").replace("( ", "(").replace(" )", ")");
        // The first real paragraph, plus the next ones while the plaque has room
        // (some articles open with a one-line paragraph).
        if text.len() >= 80 || (!acc.is_empty() && text.len() >= 40) {
            if !acc.is_empty() {
                acc.push(' ');
            }
            acc.push_str(&text);
            if acc.len() >= 160 {
                break;
            }
        }
        from = end;
    }
    (!acc.is_empty()).then(|| cut_at_sentence(&acc, MAX_LEN))
}

/// Keeps whole sentences up to `max` characters (at least the first sentence, cut hard
/// with ".." if even that is too long).
pub fn cut_at_sentence(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut best = None;
    for (i, _) in text.match_indices(". ") {
        if i < max {
            best = Some(i + 1);
        }
    }
    match best {
        Some(i) => text[..i].to_string(),
        None => {
            let mut s: String = text.chars().take(max - 2).collect();
            s.push_str("..");
            s
        }
    }
}

/// Cache file: one line per console, `id<TAB>text`.
pub fn cache_path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("museum-wing").join("plaques.tsv")
}

pub fn read_cache(path: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Ok(text) = fs::read_to_string(path) {
        for line in text.lines() {
            if let Some((id, body)) = line.split_once('\t')
                && !body.trim().is_empty() && body.is_ascii() {
                    out.insert(id.to_string(), body.trim().to_string());
                }
        }
    }
    out
}

pub fn write_cache(path: &Path, entries: &BTreeMap<String, String>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let body: String = entries.iter().map(|(k, v)| format!("{k}\t{}\n", v.replace(['\t', '\n'], " "))).collect();
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, body)?;
    fs::rename(&tmp, path)
}

/// Finds an English Wikipedia ZIM under a library folder (largest wins).
pub fn find_wikipedia_zim(root: &Path) -> Option<PathBuf> {
    let mut best: Option<(u64, PathBuf)> = None;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(p);
            } else if ft.is_file() {
                let name = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                if name.starts_with("wikipedia_en_") && name.ends_with(".zim") {
                    let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                    if best.as_ref().is_none_or(|(s, _)| size > *s) {
                        best = Some((size, p));
                    }
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

/// Pulls every console's lead paragraph from the ZIM. Returns (found, missing ids).
pub fn extract(zim_path: &Path) -> Result<(BTreeMap<String, String>, Vec<String>), String> {
    let zim = library_zim::Zim::open(zim_path).map_err(|e| format!("could not open {}: {e}", zim_path.display()))?;
    let mut found = BTreeMap::new();
    let mut missing = Vec::new();
    for c in CONSOLES {
        let text = (|| {
            let entry = zim.content_by_path(c.wiki).ok()??;
            let entry = zim.resolve(&entry).ok()?;
            let bytes = zim.read(&entry).ok()?;
            lead_paragraph(&String::from_utf8_lossy(&bytes))
        })();
        match text {
            Some(t) => {
                found.insert(c.id.to_string(), t);
            }
            None => missing.push(c.id.to_string()),
        }
    }
    Ok((found, missing))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r##"<html><body><p class="mw-empty-elt"></p>
<p>Short.</p>
<p>The <b>Game Boy</b> is a handheld game console developed by <a href="Nintendo">Nintendo</a>, launched in the Japanese home market on April 21, 1989.<sup id="cite_ref-1"><a href="#cite_note-1">[1]</a></sup> It was designed by the same team that developed the Game &amp; Watch series.&#91;2&#93; It sold well.</p></body></html>"##;

    #[test]
    fn takes_the_first_real_paragraph_without_reference_marks() {
        let t = lead_paragraph(PAGE).unwrap();
        assert!(t.starts_with("The Game Boy is a handheld"), "{t}");
        assert!(!t.contains("[1]"), "{t}");
        assert!(t.contains("Game & Watch"), "{t}");
        assert!(t.is_ascii());
        assert!(t.len() <= MAX_LEN);
    }

    #[test]
    fn no_paragraph_means_none() {
        assert_eq!(lead_paragraph("<p>tiny</p><div>no</div>"), None);
        assert_eq!(lead_paragraph(""), None);
        assert_eq!(lead_paragraph("<pre>not a paragraph at all, even though it is fairly long text here ok</pre>"), None);
    }

    #[test]
    fn sentence_cutting() {
        let s = "One two three. Four five six. Seven eight nine.";
        assert_eq!(cut_at_sentence(s, 30), "One two three. Four five six.");
        assert_eq!(cut_at_sentence(s, 100), s);
        let hard = cut_at_sentence(&"x".repeat(300), 20);
        assert_eq!(hard.len(), 20);
        assert!(hard.ends_with(".."));
    }

    #[test]
    fn entities() {
        // A ';' search must not cut a multi-byte character in half.
        assert_eq!(decode_entities("&amp;amp;任天堂"), "&amp;任天堂");
        assert_eq!(decode_entities("&任天堂任天堂"), "&任天堂任天堂");
        assert_eq!(decode_entities("a &amp; b &#39;c&#39; &#x41; &bogus; &"), "a & b 'c' A &bogus; &");
    }

    #[test]
    fn cache_round_trip_ignores_bad_lines() {
        let p = std::env::temp_dir().join(format!("museum-plaques-{}.tsv", std::process::id()));
        let mut m = BTreeMap::new();
        m.insert("gb".to_string(), "Hello\tthere".to_string());
        write_cache(&p, &m).unwrap();
        fs::write(&p, format!("{}junk line\nnds\t\n", fs::read_to_string(&p).unwrap())).unwrap();
        let back = read_cache(&p);
        assert_eq!(back.len(), 1);
        assert_eq!(back["gb"], "Hello there");
        let _ = fs::remove_file(&p);
    }
}
