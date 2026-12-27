//! The Tonight board in the lobby: whose pick it is, what is in progress, what is up next
//! on the Handheld, and what got played lately. Read-only from Game Night's own files
//! (`state\state.json`, `state\config.json`) and the play history already in the museum,
//! plus the museum's own "up next on the handheld" list (`%APPDATA%\museum-wing\handheld-up-next.txt`,
//! the one file this feature writes).

use crate::catalog::{fold_ascii, merge_key};
use crate::exhibits::{Item, Wing};
use crate::nights::Night;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    InProgress,
    UpNextHandheld,
    Recent,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub kind: Kind,
    pub title: String,
    /// A short line under the title ("2026-10-22", the progress note).
    pub note: String,
    /// Where the game hangs in the museum, when it does.
    pub target: Option<(usize, usize)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tonight {
    /// "Ray picks tonight", from Game Night's turn and names.
    pub picker: Option<String>,
    pub entries: Vec<Entry>,
}

fn find(wings: &[Wing], title: &str) -> Option<(usize, usize)> {
    find_on(wings, None, title)
}

/// The game with this title, on the given system when one is named.
fn find_on(wings: &[Wing], system: Option<&str>, title: &str) -> Option<(usize, usize)> {
    let key = merge_key(title);
    wings.iter().enumerate().find_map(|(wi, w)| {
        w.items
            .iter()
            .position(|i| matches!(i, Item::Game(g) if merge_key(&g.name) == key && system.is_none_or(|s| s.is_empty() || g.system.eq_ignore_ascii_case(s))))
            .map(|ii| (wi, ii))
    })
}

/// One game on the "up next on the handheld" list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpNext {
    pub system: String,
    pub title: String,
}

/// Whose turn it is, in Game Night's words ("you"/"them") with the names from its config.
pub fn picker(state_json: &str, config_json: &str) -> Option<String> {
    let state: serde_json::Value = serde_json::from_str(state_json).ok()?;
    let turn = state.get("turn")?.as_str()?;
    let config: serde_json::Value = serde_json::from_str(config_json).unwrap_or(serde_json::Value::Null);
    let name = config.get("names").and_then(|n| n.get(turn)).and_then(|n| n.as_str()).map(fold_ascii).filter(|n| !n.trim().is_empty());
    Some(match name {
        Some(n) => format!("{} picks tonight", n.trim()),
        None => format!("Next pick: {turn}"),
    })
}

/// Games Game Night marks as ongoing, with their notes.
pub fn in_progress(state_json: &str) -> Vec<(String, String)> {
    let Ok(state) = serde_json::from_str::<serde_json::Value>(state_json) else { return Vec::new() };
    let Some(map) = state.get("progress").and_then(|p| p.as_object()) else { return Vec::new() };
    let mut out: Vec<(String, String)> = map
        .iter()
        .filter(|(_, v)| v.get("ongoing").and_then(|o| o.as_bool()).unwrap_or(false))
        .map(|(t, v)| (fold_ascii(t), fold_ascii(v.get("note").and_then(|n| n.as_str()).unwrap_or(""))))
        .collect();
    out.sort();
    out
}

/// Builds the board. `recent_max` games from the play logs (Game Night nights and ES-DE's
/// last-played dates together, newest first, each game once).
pub fn build(state_json: &str, config_json: &str, nights: &[Night], wings: &[Wing], up_next: &[UpNext], recent_max: usize) -> Tonight {
    let mut entries = Vec::new();
    for (title, note) in in_progress(state_json) {
        let target = find(wings, &title);
        entries.push(Entry { kind: Kind::InProgress, note: if note.is_empty() { "In progress".into() } else { note }, title, target });
    }
    for u in up_next {
        let target = find_on(wings, Some(&u.system), &u.title);
        entries.push(Entry { kind: Kind::UpNextHandheld, title: u.title.clone(), note: "Up next on the handheld".into(), target });
    }
    let mut played: Vec<(String, String)> = nights.iter().map(|n| (n.date.clone(), n.title.clone())).collect();
    for w in wings {
        for i in &w.items {
            if let Item::Game(g) = i
                && let Some(d) = &g.lastplayed
            {
                played.push((d.clone(), g.name.clone()));
            }
        }
    }
    played.sort_by(|a, b| b.0.cmp(&a.0));
    let mut seen: Vec<String> = entries.iter().map(|e| merge_key(&e.title)).collect();
    for (date, title) in played {
        if entries.iter().filter(|e| e.kind == Kind::Recent).count() >= recent_max {
            break;
        }
        let key = merge_key(&title);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let target = find(wings, &title);
        entries.push(Entry { kind: Kind::Recent, title, note: format!("Played {date}"), target });
    }
    Tonight { picker: picker(state_json, config_json), entries }
}

// ------------------------------------------------------------------ up next on the handheld

pub fn up_next_path() -> PathBuf {
    crate::plaques::cache_path().with_file_name("handheld-up-next.txt")
}

/// One line per game: `system<TAB>title` (a line with no tab is a title on any system).
pub fn parse_up_next(text: &str) -> Vec<UpNext> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| match l.split_once('\t') {
            Some((s, t)) => UpNext { system: s.trim().to_string(), title: t.trim().to_string() },
            None => UpNext { system: String::new(), title: l.to_string() },
        })
        .collect()
}

/// The list as saved; a missing file is an empty list, an unreadable one is an error.
fn read_up_next(path: &Path) -> std::io::Result<Vec<UpNext>> {
    match fs::read_to_string(path) {
        Ok(t) => Ok(parse_up_next(&t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// For showing the board: whatever can be read.
pub fn load_up_next(path: &Path) -> Vec<UpNext> {
    read_up_next(path).unwrap_or_default()
}

/// Control characters (a line break inside a title) would split a line in two.
fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_string()
}

/// Adds or removes a game. Returns whether it is on the list afterwards. If the list can't
/// be read (locked by another program), nothing is written, so it can never be wiped.
pub fn toggle_up_next(path: &Path, system: &str, title: &str) -> std::io::Result<bool> {
    let mut list = read_up_next(path)?;
    let (system, title) = (clean(system), clean(title));
    let key = merge_key(&title);
    let same = |u: &UpNext| merge_key(&u.title) == key && (u.system.is_empty() || u.system.eq_ignore_ascii_case(&system));
    let on = if let Some(i) = list.iter().position(same) {
        list.remove(i);
        false
    } else {
        list.push(UpNext { system, title });
        true
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&tmp, list.iter().map(|u| format!("{}\t{}\n", u.system, u.title)).collect::<String>())?;
    fs::rename(&tmp, path)?;
    Ok(on)
}

/// Whether a game is on the list.
pub fn is_up_next(list: &[UpNext], system: &str, title: &str) -> bool {
    let key = merge_key(title);
    list.iter().any(|u| merge_key(&u.title) == key && (u.system.is_empty() || u.system.eq_ignore_ascii_case(system)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Game;
    use crate::exhibits::{Centerpiece, WingKind};
    use crate::consoles::Shape;

    fn wing(games: &[(&str, Option<&str>)]) -> Wing {
        Wing {
            kind: WingKind::Games,
            id: "switch".into(),
            name: "Switch".into(),
            maker: "N".into(),
            year_label: "2017".into(),
            wall: [0, 0, 0],
            centerpiece: Centerpiece::Console(Shape::Switch),
            plaque: String::new(),
            plaque_source: String::new(),
            wiki: None,
            items: games.iter().map(|(n, d)| Item::Game(Game { name: (*n).into(), lastplayed: d.map(String::from), ..Default::default() })).collect(),
            empty_note: None,
            front: 0,
        }
    }

    const STATE: &str = r#"{"v": 2, "turn": "them", "progress": {"Hades": {"note": "Second run", "ongoing": true}, "Old": {"note": "", "ongoing": false}}}"#;
    const CONFIG: &str = r#"{"names": {"you": "Moy", "them": "Ray"}}"#;

    #[test]
    fn whose_pick_it_is() {
        assert_eq!(picker(STATE, CONFIG).as_deref(), Some("Ray picks tonight"));
        assert_eq!(picker(STATE, "{}").as_deref(), Some("Next pick: them"));
        assert_eq!(picker("not json", CONFIG), None);
    }

    #[test]
    fn the_board_puts_progress_and_handheld_first_then_recent_once_each() {
        let w = vec![wing(&[("Hades", Some("2026-10-30")), ("Celeste", Some("2026-11-01")), ("Kirby", None)])];
        let nights = vec![Night { title: "Celeste".into(), date: "2026-10-22".into(), minutes: 90 }, Night { title: "Left 4 Dead 2".into(), date: "2026-10-25".into(), minutes: 60 }];
        let t = build(STATE, CONFIG, &nights, &w, &[UpNext { system: String::new(), title: "Kirby".into() }], 5);
        let titles: Vec<(&str, Kind)> = t.entries.iter().map(|e| (e.title.as_str(), e.kind)).collect();
        assert_eq!(titles, [("Hades", Kind::InProgress), ("Kirby", Kind::UpNextHandheld), ("Celeste", Kind::Recent), ("Left 4 Dead 2", Kind::Recent)]);
        assert_eq!(t.entries[0].note, "Second run");
        assert_eq!(t.entries[2].note, "Played 2026-11-01", "newest date wins");
        assert_eq!(t.entries[2].target, Some((0, 1)));
        assert_eq!(t.entries[3].target, None, "not in the museum");
        assert_eq!(build(STATE, CONFIG, &nights, &w, &[], 1).entries.iter().filter(|e| e.kind == Kind::Recent).count(), 1);
    }

    #[test]
    fn up_next_list_toggles_and_survives_reload() {
        let dir = std::env::temp_dir().join(format!("museum-upnext-{}", std::process::id()));
        let p = dir.join("handheld-up-next.txt");
        let _ = fs::remove_dir_all(&dir);
        assert!(toggle_up_next(&p, "gba", "Pokemon Emerald").unwrap());
        assert!(toggle_up_next(&p, "gb", "Tetris").unwrap());
        assert!(toggle_up_next(&p, "nes", "Tetris").unwrap(), "same name on another system is its own entry");
        let list = load_up_next(&p);
        assert_eq!(list.len(), 3);
        assert!(is_up_next(&list, "gb", "Tetris") && is_up_next(&list, "nes", "tetris"));
        assert!(!toggle_up_next(&p, "gba", "pokemon emerald").unwrap(), "same game, any spelling, toggles off");
        assert!(!toggle_up_next(&p, "gb", "Tetris").unwrap());
        assert!(is_up_next(&load_up_next(&p), "nes", "Tetris"), "the other Tetris stays");
        // A title with a line break stays one entry.
        assert!(toggle_up_next(&p, "gba", "Two\nLines").unwrap());
        assert!(load_up_next(&p).iter().any(|u| u.title == "Two Lines"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_list_is_never_overwritten() {
        // A directory where the file should be: reading fails, so toggling must refuse.
        let dir = std::env::temp_dir().join(format!("museum-upnext-bad-{}", std::process::id()));
        let p = dir.join("handheld-up-next.txt");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&p).unwrap();
        assert!(toggle_up_next(&p, "gba", "X").is_err());
        assert!(p.is_dir(), "nothing replaced it");
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(parse_up_next("Old Title\ngba\tNew Title\n"), vec![UpNext { system: String::new(), title: "Old Title".into() }, UpNext { system: "gba".into(), title: "New Title".into() }]);
    }
}
