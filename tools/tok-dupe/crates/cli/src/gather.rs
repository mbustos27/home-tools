//! Collects every clue for one lookup: the pasted text and the text read from screenshots.
//! Shared by the command line and the window. Nothing here uses the network.
//!
//! TikTok's oEmbed endpoint used to return a post's caption and cover image. A live check on
//! December 16, 2026 showed it now returns only the embed player (no title, author or
//! thumbnail), so tok-dupe no longer asks TikTok anything: the caption comes from what is pasted.

use std::path::{Path, PathBuf};
use tok_core::{craft, Craft, Extra, Input};

/// Where tok-dupe keeps the user's word lists: `TOK_DUPE_HOME`, or `.tok-dupe` in the user's
/// home folder.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("TOK_DUPE_HOME").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    home.join(".tok-dupe")
}

/// The user's added words, or the built-in lists alone. A broken file is reported, not ignored.
pub fn load_extra(dir: &Path) -> (Extra, Option<String>) {
    match std::fs::read_to_string(dir.join("words.json")) {
        Ok(s) => match Extra::parse(&s) {
            Ok(e) => (e, None),
            Err(e) => (Extra::default(), Some(e)),
        },
        Err(_) => (Extra::default(), None),
    }
}

pub struct Gathered {
    pub craft: Craft,
    /// What was read and what could not be, in plain sentences.
    pub notes: Vec<String>,
}

pub fn gather(pasted: &str, images: &[PathBuf], mut screen: Vec<String>, dir: &Path) -> Gathered {
    let mut notes = Vec::new();
    let (extra, words_err) = load_extra(dir);
    notes.extend(words_err);

    for img in images {
        match tok_ocr::read_text(img) {
            Ok(t) if !t.trim().is_empty() => {
                notes.push(format!("Text in {}: {}", file_name(img), one_line(&t)));
                screen.push(t);
            }
            Ok(_) => notes.push(format!("No text found in {}.", file_name(img))),
            Err(e) => notes.push(e.to_string()),
        }
    }
    let craft = craft(&Input { pasted: pasted.to_string(), caption: None, screen }, &extra);
    Gathered { craft, notes }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

fn one_line(t: &str) -> String {
    let s = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > 160 {
        format!("{}…", s.chars().take(160).collect::<String>())
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tok-dupe-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn bare_video_link_gives_no_search_and_no_request() {
        let d = temp("bare");
        let g = gather("https://www.tiktok.com/@a/video/7312345678901234567", &[], vec![], &d);
        assert!(g.craft.ladder.is_empty());
        assert!(g.notes.is_empty(), "{:?}", g.notes);
    }

    #[test]
    fn video_link_with_share_text_uses_the_words() {
        let d = temp("share");
        let g = gather("https://vm.tiktok.com/ZMabc/ led sunset lamp", &[], vec![], &d);
        assert!(g.notes.is_empty(), "{:?}", g.notes);
        assert_eq!(g.craft.ladder[0].query, "led sunset lamp");
    }

    #[test]
    fn broken_word_list_is_reported() {
        let d = temp("words");
        std::fs::write(d.join("words.json"), "{ not json").unwrap();
        let g = gather("lamp", &[], vec![], &d);
        assert!(g.notes[0].starts_with("words.json could not be read"), "{:?}", g.notes);
    }

    #[test]
    fn screenshot_text_is_read_and_used() {
        let d = temp("shot");
        let img = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ocr/tests/fixtures/packaging.png");
        let g = gather("", &[img], vec![], &d);
        assert!(g.notes[0].starts_with("Text in packaging.png:"), "{:?}", g.notes);
        assert!(g.craft.ladder[0].query.contains("portable blender"), "{:?}", g.craft.ladder);
    }
}
