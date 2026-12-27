//! Where item facts come from. Today that is a JSON file (written by hand or by the
//! price-scout agent from a public, signed-out listing). Marketplaces that offer an
//! official API can plug in here later; ones that forbid automated access stay
//! manual. See docs/ROADMAP.md.

use crate::model::Item;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ready,
    /// Has an official API; not built yet.
    Planned,
    /// Works, through its own command rather than `Source::load`.
    ViaCommand,
    /// No permitted automated access. Paste the listing's facts into an item file.
    ManualOnly,
}

pub trait Source {
    fn name(&self) -> &'static str;
    fn status(&self) -> Status;
    fn note(&self) -> &'static str;
    /// Turns this source's input into an item. Only `Ready` sources implement it.
    fn load(&self, _input: &str) -> Result<Item, String> {
        Err(format!("{} isn't available yet: {}", self.name(), self.note()))
    }
}

pub struct ItemFile;

impl Source for ItemFile {
    fn name(&self) -> &'static str {
        "item-file"
    }
    fn status(&self) -> Status {
        Status::Ready
    }
    fn note(&self) -> &'static str {
        "a JSON item file; see examples/items/"
    }
    fn load(&self, input: &str) -> Result<Item, String> {
        let text = std::fs::read_to_string(input).map_err(|e| format!("can't read {input}: {e}"))?;
        Item::from_json(text.trim_start_matches('\u{feff}'))
    }
}

/// A source that exists only as a status line, so `sources` can say what's planned
/// and what isn't allowed.
pub struct Listed {
    pub name: &'static str,
    pub status: Status,
    pub note: &'static str,
}

impl Source for Listed {
    fn name(&self) -> &'static str {
        self.name
    }
    fn status(&self) -> Status {
        self.status
    }
    fn note(&self) -> &'static str {
        self.note
    }
}

pub fn all() -> Vec<Box<dyn Source>> {
    vec![
        Box::new(ItemFile),
        Box::new(Listed {
            name: "ebay",
            status: Status::ViaCommand,
            note: "`ebay search` / `ebay item`: eBay's official Browse API with your developer keys (app token, no eBay sign-in); --near ZIP for local pickup",
        }),
        Box::new(Listed {
            name: "amazon",
            status: Status::ManualOnly,
            note: "Amazon's terms forbid automated scraping; price-scout reads the public page and writes the item file",
        }),
        Box::new(Listed {
            name: "facebook-marketplace",
            status: Status::ManualOnly,
            note: "no public API, listings need a login and Meta's terms forbid scraping; copy the listing's text and use `paste`",
        }),
        Box::new(Listed {
            name: "offerup",
            status: Status::ManualOnly,
            note: "no public API; its terms (section 7) forbid bots, scrapers and unapproved apps; copy the listing's text and use `paste`",
        }),
        Box::new(Listed {
            name: "mercari/poshmark/craigslist",
            status: Status::ManualOnly,
            note: "no official listing API; copy the listing's text and use `paste`",
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ready_sources_load_through_this_trait() {
        for s in all() {
            if s.status() != Status::Ready {
                assert!(s.load("x").is_err(), "{} should not load", s.name());
            }
        }
    }
}
