//! One model for every room in the museum. A wing has a centerpiece on its ofrenda, a
//! plaque, and items hung in frames; an item can be a game, a book, a machine part or a
//! night you played. The drawing and the cards only ever see this model.

use crate::catalog::{self, Game};
use crate::consoles::{Console, Shape};
use crate::library::{self, Access, Book, Library};
use crate::machines::{Part, PartKind};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Centerpiece {
    Console(Shape),
    Bookcase,
    Machine,
    Couch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WingKind {
    Games,
    Library,
    Machines,
}

#[derive(Clone, Debug)]
pub enum Item {
    Game(Game),
    Book(Book),
    Part(Part),
}

/// What a stand-in picture should look like when there is no scraped art.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StandIn {
    Disc,
    Cart,
    Plain,
    Book,
    Part(PartKind),
    Polaroid,
}

impl Item {
    pub fn title(&self) -> &str {
        match self {
            Item::Game(g) => &g.name,
            Item::Book(b) => &b.name,
            Item::Part(p) => &p.name,
        }
    }

    /// Short text for the name tag ("1999", "52.7 GB", "2026-10-22").
    pub fn tag(&self) -> String {
        match self {
            Item::Game(g) => g.year.map(|y| y.to_string()).unwrap_or_default(),
            Item::Book(b) => library::human_size(b.bytes),
            Item::Part(p) => p.label.clone(),
        }
    }

    /// A few letters for a small stand-in cover, when initials would be ambiguous.
    pub fn short(&self) -> Option<String> {
        match self {
            Item::Book(b) => Some(b.short()),
            _ => None,
        }
    }

    pub fn art(&self) -> Option<&PathBuf> {
        match self {
            Item::Game(g) => g.art.as_ref(),
            _ => None,
        }
    }

    pub fn stand_in(&self) -> StandIn {
        match self {
            Item::Game(g) => match g.system.as_str() {
                "psx" | "ps2" | "ps3" => StandIn::Disc,
                "gb" | "gbc" | "gba" | "nds" | "n3ds" | "3ds" | "switch" => StandIn::Cart,
                _ => StandIn::Plain,
            },
            Item::Book(_) => StandIn::Book,
            Item::Part(p) => StandIn::Part(p.kind),
        }
    }

    /// Fact lines for the card, most important first.
    pub fn facts(&self) -> Vec<String> {
        match self {
            Item::Game(g) => {
                let mut out = Vec::new();
                let mut first = Vec::new();
                if let Some(y) = g.year {
                    first.push(y.to_string());
                }
                if !g.developer.is_empty() {
                    first.push(g.developer.clone());
                }
                if !first.is_empty() {
                    out.push(first.join(", "));
                }
                let mut second = Vec::new();
                if !g.genre.is_empty() {
                    second.push(g.genre.clone());
                }
                if !g.players.is_empty() {
                    second.push(if g.players == "1" { "1 player".into() } else { format!("{} players", g.players) });
                }
                if !second.is_empty() {
                    out.push(second.join(", "));
                }
                let mut played = Vec::new();
                if g.favorite {
                    played.push("Favourite".to_string());
                }
                match (g.playcount, &g.lastplayed) {
                    (0, None) => {}
                    (n, Some(d)) if n > 0 => played.push(format!("played {n} {}, last {d}", if n == 1 { "time" } else { "times" })),
                    (_, Some(d)) => played.push(format!("last played {d}")),
                    (n, None) => played.push(format!("played {n} {}", if n == 1 { "time" } else { "times" })),
                }
                if !played.is_empty() {
                    let mut line = played.join(", ");
                    line[..1].make_ascii_uppercase();
                    out.push(line);
                }
                out
            }
            Item::Book(b) => {
                let mut out = vec![library::human_size(b.bytes)];
                if let Some(e) = b.edition() {
                    out[0].push_str(&format!(", edition {e}"));
                }
                out.push(b.rights.clone());
                out
            }
            Item::Part(p) => p.facts.clone(),
        }
    }

    /// Where it lives, in a few words.
    pub fn place(&self) -> String {
        match self {
            Item::Game(g) => match (g.on_pc, g.on_handheld) {
                (true, true) => "On this PC and on the handheld".into(),
                (true, false) => "On this PC".into(),
                (false, true) => match &g.handheld_file {
                    Some(f) => format!("On the handheld: {f}"),
                    None => "On the handheld".into(),
                },
                _ => String::new(),
            },
            Item::Book(_) => "In the offline library".into(),
            Item::Part(p) if p.fallen => "Retired. Never plug it in again.".into(),
            Item::Part(_) => String::new(),
        }
    }

    pub fn body(&self) -> String {
        match self {
            Item::Game(g) => g.desc.clone(),
            Item::Book(b) => {
                let mut s = String::new();
                if !b.note.is_empty() {
                    s.push_str(&b.note);
                }
                // Where it came from, as the site's name rather than the full address.
                let host = b.source.split("://").nth(1).unwrap_or(&b.source).split('/').next().unwrap_or_default();
                if !host.is_empty() {
                    s.push_str(&format!("\n\nFrom {host}"));
                }
                s
            }
            Item::Part(_) => String::new(),
        }
    }

    /// What "Read about it" should look up in Wikipedia.
    pub fn topic(&self) -> Option<String> {
        match self {
            Item::Game(g) => Some(g.name.clone()),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Wing {
    pub kind: WingKind,
    pub id: String,
    pub name: String,
    pub maker: String,
    /// "1989", "Today", "Offline"
    pub year_label: String,
    pub wall: [u8; 3],
    pub centerpiece: Centerpiece,
    pub plaque: String,
    pub plaque_source: String,
    /// Wikipedia article for the wing's subject.
    pub wiki: Option<String>,
    pub items: Vec<Item>,
    /// A line shown when the wing has nothing to hang (a locked library).
    pub empty_note: Option<String>,
    /// How many items at the start are the front row (favourites, then recently played).
    pub front: usize,
}

/// Favourites first, then games played lately (newest first), then the rest A to Z.
/// Returns the order and how many make the front row.
pub fn front_order(games: Vec<Game>) -> (Vec<Game>, usize) {
    let (mut front, rest): (Vec<Game>, Vec<Game>) = games.into_iter().partition(|g| g.favorite || g.lastplayed.is_some());
    front.sort_by(|a, b| b.favorite.cmp(&a.favorite).then(b.lastplayed.cmp(&a.lastplayed)).then(a.name.cmp(&b.name)));
    let n = front.len();
    front.extend(rest);
    (front, n)
}

pub fn game_wing(c: &'static Console, w: catalog::Wing) -> Wing {
    let (games, front) = front_order(w.games);
    Wing {
        kind: WingKind::Games,
        id: c.id.to_string(),
        name: c.name.to_string(),
        maker: c.maker.to_string(),
        year_label: if c.year >= 2026 { "Today".into() } else { c.year.to_string() },
        wall: c.wall,
        centerpiece: Centerpiece::Console(c.shape),
        plaque: w.plaque,
        plaque_source: w.plaque_source,
        wiki: Some(c.wiki.to_string()),
        items: games.into_iter().map(Item::Game).collect(),
        empty_note: None,
        front,
    }
}

pub fn library_wing(lib: &Library) -> Wing {
    let (plaque, empty_note) = match lib.access {
        Access::Open => ("The offline library: Wikipedia and its sister wikis, guides and texts, kept on the cold drive in case the internet ever goes dark. Every book here can be read right in the museum.".to_string(), None),
        Access::Locked => ("The offline library. The shelves are shown from the last visit; its folder cannot be read now, so the books stay closed until its drive is connected and unlocked.".to_string(), None),
        Access::Unknown => ("The offline library. Its folder cannot be read, and the museum has not seen it yet.".to_string(), Some("Connect or unlock its drive and come back.".to_string())),
    };
    let total: u64 = lib.books.iter().map(|b| b.bytes).sum();
    Wing {
        kind: WingKind::Library,
        id: "library".into(),
        name: "La Biblioteca".into(),
        maker: format!("{} books", lib.books.len()),
        year_label: if lib.books.is_empty() { "Offline".into() } else { library::human_size(total) },
        wall: [70, 46, 30],
        centerpiece: Centerpiece::Bookcase,
        plaque,
        plaque_source: if lib.access == Access::Open { "Read from the library folder".into() } else { "Saved listing".into() },
        wiki: Some("Kiwix".into()),
        items: lib.books.iter().cloned().map(Item::Book).collect(),
        empty_note,
        front: 0,
    }
}

pub fn machines_wing(parts: Vec<Part>, health: String) -> Option<Wing> {
    if parts.is_empty() {
        return None;
    }
    let plaque = format!("The PC that runs the museum and every drive it knows. {health}");
    Some(Wing {
        kind: WingKind::Machines,
        id: "machines".into(),
        name: "The Machine Room".into(),
        maker: "This PC".into(),
        year_label: "Now".into(),
        wall: [44, 52, 62],
        centerpiece: Centerpiece::Machine,
        plaque,
        plaque_source: "the drive inventory and Windows".into(),
        wiki: Some("Personal_computer".into()),
        items: parts.into_iter().map(Item::Part).collect(),
        empty_note: None,
        front: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(name: &str) -> Game {
        Game { name: name.into(), year: Some(2001), developer: "Dev".into(), genre: "Platform".into(), players: "1".into(), system: "gba".into(), art: Some(PathBuf::from("a.png")), on_handheld: true, ..Default::default() }
    }

    #[test]
    fn favourites_and_recent_games_make_the_front_row() {
        let mk = |n: &str, fav: bool, last: Option<&str>| Game { name: n.into(), favorite: fav, lastplayed: last.map(String::from), ..Default::default() };
        let (order, front) = front_order(vec![mk("Zelda", false, None), mk("Celeste", false, Some("2026-10-20")), mk("Hades", true, None), mk("Bayonetta", false, Some("2026-11-01")), mk("Animal", false, None)]);
        let names: Vec<&str> = order.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Hades", "Bayonetta", "Celeste", "Zelda", "Animal"], "rest keeps its given (A-Z) order");
        assert_eq!(front, 3);
    }

    #[test]
    fn game_cards_tell_the_play_history_and_where_it_is() {
        let g = Game { name: "X".into(), on_handheld: true, handheld_file: Some("gba/X (USA).gba".into()), playcount: 2, lastplayed: Some("2026-10-20".into()), favorite: true, ..Default::default() };
        let it = Item::Game(g);
        assert!(it.facts().contains(&"Favourite, played 2 times, last 2026-10-20".to_string()));
        assert_eq!(it.place(), "On the handheld: gba/X (USA).gba");
    }

    #[test]
    fn empty_sources_give_no_wing() {
        assert!(machines_wing(vec![], String::new()).is_none());
    }

    #[test]
    fn game_facts_read_naturally() {
        assert_eq!(Item::Game(game("X")).facts(), vec!["2001, Dev", "Platform, 1 player"]);
        assert_eq!(Item::Game(game("X")).place(), "On the handheld");
    }

    #[test]
    fn locked_library_explains_itself() {
        let lib = Library { root: PathBuf::from("C:\\library"), access: Access::Unknown, books: vec![] };
        let w = library_wing(&lib);
        assert!(w.items.is_empty());
        assert!(w.empty_note.is_some());
    }
}
