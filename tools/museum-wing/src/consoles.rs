//! The consoles the museum knows about: one wing each, in the order they came out.
//! Plaque text here is the museum's own short summary; `museum plaques` can replace it
//! with the opening of the console's article from the offline Wikipedia.

/// How the console's pedestal sprite is drawn (see `art::console_sprite`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    GameBoy,
    GameBoyColor,
    GameBoyAdvance,
    DualScreen,
    ThreeDs,
    PlayStation,
    PlayStation2,
    PlayStation3,
    Switch,
    Phone,
    GamingPc,
}

#[derive(Clone, Debug)]
pub struct Console {
    /// ES-DE system names that belong to this wing.
    pub systems: &'static [&'static str],
    pub id: &'static str,
    pub name: &'static str,
    pub maker: &'static str,
    /// Year shown on the wing's arch. Also the sort key.
    pub year: u16,
    /// Title of the Wikipedia article used by `museum plaques`.
    pub wiki: &'static str,
    pub blurb: &'static str,
    /// Wall colour of the wing (RGB).
    pub wall: [u8; 3],
    pub shape: Shape,
}

pub const CONSOLES: &[Console] = &[
    Console {
        systems: &["gb"],
        id: "gb",
        name: "Game Boy",
        maker: "Nintendo",
        year: 1989,
        wiki: "Game_Boy",
        blurb: "Nintendo's first big handheld, built by Gunpei Yokoi's team. A green-tinted screen with four shades, AA batteries that lasted for hours, and Tetris in the box. It and the Color sold about 119 million together.",
        wall: [74, 92, 62],
        shape: Shape::GameBoy,
    },
    Console {
        systems: &["psx"],
        id: "psx",
        name: "PlayStation",
        maker: "Sony",
        year: 1994,
        wiki: "PlayStation_(console)",
        blurb: "Sony's first console. Games came on CDs, so they could hold full-motion video and CD audio, and making them was cheap. It was the first console to pass 100 million sold.",
        wall: [70, 72, 84],
        shape: Shape::PlayStation,
    },
    Console {
        systems: &["gbc"],
        id: "gbc",
        name: "Game Boy Color",
        maker: "Nintendo",
        year: 1998,
        wiki: "Game_Boy_Color",
        blurb: "The Game Boy, now in colour: up to 56 colours on screen at once, and it still played the old grey cartridges. Pokemon Gold and Silver were made for it.",
        wall: [96, 58, 92],
        shape: Shape::GameBoyColor,
    },
    Console {
        systems: &["ps2"],
        id: "ps2",
        name: "PlayStation 2",
        maker: "Sony",
        year: 2000,
        wiki: "PlayStation_2",
        blurb: "The best-selling console of all time, at about 160 million. It played DVDs, which sold a lot of them on its own, and it ran most PlayStation games too.",
        wall: [40, 48, 86],
        shape: Shape::PlayStation2,
    },
    Console {
        systems: &["gba"],
        id: "gba",
        name: "Game Boy Advance",
        maker: "Nintendo",
        year: 2001,
        wiki: "Game_Boy_Advance",
        blurb: "A 32-bit handheld turned sideways, with shoulder buttons and graphics close to the Super Nintendo. It still played Game Boy and Game Boy Color cartridges. About 81 million sold.",
        wall: [72, 60, 120],
        shape: Shape::GameBoyAdvance,
    },
    Console {
        systems: &["nds"],
        id: "nds",
        name: "Nintendo DS",
        maker: "Nintendo",
        year: 2004,
        wiki: "Nintendo_DS",
        blurb: "Two screens, and the bottom one is a touchscreen with a stylus. It sold about 154 million, second only to the PlayStation 2.",
        wall: [88, 90, 98],
        shape: Shape::DualScreen,
    },
    Console {
        systems: &["ps3"],
        id: "ps3",
        name: "PlayStation 3",
        maker: "Sony",
        year: 2006,
        wiki: "PlayStation_3",
        blurb: "Built around the Cell processor and Blu-ray discs. It had a hard start and a high price, then caught up and sold about 87 million.",
        wall: [34, 34, 40],
        shape: Shape::PlayStation3,
    },
    Console {
        systems: &["androidgames", "android"],
        id: "android",
        name: "Android",
        maker: "Google and friends",
        year: 2008,
        wiki: "Android_(operating_system)",
        blurb: "Phones became game machines. Android runs on almost every kind of handheld now, from budget sticks to dual-screen models.",
        wall: [52, 86, 64],
        shape: Shape::Phone,
    },
    Console {
        systems: &["n3ds", "3ds"],
        id: "n3ds",
        name: "Nintendo 3DS",
        maker: "Nintendo",
        year: 2011,
        wiki: "Nintendo_3DS",
        blurb: "3D without glasses: the top screen shows each eye a different picture. It kept the DS touchscreen and played DS games. About 76 million sold.",
        wall: [104, 44, 52],
        shape: Shape::ThreeDs,
    },
    Console {
        systems: &["switch"],
        id: "switch",
        name: "Nintendo Switch",
        maker: "Nintendo",
        year: 2017,
        wiki: "Nintendo_Switch",
        blurb: "A home console you can pick up and take with you. The Joy-Con slide off the sides, so two people can play anywhere. It has sold more than 150 million.",
        wall: [120, 40, 40],
        shape: Shape::Switch,
    },
    Console {
        systems: &["windows", "steam", "pc"],
        id: "pc",
        name: "The Gaming PC",
        maker: "Everyone",
        year: 2026,
        wiki: "PC_game",
        blurb: "No single maker and no single store: Steam, shortcuts, launchers. The newest wing, and the one that keeps changing.",
        wall: [38, 70, 74],
        shape: Shape::GamingPc,
    },
];

/// The console a given ES-DE system name belongs to.
pub fn for_system(system: &str) -> Option<&'static Console> {
    let s = system.to_ascii_lowercase();
    CONSOLES.iter().find(|c| c.systems.contains(&s.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wings_are_in_year_order_and_ids_unique() {
        for pair in CONSOLES.windows(2) {
            assert!(pair[0].year <= pair[1].year, "{} before {}", pair[0].id, pair[1].id);
        }
        let mut ids: Vec<_> = CONSOLES.iter().map(|c| c.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), CONSOLES.len());
    }

    #[test]
    fn every_system_maps_to_exactly_one_console() {
        let mut all: Vec<&str> = CONSOLES.iter().flat_map(|c| c.systems.iter().copied()).collect();
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n, "a system is listed under two consoles");
        assert_eq!(for_system("GBA").unwrap().id, "gba");
        assert_eq!(for_system("steam").unwrap().id, "pc");
        assert!(for_system("atari2600").is_none());
    }

    #[test]
    fn blurbs_fit_the_plaque() {
        for c in CONSOLES {
            assert!(c.blurb.len() < 260, "{} blurb too long for the plaque", c.id);
            assert!(c.blurb.is_ascii(), "{} blurb must be ASCII for the pixel font", c.id);
        }
    }
}
