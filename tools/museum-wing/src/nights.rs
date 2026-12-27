//! Nuestras Noches: what was actually played on game nights, from the Game Night app's
//! own play log (`state/sessions.json`), read-only. Failed starts are left out.

use std::fs;
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Night {
    pub title: String,
    /// "2026-10-22"
    pub date: String,
    pub minutes: u32,
}

fn str_field(obj: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let at = obj.find(&pat)? + pat.len();
    let rest = obj[at..].trim_start().strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'b' | 'f' => {}
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    let mut code = u32::from_str_radix(&hex, 16).ok()?;
                    // A surrogate pair is two \u escapes in a row.
                    if (0xD800..0xDC00).contains(&code) {
                        let mut look = chars.clone();
                        if look.next() == Some('\\') && look.next() == Some('u') {
                            let low: String = look.by_ref().take(4).collect();
                            if let Ok(lo) = u32::from_str_radix(&low, 16) {
                                code = 0x10000 + ((code - 0xD800) << 10) + (lo.saturating_sub(0xDC00));
                                chars = look;
                            }
                        }
                    }
                    out.push(char::from_u32(code).unwrap_or('?'));
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

fn raw_field<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\"");
    let at = obj.find(&pat)? + pat.len();
    let rest = obj[at..].trim_start().strip_prefix(':')?.trim_start();
    let end = rest.find([',', '}']).unwrap_or(rest.len());
    Some(rest[..end].trim())
}

/// Splits the `"sessions": [ {...}, {...} ]` array into object texts (no nested objects
/// matter for the fields read here; `ratings` is skipped by depth counting).
fn session_objects(text: &str) -> Vec<&str> {
    let Some(start) = text.find("\"sessions\"").and_then(|i| text[i..].find('[').map(|j| i + j + 1)) else { return Vec::new() };
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let (mut depth, mut obj_start, mut in_str, mut esc) = (0i32, 0usize, false, false);
    for (i, &b) in bytes.iter().enumerate().skip(start) {
        if in_str {
            match (esc, b) {
                (true, _) => esc = false,
                (false, b'\\') => esc = true,
                (false, b'"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => {
                if depth == 0 {
                    obj_start = i;
                }
                depth += 1;
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    out.push(&text[obj_start..=i]);
                }
            }
            b']' if depth == 0 => break,
            _ => {}
        }
    }
    out
}

pub fn parse(text: &str) -> Vec<Night> {
    let mut nights: Vec<Night> = session_objects(text)
        .into_iter()
        .filter(|o| raw_field(o, "failed") != Some("true"))
        .filter_map(|o| {
            let title = crate::catalog::fold_ascii(&str_field(o, "title")?);
            let start = str_field(o, "start")?;
            let minutes = raw_field(o, "minutes").and_then(|m| m.parse().ok()).unwrap_or(0);
            Some(Night { title, date: start.get(0..10)?.to_string(), minutes })
        })
        .collect();
    nights.sort_by(|a, b| b.date.cmp(&a.date));
    nights
}

pub fn load(sessions_file: &Path) -> Vec<Night> {
    fs::read_to_string(sessions_file).map(|t| parse(&t)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: &str = r#"{"v": 1, "sessions": [
 {"id": "a", "title": "Pokken Tournament DX", "start": "2026-10-22T13:49:22", "minutes": 1, "failed": true, "ratings": {}},
 {"id": "b", "title": "Left 4 Dead 2", "start": "2026-10-22T20:23:48", "minutes": 95, "failed": false, "ratings": {"you": "great"}},
 {"id": "c", "title": "It Takes \"Two\"", "start": "2026-10-30T21:00:00", "minutes": 120, "failed": false, "ratings": {}}
], "resetAt": null}"#;

    #[test]
    fn real_nights_newest_first_without_failed_starts() {
        let n = parse(S);
        assert_eq!(n.len(), 2);
        assert_eq!(n[0], Night { title: "It Takes \"Two\"".into(), date: "2026-10-30".into(), minutes: 120 });
        assert_eq!(n[1].title, "Left 4 Dead 2");
    }

    #[test]
    fn json_escapes_are_decoded() {
        let n = parse(r#"{"sessions": [{"title": "Pok\u00e9mon\nGo \"X\"", "start": "2026-11-01T20:00:00", "minutes": 5}]}"#);
        assert_eq!(n[0].title, "Pokemon\nGo \"X\"");
    }

    #[test]
    fn junk_gives_nothing() {
        assert!(parse("not json").is_empty());
        assert!(parse(r#"{"sessions": [{"title": 5}]}"#).is_empty());
        assert!(load(Path::new("Z:/none.json")).is_empty());
    }
}
