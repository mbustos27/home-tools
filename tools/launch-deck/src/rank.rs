//! Which rows match what was typed, best first.

use crate::items::{Item, Kind};
use std::collections::HashMap;

/// How often and how recently each row was opened: id -> (times, last day opened).
pub type Used = HashMap<String, (u32, u64)>;

/// Points for one typed word against one name. None: no match.
fn word_score(word: &str, name: &str) -> Option<i32> {
    if name == word {
        return Some(100);
    }
    if name.starts_with(word) {
        return Some(80);
    }
    let parts: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty()).collect();
    if parts.iter().any(|p| p.starts_with(word)) {
        return Some(65);
    }
    let initials: String = parts.iter().filter_map(|p| p.chars().next()).collect();
    if word.chars().count() > 1 && initials.starts_with(word) {
        return Some(60);
    }
    if name.contains(word) {
        return Some(40);
    }
    // Letters in order with few gaps: "vscode" finds "visual studio code", "stadew" finds "stardew valley".
    if word.chars().count() < 3 {
        return None;
    }
    let (mut gaps, mut started, mut it) = (0, false, name.chars());
    for w in word.chars() {
        loop {
            match it.next() {
                Some(c) if c == w => break,
                Some(_) if started => gaps += 1,
                Some(_) => {}
                None => return None,
            }
        }
        started = true;
    }
    let first_letter = parts.iter().any(|p| p.starts_with(word.chars().next().unwrap()));
    (first_letter && gaps <= 14).then_some(25 - gaps)
}

fn plain(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| !matches!(c, '®' | '™' | '\'' | '’')).collect()
}

fn habit(used: &Used, id: &str, today: u64) -> i32 {
    match used.get(id) {
        Some((n, day)) => {
            let age = today.saturating_sub(*day);
            let fresh = if age <= 2 {
                12
            } else if age <= 14 {
                6
            } else {
                0
            };
            fresh + (*n).min(10) as i32
        }
        None => 0,
    }
}

/// The rows for `query`, as positions in `items`. Nothing typed: recently opened first, then the tools.
pub fn search(items: &[Item], query: &str, used: &Used, today: u64, limit: usize) -> Vec<usize> {
    let words: Vec<String> = plain(query).split_whitespace().map(String::from).collect();
    let mut hits: Vec<(i32, usize)> = vec![];
    for (i, it) in items.iter().enumerate() {
        let habit = habit(used, &it.id, today);
        if words.is_empty() {
            if habit > 0 || it.kind == Kind::Tool {
                hits.push((habit, i));
            }
            continue;
        }
        let (name, extra) = (plain(&it.name), plain(&it.words));
        let mut total = 0;
        let all = words.iter().all(|w| {
            let more = extra
                .split_whitespace()
                .filter_map(|e| {
                    if e == w {
                        Some(70)
                    } else {
                        e.starts_with(w.as_str()).then_some(45)
                    }
                })
                .max();
            let best = word_score(w, &name).max(more);
            total += best.unwrap_or(0);
            best.is_some()
        });
        if all {
            let kind = match it.kind {
                Kind::Tool => 8,
                Kind::App | Kind::Game => 4,
                Kind::Folder | Kind::Command => 0,
            };
            hits.push((total / words.len() as i32 + habit + kind, i));
        }
    }
    hits.sort_by(|a, b| {
        b.0.cmp(&a.0).then_with(|| {
            if words.is_empty() {
                a.1.cmp(&b.1)
            } else {
                items[a.1].name.len().cmp(&items[b.1].name.len())
            }
        })
    });
    hits.into_iter().take(limit).map(|(_, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::Target;

    fn deck() -> Vec<Item> {
        let mk = |kind, name: &str, words: &str| Item::new(kind, name, "", words, Target::Open(name.into()));
        vec![
            mk(Kind::Tool, "Budget", "money spending peek"),
            mk(Kind::Tool, "Drives", "jbod disk"),
            mk(Kind::App, "Visual Studio Code", ""),
            mk(Kind::App, "Visual Studio", ""),
            mk(Kind::Game, "Stardew Valley", ""),
            mk(Kind::Game, "LEGO® Star Wars™ The Skywalker Saga", ""),
            mk(Kind::Folder, "budget-peek", ""),
        ]
    }
    fn names(q: &str, used: &Used) -> Vec<String> {
        let d = deck();
        search(&d, q, used, 100, 9).into_iter().map(|i| d[i].name.clone()).collect()
    }

    #[test]
    fn typed_words_find_the_expected_row_first() {
        let none = Used::new();
        for (q, want) in [
            ("bud", "Budget"),
            ("money", "Budget"),
            ("disk", "Drives"),
            ("vsc", "Visual Studio Code"),
            ("code visual", "Visual Studio Code"),
            ("visual studio", "Visual Studio"),
            ("stadew", "Stardew Valley"),
            ("lego star", "LEGO® Star Wars™ The Skywalker Saga"),
        ] {
            assert_eq!(names(q, &none).first().map(String::as_str), Some(want), "{q}");
        }
        assert!(names("zzqx", &none).is_empty());
    }

    #[test]
    fn nothing_typed_shows_recent_then_tools() {
        let used = Used::from([("game:stardew valley".to_string(), (1, 100))]);
        assert_eq!(names("", &used), ["Stardew Valley", "Budget", "Drives"]);
        assert_eq!(names("   ", &Used::new()), ["Budget", "Drives"]);
    }

    #[test]
    fn habit_breaks_a_tie_but_not_a_better_match() {
        let used = Used::from([("app:visual studio code".to_string(), (9, 100))]);
        assert_eq!(names("visual", &used)[0], "Visual Studio Code");
        assert_eq!(names("budget", &used)[0], "Budget");
    }
}
