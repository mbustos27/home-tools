//! Names for Steam folders: a download's game name and progress from its appmanifest, and
//! Wallpaper Engine wallpaper titles from each project.json. Reads small text files only.

use crate::scan::Node;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct Download {
    pub name: String,
    pub downloaded: u64,
    pub to_download: u64,
}

/// The value of `"key"  "value"` lines in a Steam .acf/.vdf file (first match).
fn vdf_value(text: &str, key: &str) -> Option<String> {
    let want = format!("\"{key}\"");
    text.lines().find_map(|l| {
        let rest = l.trim().strip_prefix(&want)?.trim();
        Some(rest.strip_prefix('"')?.strip_suffix('"')?.to_string())
    })
}

pub fn parse_manifest(text: &str) -> Option<Download> {
    Some(Download {
        name: vdf_value(text, "name")?,
        downloaded: vdf_value(text, "BytesDownloaded").and_then(|v| v.parse().ok()).unwrap_or(0),
        to_download: vdf_value(text, "BytesToDownload").and_then(|v| v.parse().ok()).unwrap_or(0),
    })
}

/// For `<steamapps>\downloading\<appid>`, reads `<steamapps>\appmanifest_<appid>.acf`.
pub fn download(dir: &Path) -> Option<Download> {
    let id = dir.file_name()?.to_string_lossy().into_owned();
    let steamapps = dir.parent()?.parent()?;
    let text = std::fs::read_to_string(steamapps.join(format!("appmanifest_{id}.acf"))).ok()?;
    parse_manifest(&text)
}

/// `"title" : "..."` from a Wallpaper Engine project.json (no JSON library needed for one field).
pub fn parse_title(json: &str) -> Option<String> {
    let at = json.find("\"title\"")?;
    let rest = json[at + 7..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut esc = false;
    for c in rest.chars() {
        match (esc, c) {
            (true, 'n') => out.push(' '),
            (true, c) => out.push(c),
            (false, '\\') => {
                esc = true;
                continue;
            }
            (false, '"') => return Some(out.trim().to_string()),
            (false, c) => out.push(c),
        }
        esc = false;
    }
    None
}

/// The biggest wallpapers under the workshop folder: (title, bytes).
pub fn biggest_wallpapers(n: &Node, count: usize) -> Vec<(String, u64)> {
    n.children
        .iter()
        .take(count)
        .map(|c| {
            let title = std::fs::read_to_string(c.path.join("project.json"))
                .ok()
                .and_then(|j| parse_title(&j))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| format!("item {}", c.name));
            (title, c.total_bytes)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_fields() {
        let t = "\"AppState\"\n{\n\t\"appid\"\t\t\"381210\"\n\t\"name\"\t\t\"Some Game\"\n\t\"BytesToDownload\"\t\t\"6987506896\"\n\t\"BytesDownloaded\"\t\t\"3108344160\"\n}";
        assert_eq!(
            parse_manifest(t),
            Some(Download {
                name: "Some Game".into(),
                downloaded: 3_108_344_160,
                to_download: 6_987_506_896
            })
        );
        assert_eq!(parse_manifest("{}"), None);
    }

    #[test]
    fn wallpaper_titles() {
        assert_eq!(
            parse_title(r#"{"file":"x","title" : "Rain \"City\"","type":"video"}"#).as_deref(),
            Some("Rain \"City\"")
        );
        assert_eq!(parse_title(r#"{"file":"x"}"#), None);
    }
}
