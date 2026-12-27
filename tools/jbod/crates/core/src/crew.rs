//! The rat crew: every drive as a rat in a mafia crew. A skin over the suite's answer, never a replacement for it: the role comes from the kind of drive and how full it is, the mood from the suite's
//! verdict, whether the drive is connected and the guardrail, and `why` always says in plain words which real fact caused the mood. Pure: the same drive gives the same rat, and a field that is missing
//! or not understood gives the `blank` rat, which is never calm. The window's Crew tab and the 3D meeting both draw this one answer.
use serde::Serialize;

use crate::types::Drive;

/// First names of a 1931 crew. A rat's name is made of one of these, a nickname or a title earned from what the drive is (`trait_of`), and the surname of its family (`clan_of`).
pub const FIRST_NAMES: &[&str] = &[
    "Sal",
    "Vinny",
    "Carlo",
    "Tony",
    "Benny",
    "Gus",
    "Marco",
    "Nunzio",
    "Pete",
    "Gino",
    "Paulie",
    "Mo",
    "Carmine",
    "Fabrizio",
    "Rocco",
    "Dino",
    "Lou",
    "Sammy",
    "Eddie",
    "Johnny",
    "Bruno",
    "Tito",
    "Pino",
    "Stevie",
    "Frankie",
    "Lenny",
    "Mickey",
    "Nicky",
    "Augie",
    "Cosmo",
    "Rico",
    "Willie",
    "Pasquale",
    "Salvatore",
    "Gaetano",
    "Michele",
    "Vito",
    "Enzo",
    "Sonny",
    "Joey",
    "Bobby",
    "Jimmy",
    "Beppe",
    "Rosario",
    "Angelo",
    "Matty",
    "Gennaro",
    "Dom",
];

/// Real Italian family names, from the north to Sicily. A family (the drives that connect the same way) takes one of these. Names of well-known crime families and of the show's own characters are left out.
pub const CLAN_SURNAMES: &[&str] = &[
    "Rossi",
    "Russo",
    "Ferrari",
    "Esposito",
    "Bianchi",
    "Ricci",
    "Marino",
    "Greco",
    "Bruno",
    "Conti",
    "De Luca",
    "Mancini",
    "Costa",
    "Giordano",
    "Rizzo",
    "Lombardi",
    "Moretti",
    "Barbieri",
    "Fontana",
    "Santoro",
    "Mariani",
    "Rinaldi",
    "Caruso",
    "Ferrara",
    "Galli",
    "Martini",
    "Leone",
    "Longo",
    "Gentile",
    "Martinelli",
    "Vitale",
    "Lombardo",
    "Serra",
    "Coppola",
    "Ferri",
    "Sartori",
    "Basile",
    "Silvestri",
    "Orlando",
    "Bellini",
    "Monti",
    "Pellegrino",
    "Marchetti",
    "Messina",
    "Lo Cascio",
    "Grasso",
    "Spadaro",
    "Scalia",
    "Randazzo",
    "Catalano",
    "De Rosa",
    "Iovine",
    "Capasso",
    "Cirillo",
    "Palmieri",
    "Brambilla",
    "Barone",
    "DeMarco",
    "Sorrentino",
    "Abbate",
    "Amato",
    "Benedetti",
    "Bernardi",
    "Bonfiglio",
    "Cardinale",
    "Carbone",
    "Cattaneo",
    "Cavallo",
    "Cipriani",
    "D'Amico",
    "D'Angelo",
    "De Santis",
    "Di Stefano",
    "Donati",
    "Fabbri",
    "Farina",
    "Fiore",
    "Forte",
    "Franco",
    "Gatti",
    "Guerra",
    "Lazzaro",
    "Mazza",
    "Morelli",
    "Neri",
    "Pagano",
    "Paolini",
    "Piazza",
    "Rossetti",
    "Sala",
    "Salerno",
    "Sanna",
    "Testa",
    "Tedesco",
    "Valentini",
    "Vincenzi",
    "Zanetti",
    "Ruggiero",
    "Del Vecchio",
    "Fiorentino",
];

/// Words in a drive's label and the nickname each earns, the way a mobster was named for his business. The first row that matches wins, so a more specific word comes before a general one.
pub const LABEL_NICKS: &[(&[&str], &str)] = &[
    (&["boot"], "The Boot"),
    (&["backup"], "Spare Tire"),
    (&["cold"], "Cold Cuts"),
    (&["overflow"], "Gravy"),
    (&["archive"], "Paper Trail"),
    (&["library"], "The Bookie"),
    (&["switch"], "Switchblade"),
    (&["game"], "High Roller"),
    (&["card reader"], "Card Shark"),
    (&["handheld"], "Pocket Aces"),
    (&["sandisk", "thumb"], "Thumbscrew"),
    (&["retire", "failing"], "Cement Shoes"),
    (&["storage"], "The Vault"),
];

/// What a maker's name on the drive earns, when the label said nothing (looked for in the label and the model). Each has a few nicknames, one chosen from the drive's identity, so two drives from one maker are not twins.
pub const BRAND_NICKS: &[(&[&str], &[&str])] = &[
    (&["seagate", "barracuda", "st500", "st1000", "st2000"], &["Barracuda", "Great White", "Hammerhead", "Mako"]),
    (&["wdc ", "western digital", "caviar"], &["Caviar", "Beluga", "Roe", "Sturgeon"]),
    (&["toshiba"], &["Tosh", "Tokyo Joe", "Wasabi"]),
];

/// By size (the first row from 1,500 GB, the second from 900, the third up to 300) and then by kind (NVMe, hard disk, SSD, the system drive, nothing known). An entry that starts with `~` is a title worn in front of the first name (Big Sal, Zio Lou, Don Benny); the others are nicknames in quotes (Paulie "Rusty" Greco).
pub const SIZE_NICKS: [&[&str]; 3] = [
    &["~Big", "Fat Stack", "Moby", "Whale", "Jumbo"],
    &["Heavyweight", "Bulldozer", "Two-Ton", "Tank", "~Fat"],
    &["~Little", "Half Pint", "Shrimp", "Peewee", "Runt"],
];
pub const KIND_NICKS: [&[&str]; 5] = [
    &["~Fast", "Quick Draw", "Speedy", "Hot Foot"],
    &["~Zio", "Rusty", "Spinner", "Slowpoke", "Dusty"],
    &["Silk", "Slick", "Smoothie", "Teflon"],
    &["~Don", "Top Dog", "Head Honcho"],
    &["Mystery Meat", "No Name", "Nobody", "The Ghost"],
];

/// A family is the drives that connect the same way. The key is stable (it comes from the bus, never from the drive's state) and the words say what the family is.
pub const CLANS: [(&str, &str); 4] = [
    ("internal", "the drives inside the PC (NVMe and SATA)"),
    ("usb", "the drives on USB or in the dock"),
    ("reader", "the card readers and handheld devices"),
    ("other", "the drives that did not say how they connect"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Boss,
    Hoarder,
    Sleeper,
    Recruit,
    Soldier,
    Associate,
}

impl Role {
    pub fn word(self) -> &'static str {
        match self {
            Role::Boss => "Boss",
            Role::Hoarder => "Hoarder",
            Role::Sleeper => "Sleeper",
            Role::Recruit => "Recruit",
            Role::Soldier => "Soldier",
            Role::Associate => "Associate",
        }
    }
    fn blurb(self) -> &'static str {
        match self {
            Role::Boss => "Runs the operation from the system drive.",
            Role::Hoarder => "Keeps every shelf full.",
            Role::Sleeper => "A spinning disk: takes the corner and a blanket.",
            Role::Recruit => "New to the crew and travelling light.",
            Role::Soldier => "Does the work and keeps quiet.",
            Role::Associate => "Known to the crew, role not settled.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mood {
    Calm,
    Tight,
    Stuffed,
    Wary,
    Nervous,
    Panic,
    Missing,
    Away,
    Blank,
}

impl Mood {
    pub const ALL: [Mood; 9] = [Mood::Calm, Mood::Tight, Mood::Stuffed, Mood::Wary, Mood::Nervous, Mood::Panic, Mood::Missing, Mood::Away, Mood::Blank];
    pub fn word(self) -> &'static str {
        match self {
            Mood::Calm => "Calm",
            Mood::Tight => "Belt tight",
            Mood::Stuffed => "Stuffed",
            Mood::Wary => "Wary",
            Mood::Nervous => "Nervous",
            Mood::Panic => "Panicking",
            Mood::Missing => "Missing",
            Mood::Away => "Away",
            Mood::Blank => "Can't read",
        }
    }
    fn joke(self) -> &'static str {
        match self {
            Mood::Calm => "Nothing is bothering this one.",
            Mood::Tight => "The suit still closes, just.",
            Mood::Stuffed => "Another cannoli and the buttons go.",
            Mood::Wary => "Watching the door out of the corner of an eye.",
            Mood::Nervous => "Sweating a little under the hat.",
            Mood::Panic => "Sweating through the suit.",
            Mood::Missing => "Left the table and is not answering.",
            Mood::Away => "Out of the room; the chair is empty.",
            Mood::Blank => "Wearing a paper bag, so nothing can be told from the face.",
        }
    }
    /// The colour family of a mood that does not come from a verdict; a drive with a problem takes the verdict's own family.
    fn own_family(self) -> &'static str {
        match self {
            Mood::Calm => "ok",
            Mood::Tight | Mood::Wary => "watch",
            Mood::Stuffed | Mood::Nervous => "warn",
            Mood::Panic => "alert",
            Mood::Missing | Mood::Away => "offline",
            Mood::Blank => "unknown",
        }
    }
}

/// What to draw. Plain flags and words, so any front end (an SVG, a 3D scene) can use them without knowing the rules.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Look {
    /// 0 to 3, a fur colour.
    pub coat: u32,
    /// "fedora", "cap", "nightcap" or "none".
    pub hat: &'static str,
    pub suit: bool,
    pub tie: bool,
    pub bag: bool,
    pub belly: bool,
    pub vest: bool,
    /// "open", "squint", "side", "wide", "closed" or "dots".
    pub eyes: &'static str,
    /// "smile", "flat", "wobble" or "open".
    pub mouth: &'static str,
    pub sweat: bool,
    pub zz: bool,
    /// Drawn faint and dashed: the drive is not connected.
    pub ghost: bool,
    pub question: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Rat {
    /// The drive's identity (`Drive::identity`), so a front end joins the rat to its drive.
    pub id: String,
    /// The full name: First "Nickname" Surname.
    pub nickname: String,
    /// First "Nickname": what fits on a plate.
    #[serde(rename = "shortName")]
    pub short_name: String,
    /// The family surname: the same for every drive that connects the same way.
    pub clan: String,
    /// "internal", "usb", "reader" or "other": how the family's drives connect.
    #[serde(rename = "clanKey")]
    pub clan_key: &'static str,
    /// "The Romano family: the drives on USB or in the dock."
    #[serde(rename = "clanWhy")]
    pub clan_why: String,
    /// What the nickname was taken from: only things that do not change with the drive's state, so a drive keeps its name.
    #[serde(rename = "nameWhy")]
    pub name_why: String,
    pub role: Role,
    #[serde(rename = "roleWord")]
    pub role_word: &'static str,
    pub mood: Mood,
    #[serde(rename = "moodWord")]
    pub mood_word: &'static str,
    /// The status colour family ("ok", "watch", "warn", "failing", "alert", "stale", "offline", "unknown").
    pub family: String,
    pub story: String,
    /// The real fact behind the mood, in plain words.
    pub why: String,
    #[serde(rename = "vestText")]
    pub vest_text: &'static str,
    pub look: Look,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn pct(n: f64) -> String {
    format!("{}%", n.round() as i64)
}

fn finite(v: Option<f64>) -> Option<f64> {
    v.filter(|n| n.is_finite())
}

/// FNV-1a over the bytes: the same text always gives the same number.
fn hash(s: &str) -> u32 {
    let mut h: u32 = 2_166_136_261;
    for b in s.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(16_777_619);
    }
    h
}

fn key(d: &Drive) -> String {
    format!("{}|{}", d.identity, d.name)
}

fn word_of(verdict: &str) -> String {
    match verdict {
        "OK" => "OK".into(),
        "WATCH" => "Watch".into(),
        "STALE" => "Stale".into(),
        "WARN" => "Warn".into(),
        "FAILING" => "Failing".into(),
        "ALERT" => "Alert".into(),
        "OFFLINE" => "Offline".into(),
        "NOT CONNECTED" => "Not connected".into(),
        "UNKNOWN" => "Unknown".into(),
        other => other.to_string(),
    }
}

fn family_of(verdict: &str) -> Option<&'static str> {
    Some(match verdict {
        "OK" => "ok",
        "WATCH" => "watch",
        "STALE" => "stale",
        "WARN" => "warn",
        "FAILING" => "failing",
        "ALERT" => "alert",
        "OFFLINE" | "NOT CONNECTED" => "offline",
        "UNKNOWN" => "unknown",
        _ => return None,
    })
}

fn role_of(d: &Drive, connected_ok: bool, verdict: &str, used: Option<f64>, limit: Option<f64>) -> Role {
    if d.kind == "boot" || d.letters.iter().any(|l| l == "C") {
        return Role::Boss;
    }
    if d.kind == "hdd" {
        return Role::Sleeper;
    }
    let Some(used) = used else { return Role::Associate };
    if used >= limit.map_or(75.0, |l| l - 10.0) {
        return Role::Hoarder;
    }
    if connected_ok && verdict == "OK" && used <= 25.0 {
        return Role::Recruit;
    }
    Role::Soldier
}

fn mood_of(connected: bool, verdict: &str, expected: &str, used: Option<f64>, limit: Option<f64>) -> Mood {
    if !connected {
        return if expected == "online" { Mood::Missing } else { Mood::Away };
    }
    match verdict {
        "ALERT" | "FAILING" => return Mood::Panic,
        "WARN" => return Mood::Nervous,
        "WATCH" | "STALE" => return Mood::Wary,
        "OK" => {}
        _ => return Mood::Blank,
    }
    if let (Some(u), Some(l)) = (used, limit) {
        if u > l {
            return Mood::Stuffed;
        }
        if u > l - 5.0 {
            return Mood::Tight;
        }
    }
    Mood::Calm
}

/// The finding that says why the verdict is what it is: one of the verdict's own level if there is one, otherwise the worst. Findings without text do not count.
fn top_finding(d: &Drive, verdict: &str) -> (String, usize) {
    let rank = |level: &str| ["fail", "alert", "warn", "watch"].iter().position(|l| *l == level);
    let list: Vec<_> = d.findings.iter().filter(|f| rank(&f.level).is_some() && !f.text.is_empty()).collect();
    let own = list.iter().find(|f| f.level == verdict.to_lowercase() || (verdict == "FAILING" && f.level == "fail"));
    let pick = own.copied().or_else(|| list.iter().min_by_key(|f| rank(&f.level)).copied());
    (pick.map(|f| f.text.clone()).unwrap_or_default(), list.len().saturating_sub(1))
}

fn why_of(d: &Drive, mood: Mood, verdict: &str, used: Option<f64>, limit: Option<f64>) -> String {
    match mood {
        Mood::Missing => {
            let seen = if d.smart.date.is_empty() { String::new() } else { format!(" (last SMART reading {})", d.smart.date.replace('T', " ")) };
            format!("Expected online; the suite does not have it connected{seen}.")
        }
        Mood::Away => format!("Not connected; expected: {}.", if d.expected.is_empty() { "not stated" } else { &d.expected }),
        Mood::Panic | Mood::Nervous | Mood::Wary => {
            let (text, more) = top_finding(d, verdict);
            if text.is_empty() {
                format!("Verdict {}: the suite listed no finding text for it.", word_of(verdict))
            } else if more > 0 {
                format!("Verdict {}: {text} ({})", word_of(verdict), plural(more, "more finding", "more findings"))
            } else {
                format!("Verdict {}: {text}", word_of(verdict))
            }
        }
        Mood::Stuffed => format!("{} used, over its {} guardrail.", pct(used.unwrap_or(0.0)), pct(limit.unwrap_or(0.0))),
        Mood::Tight => format!("{} used; the guardrail is {}.", pct(used.unwrap_or(0.0)), pct(limit.unwrap_or(0.0))),
        Mood::Calm => {
            let notes = d.findings.iter().filter(|f| f.level != "info").count();
            let space = match (used, limit) {
                (Some(u), Some(l)) => format!("{} used against a {} guardrail", pct(u), pct(l)),
                (Some(u), None) => format!("{} used", pct(u)),
                _ => "space used not known".to_string(),
            };
            let listed = if notes > 0 { format!("; {} listed", plural(notes, "finding", "findings")) } else { String::new() };
            format!("Verdict OK; {space}{listed}.")
        }
        Mood::Blank => format!(
            "The suite's verdict is {}; nothing here says the drive is fine.",
            if verdict.is_empty() { "missing".to_string() } else { word_of(verdict) }
        ),
    }
}

fn look_of(role: Role, mood: Mood, vest: bool, h: u32) -> Look {
    Look {
        coat: h % 4,
        hat: match role {
            Role::Boss | Role::Hoarder => "fedora",
            Role::Recruit => "cap",
            Role::Sleeper => "nightcap",
            _ => "none",
        },
        suit: role != Role::Sleeper && role != Role::Recruit,
        tie: role == Role::Boss || role == Role::Soldier,
        bag: role == Role::Hoarder,
        belly: role == Role::Hoarder || mood == Mood::Stuffed,
        vest,
        eyes: match mood {
            Mood::Calm | Mood::Tight | Mood::Missing => "open",
            Mood::Stuffed => "squint",
            Mood::Wary => "side",
            Mood::Nervous | Mood::Panic => "wide",
            Mood::Away => "closed",
            Mood::Blank => "dots",
        },
        mouth: match mood {
            Mood::Calm => "smile",
            Mood::Nervous => "wobble",
            Mood::Panic => "open",
            _ => "flat",
        },
        sweat: matches!(mood, Mood::Nervous | Mood::Panic),
        zz: role == Role::Sleeper && matches!(mood, Mood::Calm | Mood::Tight),
        ghost: matches!(mood, Mood::Missing | Mood::Away),
        question: matches!(mood, Mood::Blank | Mood::Missing),
    }
}

fn gb(n: f64) -> String {
    let digits = (n.round() as i64).to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{out} GB")
}

/// One of a group of nicknames, chosen from the drive's identity (a part of the hash the names do not use).
fn pick(group: &[&'static str], h: u32) -> &'static str {
    group[(h >> 16) as usize % group.len()]
}

/// How a nickname is worn: a title in front of the first name (marked with `~`) or a nickname in quotes. Returns the text and how the card words it.
fn wear(nick: &str) -> (&str, bool) {
    match nick.strip_prefix('~') {
        Some(title) => (title, true),
        None => (nick, false),
    }
}

fn called(nick: &str, because: &str) -> String {
    match wear(nick) {
        (title, true) => format!("Titled {title}{because}"),
        (word, false) => format!("Called \"{word}\"{because}"),
    }
}

/// The nickname or title a drive earns and why, from its label, then the maker's name, then its size, then its kind. Nothing here depends on whether the drive is connected, how full it is or what the verdict is.
fn trait_of(d: &Drive, h: u32) -> (&'static str, String) {
    let label = d.name.to_lowercase();
    if let Some((_, nick)) = LABEL_NICKS.iter().find(|(keys, _)| keys.iter().any(|k| label.contains(k))) {
        return (nick, called(nick, &format!(" after its label, {}.", d.name)));
    }
    let made_by = format!("{label} {}", d.model.to_lowercase());
    if let Some((_, group)) = BRAND_NICKS.iter().find(|(keys, _)| keys.iter().any(|k| made_by.contains(k))) {
        let nick = pick(group, h);
        return (nick, called(nick, " after the maker's name on it."));
    }
    if let Some(size) = finite(d.size_gb).filter(|s| *s > 0.0) {
        let group = if size >= 1500.0 {
            Some(SIZE_NICKS[0])
        } else if size >= 900.0 {
            Some(SIZE_NICKS[1])
        } else if size <= 300.0 {
            Some(SIZE_NICKS[2])
        } else {
            None
        };
        if let Some(group) = group {
            let nick = pick(group, h);
            return (nick, called(nick, &format!(": the drive holds {}.", gb(size))));
        }
    }
    let (group, what) = match (d.kind.as_str(), d.bus.to_lowercase().contains("nvme")) {
        (_, true) => (KIND_NICKS[0], "an NVMe drive"),
        ("hdd", _) => (KIND_NICKS[1], "a spinning hard disk"),
        ("ssd", _) => (KIND_NICKS[2], "a solid-state drive"),
        ("boot", _) => (KIND_NICKS[3], "the system drive"),
        _ => (KIND_NICKS[4], "nothing the suite knows of this drive says what it is"),
    };
    let nick = pick(group, h);
    (nick, called(nick, &format!(": {what}.")))
}

/// The family a drive belongs to, by how it connects: the key and the words for it. Only the bus decides, so a drive stays in its family whatever its state. A card reader or device comes before USB, since its bus says both.
fn clan_of(d: &Drive) -> (&'static str, &'static str) {
    let bus = d.bus.to_lowercase();
    let key = if bus.contains("card reader") || bus.contains("device") {
        "reader"
    } else if ["nvme", "sata", "ata", "scsi", "sas", "pcie"].iter().any(|b| bus.contains(b)) {
        "internal"
    } else if bus.contains("usb") {
        "usb"
    } else {
        "other"
    };
    CLANS.iter().find(|(k, _)| *k == key).copied().unwrap_or(CLANS[3])
}

/// A surname for each family key, different for every family in the fleet. Each starts from its own hash and moves to the next free one; the keys are settled in order, so the order they come in does not matter.
fn clan_surnames<'a>(keys: &[&'a str]) -> std::collections::BTreeMap<&'a str, &'static str> {
    let mut sorted: Vec<&'a str> = keys.to_vec();
    sorted.sort();
    sorted.dedup();
    let mut used = std::collections::BTreeSet::new();
    let mut out = std::collections::BTreeMap::new();
    for key in sorted {
        let start = hash(key) as usize % CLAN_SURNAMES.len();
        let at = (0..CLAN_SURNAMES.len()).map(|n| (start + n) % CLAN_SURNAMES.len()).find(|i| !used.contains(i)).unwrap_or(start);
        used.insert(at);
        out.insert(key, CLAN_SURNAMES[at]);
    }
    out
}

/// The full name and the short one that fits a plate: `Paulie "Rusty" Greco` and `Paulie "Rusty"`, or `Zio Lou Greco` and `Zio Lou`.
fn full_name(nick: &str, first: &str, surname: &str) -> (String, String) {
    let short = match wear(nick) {
        (title, true) => format!("{title} {first}"),
        (word, false) => format!("{first} \"{word}\""),
    };
    (format!("{short} {surname}"), short)
}

fn first_name(h: u32, n: usize) -> &'static str {
    FIRST_NAMES[(h as usize + n) % FIRST_NAMES.len()]
}

/// One drive as a rat. The nickname is made from the drive's own traits and identity; `crew` settles clashes between drives.
pub fn rat(d: &Drive) -> Rat {
    let verdict = d.verdict.to_uppercase();
    let used = finite(d.used_percent);
    let limit = finite(d.limit_percent);
    // a drive the suite calls connected with a verdict the page does not know is not a drive anyone can call fine
    let mood = mood_of(d.connected, &verdict, &d.expected, used, limit);
    let h = hash(&key(d));
    let role = role_of(d, d.connected, &verdict, used, limit);
    let vest = d.bitlocker == "on";
    let family = match mood {
        Mood::Panic | Mood::Nervous | Mood::Wary => family_of(&verdict).unwrap_or(mood.own_family()),
        _ => mood.own_family(),
    };
    let (nick, name_why) = trait_of(d, h);
    let (clan_key, clan_words) = clan_of(d);
    let clan = CLAN_SURNAMES[hash(clan_key) as usize % CLAN_SURNAMES.len()];
    let (nickname, short_name) = full_name(nick, first_name(h, 0), clan);
    Rat {
        id: d.identity.clone(),
        nickname,
        short_name,
        clan: clan.to_string(),
        clan_key,
        clan_why: format!("The {clan} family: {clan_words}."),
        name_why,
        role,
        role_word: role.word(),
        mood,
        mood_word: mood.word(),
        family: family.to_string(),
        story: format!("{} {}", role.blurb(), mood.joke()),
        why: why_of(d, mood, &verdict, used, limit),
        vest_text: match d.bitlocker.as_str() {
            "on" => "Wears a vest (BitLocker on).",
            "off" => "No vest (BitLocker off).",
            _ => "Vest not known (BitLocker state not known).",
        },
        look: look_of(role, mood, vest, h),
    }
}

/// The whole crew, one rat per drive in the order given. A name is a first name, a nickname or title from what the drive is and the surname of its family (the drives that connect the same way, each family its own real Italian surname); a clash within a family moves to the next free first name, settled in identity order, so the order of the list does not matter.
pub fn crew(drives: &[Drive]) -> Vec<Rat> {
    let mut rats: Vec<Rat> = drives.iter().map(rat).collect();
    let mut order: Vec<usize> = (0..drives.len()).collect();
    order.sort_by(|a, b| key(&drives[*a]).cmp(&key(&drives[*b])).then(a.cmp(b)));
    let keys: Vec<&str> = drives.iter().map(|d| clan_of(d).0).collect();
    let surnames = clan_surnames(&keys);
    // a first name is used once within a family, as a family has no two Rocco; past the last name a Jr. is added
    let mut used: std::collections::BTreeSet<(&str, &str)> = std::collections::BTreeSet::new();
    for i in order {
        let h = hash(&key(&drives[i]));
        let (nick, _) = trait_of(&drives[i], h);
        let (clan_key, clan_words) = clan_of(&drives[i]);
        let surname = surnames[clan_key];
        let (name, short) = match (0..FIRST_NAMES.len()).map(|n| first_name(h, n)).find(|f| !used.contains(&(surname, *f))) {
            Some(first) => {
                used.insert((surname, first));
                full_name(nick, first, surname)
            }
            None => {
                let (full, short) = full_name(nick, first_name(h, 0), surname);
                (format!("{full} Jr."), short)
            }
        };
        rats[i].nickname = name;
        rats[i].short_name = short;
        rats[i].clan = surname.to_string();
        rats[i].clan_why = format!("The {surname} family: {clan_words}.");
    }
    rats
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Finding, Previous, Smart};
    use std::collections::BTreeMap;

    fn drive() -> Drive {
        Drive {
            name: "Test SSD".into(),
            letters: vec!["F".into()],
            model: String::new(),
            serial: String::new(),
            kind_text: String::new(),
            bus: String::new(),
            role: String::new(),
            bay: None,
            bay_confirmed: false,
            expected: "online".into(),
            connected: true,
            connected_basis: "live".into(),
            kind: "ssd".into(),
            size_gb: Some(931.5),
            used_gb: None,
            free_gb: None,
            used_percent: Some(40.0),
            limit_percent: Some(85.0),
            bitlocker: "off".into(),
            smart: Smart { health: "PASSED".into(), summary: String::new(), counters: BTreeMap::new(), date: String::new(), age_hours: None, stale: false },
            previous: Previous { summary: String::new(), date: String::new() },
            verdict: "OK".into(),
            doctor_verdict: String::new(),
            notes: String::new(),
            findings: vec![],
            identity: "id1".into(),
            baseline: BTreeMap::new(),
        }
    }
    fn with(f: impl FnOnce(&mut Drive)) -> Drive {
        let mut d = drive();
        f(&mut d);
        d
    }
    fn finding(level: &str, text: &str) -> Finding {
        Finding {
            level: level.into(),
            code: crate::types::Code::BadBlocks,
            subject: String::new(),
            text: text.into(),
            value: None,
            limit: None,
            from: None,
            since: None,
            basis: None,
            read_at: None,
        }
    }
    fn fixtures() -> Vec<(Mood, Drive)> {
        vec![
            (Mood::Calm, drive()),
            (Mood::Tight, with(|d| d.used_percent = Some(82.0))),
            (Mood::Stuffed, with(|d| d.used_percent = Some(90.0))),
            (
                Mood::Wary,
                with(|d| {
                    d.verdict = "WATCH".into();
                    d.findings = vec![finding("watch", "Bad blocks: 2 (a first reading).")];
                }),
            ),
            (
                Mood::Nervous,
                with(|d| {
                    d.verdict = "WARN".into();
                    d.findings = vec![finding("warn", "Reallocated sectors rose from 0 to 8.")];
                }),
            ),
            (
                Mood::Panic,
                with(|d| {
                    d.verdict = "FAILING".into();
                    d.findings = vec![finding("fail", "SMART overall health: FAILED.")];
                }),
            ),
            (
                Mood::Missing,
                with(|d| {
                    d.connected = false;
                    d.verdict = "NOT CONNECTED".into();
                }),
            ),
            (
                Mood::Away,
                with(|d| {
                    d.connected = false;
                    d.verdict = "NOT CONNECTED".into();
                    d.expected = "offline".into();
                }),
            ),
            (Mood::Blank, with(|d| d.verdict = "UNKNOWN".into())),
        ]
    }

    #[test]
    fn every_mood_is_reachable_and_comes_from_the_real_field_that_causes_it() {
        for (m, d) in fixtures() {
            assert_eq!(rat(&d).mood, m, "{m:?}");
        }
        assert_eq!(rat(&with(|d| d.verdict = "ALERT".into())).mood, Mood::Panic);
        assert_eq!(rat(&with(|d| d.verdict = "STALE".into())).mood, Mood::Wary);
        assert_eq!(rat(&with(|d| d.used_percent = Some(85.0))).mood, Mood::Tight, "at the guardrail is tight, over it is stuffed");
        assert_eq!(rat(&with(|d| d.used_percent = Some(85.1))).mood, Mood::Stuffed);
        assert_eq!(rat(&with(|d| d.used_percent = Some(80.0))).mood, Mood::Calm, "exactly 5 points under is not yet tight");
        assert_eq!(rat(&with(|d| d.used_percent = Some(80.1))).mood, Mood::Tight, "just over 5 points under is tight");
        assert_eq!(Mood::ALL.len(), fixtures().len());
    }

    #[test]
    fn the_card_names_the_real_fact_behind_the_mood() {
        let why = |m: Mood| rat(&fixtures().into_iter().find(|(k, _)| *k == m).unwrap().1).why;
        assert_eq!(why(Mood::Stuffed), "90% used, over its 85% guardrail.");
        assert_eq!(why(Mood::Tight), "82% used; the guardrail is 85%.");
        assert_eq!(why(Mood::Panic), "Verdict Failing: SMART overall health: FAILED.");
        assert!(why(Mood::Nervous).contains("Reallocated sectors rose"));
        assert!(why(Mood::Wary).starts_with("Verdict Watch: Bad blocks"));
        assert!(why(Mood::Missing).starts_with("Expected online; the suite does not have it connected"));
        assert_eq!(why(Mood::Away), "Not connected; expected: offline.");
        assert_eq!(why(Mood::Calm), "Verdict OK; 40% used against a 85% guardrail.");
        assert_eq!(why(Mood::Blank), "The suite's verdict is Unknown; nothing here says the drive is fine.");
        assert!(
            rat(&with(|d| d.findings = vec![finding("warn", "w"), finding("info", "i")])).why.contains("1 finding listed"),
            "a listed finding is not hidden behind a calm face"
        );
        assert!(
            rat(&with(|d| {
                d.verdict = "WARN".into();
                d.findings = vec![finding("warn", "a"), finding("warn", "b")];
            }))
            .why
            .ends_with("(1 more finding)")
        );
        assert!(
            rat(&with(|d| {
                d.connected = false;
                d.smart.date = "2026-10-01T08:00:00".into();
            }))
            .why
            .contains("last SMART reading 2026-10-01 08:00:00")
        );
    }

    #[test]
    fn roles_follow_the_kind_of_drive_and_how_full_it_is() {
        let role = |f: fn(&mut Drive)| rat(&with(f)).role;
        assert_eq!(
            role(|d| {
                d.kind = "boot".into();
                d.letters = vec!["C".into()];
            }),
            Role::Boss
        );
        assert_eq!(role(|d| d.letters = vec!["C".into()]), Role::Boss);
        assert_eq!(role(|d| d.kind = "hdd".into()), Role::Sleeper);
        assert_eq!(role(|d| d.used_percent = Some(79.5)), Role::Hoarder);
        assert_eq!(role(|d| d.used_percent = Some(74.0)), Role::Soldier);
        assert_eq!(role(|d| d.used_percent = Some(18.0)), Role::Recruit);
        assert_eq!(
            role(|d| {
                d.used_percent = Some(18.0);
                d.verdict = "WARN".into();
            }),
            Role::Soldier,
            "a drive with a warning is not the new recruit"
        );
        assert_eq!(role(|d| d.used_percent = None), Role::Associate);
        assert_eq!(
            rat(&with(|d| {
                d.kind = "boot".into();
                d.letters = vec!["C".into()];
                d.verdict = "WATCH".into();
                d.findings = vec![finding("watch", "w")];
            }))
            .mood,
            Mood::Wary,
            "the boss can be wary too"
        );
    }

    #[test]
    fn encryption_shows_on_the_rat_and_in_words_and_never_turns_into_a_mood() {
        let on = rat(&with(|d| d.bitlocker = "on".into()));
        let off = rat(&with(|d| d.bitlocker = "off".into()));
        assert!(on.look.vest && !off.look.vest);
        assert!(on.vest_text.contains("BitLocker on") && off.vest_text.contains("BitLocker off"));
        assert!(rat(&with(|d| d.bitlocker = "unknown".into())).vest_text.contains("not known"));
        assert!(
            !rat(&with(|d| d.bitlocker = "unknown".into())).look.vest && !rat(&with(|d| d.bitlocker = String::new())).look.vest,
            "a vest is only drawn when BitLocker is known to be on"
        );
        assert!(rat(&with(|d| d.bitlocker = String::new())).vest_text.contains("not known"));
        assert_eq!(on.mood, off.mood);
    }

    #[test]
    fn the_same_state_always_gives_the_same_rat_and_the_order_of_the_list_does_not_matter() {
        for (_, d) in fixtures() {
            assert_eq!(rat(&d), rat(&d.clone()));
        }
        let drives = vec![
            with(|d| {
                d.identity = "a".into();
                d.name = "A".into();
            }),
            with(|d| {
                d.identity = "b".into();
                d.name = "B".into();
                d.verdict = "WARN".into();
            }),
            with(|d| {
                d.identity = "c".into();
                d.name = "C".into();
                d.connected = false;
                d.verdict = "NOT CONNECTED".into();
            }),
        ];
        assert_eq!(crew(&drives), crew(&drives));
        let mut rev = drives.clone();
        rev.reverse();
        let mut back = crew(&rev);
        back.reverse();
        assert_eq!(back, crew(&drives));
    }

    /// The nickname or title a drive earns (with a `~` in front when it is a title), for hash 0.
    fn trait_nick(f: impl FnOnce(&mut Drive)) -> &'static str {
        trait_of(&with(f), 0).0
    }

    /// Every nickname and title a drive can earn.
    fn all_nicks() -> Vec<&'static str> {
        let mut v: Vec<&'static str> = LABEL_NICKS.iter().map(|(_, n)| *n).collect();
        v.extend(BRAND_NICKS.iter().flat_map(|(_, g)| g.iter().copied()));
        v.extend(SIZE_NICKS.iter().flat_map(|g| g.iter().copied()));
        v.extend(KIND_NICKS.iter().flat_map(|g| g.iter().copied()));
        v
    }

    fn is_one_of(nick: &str, group: &[&str]) -> bool {
        group.contains(&nick)
    }

    #[test]
    fn the_label_then_the_maker_then_the_size_then_the_kind_pick_the_nickname() {
        let labelled = |name: &str| trait_nick(|d| d.name = name.to_string());
        assert_eq!(labelled("Boot SSD"), "The Boot");
        assert_eq!(labelled("Backup HDD"), "Spare Tire");
        assert_eq!(labelled("Cold Storage HDD"), "Cold Cuts", "cold before storage");
        assert_eq!(labelled("Overflow Games SSD"), "Gravy", "overflow before game");
        assert_eq!(labelled("Archive and Games SSD"), "Paper Trail", "archive before game");
        assert_eq!(labelled("Library SSD"), "The Bookie", "library before switch");
        assert_eq!(labelled("Switch dock"), "Switchblade");
        assert_eq!(labelled("Steam Games SSD"), "High Roller");
        assert_eq!(labelled("SD Card Reader"), "Card Shark");
        assert_eq!(labelled("Handheld Storage"), "Pocket Aces", "handheld before storage");
        assert_eq!(labelled("USB  SanDisk 3.2Gen1"), "Thumbscrew");
        assert_eq!(labelled("Failing SSD (retire)"), "Cement Shoes");
        assert_eq!(labelled("Spare Storage"), "The Vault");
        assert_eq!(labelled("BOOT"), "The Boot", "case does not matter");
        let made = |name: &str, model: &str| {
            trait_nick(|d| {
                d.name = name.into();
                d.model = model.into();
            })
        };
        assert!(is_one_of(made("ST1000DM 010-2EP102", ""), BRAND_NICKS[0].1));
        assert!(is_one_of(made("Drive", "ST1000DM010-2EP102"), BRAND_NICKS[0].1));
        assert!(is_one_of(made("WDC WD10 EZEX-08WN4A0", ""), BRAND_NICKS[1].1));
        assert!(is_one_of(made("Drive", "WDC WD10EZEX-08WN4A0"), BRAND_NICKS[1].1));
        assert!(is_one_of(made("Drive", "TOSHIBA HDWD110"), BRAND_NICKS[2].1));
        assert_eq!(made("Backup HDD", "ST1000DM010"), "Spare Tire", "the label comes before the maker");
        let sized = |gb: Option<f64>| {
            trait_nick(|d| {
                d.name = "Drive".into();
                d.size_gb = gb;
            })
        };
        assert!(is_one_of(sized(Some(1863.0)), SIZE_NICKS[0]));
        assert!(is_one_of(sized(Some(1500.0)), SIZE_NICKS[0]));
        assert!(is_one_of(sized(Some(1499.0)), SIZE_NICKS[1]));
        assert!(is_one_of(sized(Some(900.0)), SIZE_NICKS[1]));
        assert!(is_one_of(sized(Some(899.0)), KIND_NICKS[2]), "a middling size says nothing, so the kind speaks");
        assert!(is_one_of(sized(Some(301.0)), KIND_NICKS[2]));
        assert!(is_one_of(sized(Some(300.0)), SIZE_NICKS[2]));
        assert!(is_one_of(sized(Some(0.0)), KIND_NICKS[2]), "no size is not a small size");
        assert!(is_one_of(sized(Some(f64::NAN)), KIND_NICKS[2]));
        let kinded = |kind: &str, bus: &str| {
            trait_nick(|d| {
                d.name = "Drive".into();
                d.size_gb = None;
                d.kind = kind.into();
                d.bus = bus.into();
            })
        };
        assert!(is_one_of(kinded("hdd", "USB"), KIND_NICKS[1]));
        assert!(is_one_of(kinded("ssd", "SATA"), KIND_NICKS[2]));
        assert!(is_one_of(kinded("ssd", "NVMe"), KIND_NICKS[0]));
        assert!(is_one_of(kinded("boot", "SATA"), KIND_NICKS[3]));
        assert!(is_one_of(kinded("", ""), KIND_NICKS[4]));
        assert!(is_one_of(kinded("what", "?"), KIND_NICKS[4]));
    }

    #[test]
    fn a_group_of_nicknames_is_spread_over_drives_so_two_of_a_kind_are_not_twins() {
        for group in SIZE_NICKS.iter().chain(KIND_NICKS.iter()) {
            let seen: std::collections::BTreeSet<&str> = (0..200u32).map(|i| pick(group, i << 16)).collect();
            assert_eq!(seen.len(), group.len(), "every variant is used: {seen:?}");
        }
    }

    #[test]
    fn a_name_is_worn_as_a_title_or_as_a_nickname_in_quotes() {
        assert_eq!(full_name("Rusty", "Paulie", "Greco"), ("Paulie \"Rusty\" Greco".to_string(), "Paulie \"Rusty\"".to_string()));
        assert_eq!(full_name("~Zio", "Lou", "Greco"), ("Zio Lou Greco".to_string(), "Zio Lou".to_string()));
        assert_eq!(wear("~Don"), ("Don", true));
        assert_eq!(wear("Top Dog"), ("Top Dog", false));
        // a crew of one kind shows both forms, as a cast of many does
        let crew_of_hdds: Vec<Drive> = (0..60)
            .map(|i| {
                with(|d| {
                    d.identity = format!("disk-{i}");
                    d.name = "Drive".into();
                    d.size_gb = None;
                    d.kind = "hdd".into();
                })
            })
            .collect();
        let names: Vec<String> = crew(&crew_of_hdds).into_iter().map(|r| r.nickname).collect();
        assert!(names.iter().any(|n| n.starts_with("Zio ") && !n.contains('"')), "a title: {names:?}");
        assert!(names.iter().any(|n| n.contains('"')), "a nickname in quotes");
    }

    #[test]
    fn a_drive_keeps_its_name_and_its_family_whatever_state_it_is_in() {
        let base = with(|d| d.name = "Steam Games SSD".into());
        let first = rat(&base);
        for v in ["OK", "WATCH", "WARN", "FAILING", "ALERT", "UNKNOWN", "NOT CONNECTED", ""] {
            for connected in [true, false] {
                for used in [None, Some(5.0), Some(80.0), Some(99.0)] {
                    for bitlocker in ["on", "off", ""] {
                        let r = rat(&with(|d| {
                            d.name = "Steam Games SSD".into();
                            d.verdict = v.into();
                            d.connected = connected;
                            d.used_percent = used;
                            d.bitlocker = bitlocker.into();
                        }));
                        assert_eq!(
                            (&r.nickname, &r.short_name, &r.name_why, &r.clan, r.clan_key, &r.clan_why),
                            (&first.nickname, &first.short_name, &first.name_why, &first.clan, first.clan_key, &first.clan_why),
                            "{v} {connected} {used:?}"
                        );
                    }
                }
            }
        }
        assert!(first.nickname.contains("\"High Roller\""));
        assert!(first.nickname.ends_with(&first.clan));
        assert!(first.nickname.starts_with(&first.short_name) && first.nickname.len() > first.short_name.len());
    }

    #[test]
    fn the_card_says_what_the_name_was_taken_from() {
        assert_eq!(trait_of(&with(|d| d.name = "Boot SSD".into()), 0).1, "Called \"The Boot\" after its label, Boot SSD.");
        let hdd = with(|d| {
            d.name = "Drive".into();
            d.size_gb = None;
            d.kind = "hdd".into();
        });
        assert_eq!(trait_of(&hdd, 0).1, "Titled Zio: a spinning hard disk.");
        assert_eq!(trait_of(&hdd, 1 << 16).1, "Called \"Rusty\": a spinning hard disk.");
        let big = with(|d| {
            d.name = "Drive".into();
            d.size_gb = Some(1863.0);
        });
        assert_eq!(trait_of(&big, 0).1, "Titled Big: the drive holds 1,863 GB.");
        assert_eq!(trait_of(&big, 1 << 16).1, "Called \"Fat Stack\": the drive holds 1,863 GB.");
        let small = with(|d| {
            d.name = "Drive".into();
            d.size_gb = Some(250.4);
        });
        assert_eq!(trait_of(&small, 1 << 16).1, "Called \"Half Pint\": the drive holds 250 GB.");
        assert_eq!(trait_of(&with(|d| d.model = "ST1000DM010".into()), 0).1, "Called \"Barracuda\" after the maker's name on it.");
        let none = with(|d| {
            d.name = "Drive".into();
            d.size_gb = None;
            d.kind = String::new();
        });
        assert_eq!(trait_of(&none, 0).1, "Called \"Mystery Meat\": nothing the suite knows of this drive says what it is.");
        assert_eq!(gb(999.0), "999 GB");
        assert_eq!(gb(1000.0), "1,000 GB");
        assert_eq!(gb(1234567.0), "1,234,567 GB");
    }

    #[test]
    fn the_name_parts_are_unique_and_every_name_fits_its_place() {
        for pool in [FIRST_NAMES, CLAN_SURNAMES] {
            let set: std::collections::BTreeSet<&&str> = pool.iter().collect();
            assert_eq!(set.len(), pool.len(), "no name twice");
            assert!(pool.len() >= 48);
        }
        let nicks = all_nicks();
        let distinct: std::collections::BTreeSet<&&str> = nicks.iter().collect();
        assert_eq!(distinct.len(), nicks.len(), "each nickname is earned one way");
        let longest_first = FIRST_NAMES.iter().map(|n| n.len()).max().unwrap();
        let longest_surname = CLAN_SURNAMES.iter().map(|n| n.len()).max().unwrap();
        let longest_quoted = nicks.iter().filter(|n| !n.starts_with('~')).map(|n| n.len()).max().unwrap();
        let longest_title = nicks.iter().filter(|n| n.starts_with('~')).map(|n| n.len() - 1).max().unwrap();
        let short = (longest_first + 3 + longest_quoted).max(longest_title + 1 + longest_first);
        assert!(short <= 24, "a plate holds 24 characters: {short}");
        assert!(short + 1 + longest_surname + " Jr.".len() <= 40, "a full name, a Jr. included, fits the ledger");
        assert!(CLAN_SURNAMES.iter().all(|s| s.chars().next().unwrap().is_uppercase()));
    }

    #[test]
    fn a_family_is_the_drives_that_connect_the_same_way() {
        let family = |bus: &str| clan_of(&with(|d| d.bus = bus.into())).0;
        assert_eq!(family("SATA"), "internal");
        assert_eq!(family("NVMe"), "internal");
        assert_eq!(family("nvme"), "internal");
        assert_eq!(family("USB"), "usb");
        assert_eq!(family("USB dock"), "usb");
        assert_eq!(family("usb"), "usb");
        assert_eq!(family("USB (card reader / device)"), "reader", "a card reader says USB too, and the reader wins");
        assert_eq!(family(""), "other");
        assert_eq!(family("Thunderbolt"), "other");
        assert!(CLANS.iter().all(|(k, words)| !k.is_empty() && !words.is_empty()));
        assert_eq!(CLANS.iter().map(|(k, _)| *k).collect::<std::collections::BTreeSet<_>>().len(), CLANS.len());
    }

    #[test]
    fn every_family_in_a_fleet_has_its_own_italian_surname_whatever_order_they_come_in() {
        let keys: Vec<&str> = CLANS.iter().map(|(k, _)| *k).collect();
        let names = clan_surnames(&keys);
        let set: std::collections::BTreeSet<&&str> = names.values().collect();
        assert_eq!(set.len(), keys.len(), "four families, four surnames: {names:?}");
        let mut rev = keys.clone();
        rev.reverse();
        assert_eq!(clan_surnames(&rev), names, "the order does not matter");
        assert_eq!(clan_surnames(&[keys[0], keys[0]]).len(), 1);
        let many: Vec<String> = (0..CLAN_SURNAMES.len()).map(|i| format!("family-{i}")).collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        let all = clan_surnames(&refs);
        let distinct: std::collections::BTreeSet<&&str> = all.values().collect();
        assert_eq!(distinct.len(), CLAN_SURNAMES.len(), "as many families as there are surnames, none shared");
        let mut reversed = refs.clone();
        reversed.reverse();
        assert_eq!(clan_surnames(&reversed), all, "with every surname contested, the order the families come in still does not matter");
        let too_many: Vec<String> = (0..CLAN_SURNAMES.len() + 20).map(|i| format!("family-{i}")).collect();
        let refs: Vec<&str> = too_many.iter().map(String::as_str).collect();
        assert_eq!(clan_surnames(&refs).len(), refs.len(), "past the end surnames repeat, nothing panics");
        assert!(clan_surnames(&[]).is_empty());
    }

    #[test]
    fn drives_that_connect_alike_share_a_surname_and_the_others_do_not() {
        let drive_on = |id: &str, bus: &str| {
            with(|d| {
                d.identity = id.into();
                d.name = format!("Drive {id}");
                d.bus = bus.into();
            })
        };
        let fleet = vec![
            drive_on("a", "USB"),
            drive_on("b", "USB dock"),
            drive_on("c", "NVMe"),
            drive_on("d", "SATA"),
            drive_on("e", "USB (card reader / device)"),
            drive_on("f", ""),
        ];
        let rats = crew(&fleet);
        let surname = |i: usize| rats[i].nickname.rsplit(' ').next().unwrap().to_string();
        assert_eq!(rats[0].clan, rats[1].clan, "USB and the dock are one family");
        assert_eq!(rats[2].clan, rats[3].clan, "NVMe and SATA are the drives inside the PC");
        let clans: std::collections::BTreeSet<&String> = [0usize, 2, 4, 5].iter().map(|i| &rats[*i].clan).collect();
        assert_eq!(clans.len(), 4, "four families, four surnames");
        for (i, r) in rats.iter().enumerate() {
            assert!(r.nickname.ends_with(&r.clan), "{} should end in {}", r.nickname, r.clan);
            assert_eq!(surname(i), r.clan);
            assert!(r.clan_why.starts_with(&format!("The {} family: ", r.clan)) && r.clan_why.ends_with('.'));
        }
        assert!(rats[0].clan_why.contains("USB or in the dock"));
        assert!(rats[2].clan_why.contains("inside the PC"));
        assert!(rats[4].clan_why.contains("card readers"));
        assert!(rats[5].clan_why.contains("did not say how they connect"));
        // the family follows the bus, never the order of the list
        let mut rev = fleet.clone();
        rev.reverse();
        let mut back = crew(&rev);
        back.reverse();
        assert_eq!(back, rats);
    }

    #[test]
    fn no_two_drives_of_a_family_share_a_first_name() {
        let family: Vec<Drive> = (0..30)
            .map(|i| {
                with(|d| {
                    d.identity = format!("usb-{i}");
                    d.name = format!("Drive {i}");
                    d.bus = "USB".into();
                })
            })
            .collect();
        let rats = crew(&family);
        let firsts: Vec<&str> = rats.iter().map(|r| r.short_name.split(' ').find(|w| FIRST_NAMES.contains(w)).expect("a first name")).collect();
        let distinct: std::collections::BTreeSet<&&str> = firsts.iter().collect();
        assert_eq!(distinct.len(), 30, "thirty drives of one family, thirty first names: {firsts:?}");
    }

    #[test]
    fn no_two_drives_of_one_fleet_share_a_name_even_past_the_end_of_the_list() {
        let n = FIRST_NAMES.len();
        let many: Vec<Drive> = (0..n)
            .map(|i| {
                with(|d| {
                    d.identity = format!("disk-{i}");
                    d.name = "Cold Cuts".into();
                })
            })
            .collect();
        let names: std::collections::BTreeSet<String> = crew(&many).into_iter().map(|r| r.nickname).collect();
        assert_eq!(names.len(), many.len(), "every drive of one family and one nickname gets a different first name");
        let mut more = many.clone();
        more.push(with(|d| {
            d.identity = "extra".into();
            d.name = "Cold Cuts".into();
        }));
        assert!(crew(&more).iter().any(|r| r.nickname.ends_with(" Jr.")), "past the end a name gets a Jr.");
        assert!(crew(&[]).is_empty());
    }

    #[test]
    fn a_missing_or_odd_field_gives_a_neutral_rat_and_never_calm() {
        let blank = |f: fn(&mut Drive)| rat(&with(f));
        assert_eq!(blank(|d| d.verdict = String::new()).mood, Mood::Blank);
        assert_eq!(blank(|d| d.verdict = "SURPRISE".into()).mood, Mood::Blank);
        assert!(blank(|d| d.verdict = String::new()).why.contains("is missing; nothing here says the drive is fine"));
        assert_eq!(
            blank(|d| {
                d.verdict = "OK".into();
                d.used_percent = Some(f64::INFINITY);
            })
            .mood,
            Mood::Calm,
            "an unusable number is not a reading"
        );
        assert!(blank(|d| d.used_percent = Some(f64::NAN)).why.contains("space used not known"));
        assert_eq!(blank(|d| d.verdict = "ok".into()).mood, Mood::Calm, "the verdict's case is not a difference");
        // not a drive the suite lists as fine
        for v in ["", "OK ", "FINE", "NOT CONNECTED", "OFFLINE", "UNKNOWN"] {
            assert_ne!(blank(|d| d.verdict = "x".into()).mood, Mood::Calm, "{v}");
            let m = rat(&with(|d| d.verdict = v.into())).mood;
            assert!(m != Mood::Calm && m != Mood::Tight || v == "OK ", "{v:?} gave {m:?}");
        }
    }

    #[test]
    fn calm_is_only_ever_the_suites_own_ok_on_a_connected_drive() {
        let verdicts = ["OK", "WATCH", "STALE", "WARN", "FAILING", "ALERT", "OFFLINE", "NOT CONNECTED", "UNKNOWN", "", "Fine"];
        for v in verdicts {
            for connected in [true, false] {
                for used in [Some(10.0), Some(80.0), Some(84.0), Some(90.0), None] {
                    for expected in ["online", "offline", "any", ""] {
                        let r = rat(&with(|d| {
                            d.verdict = v.into();
                            d.connected = connected;
                            d.used_percent = used;
                            d.expected = expected.into();
                        }));
                        if matches!(r.mood, Mood::Calm | Mood::Tight) {
                            assert!(connected && v.eq_ignore_ascii_case("OK"), "{v} {connected} {used:?}");
                        }
                        if !connected {
                            assert!(matches!(r.mood, Mood::Missing | Mood::Away));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_text_states_facts_and_a_joke_and_never_coaches() {
        let banned = ["you", "your", "should", "must", "need to", "needs to", "remember", "don't", "do not", "consider", "try", "make sure", "please", "ought"];
        let mut seen: Vec<String> = Vec::new();
        for (_, d) in fixtures() {
            let r = rat(&d);
            seen.extend([r.story, r.why, r.vest_text.to_string(), r.mood_word.to_string(), r.role_word.to_string()]);
        }
        for kind in ["boot", "hdd", "ssd"] {
            for used in [Some(10.0), Some(79.5), Some(90.0), None] {
                for b in ["on", "off", ""] {
                    let r = rat(&with(|d| {
                        d.kind = kind.into();
                        d.used_percent = used;
                        d.bitlocker = b.into();
                    }));
                    seen.extend([r.story, r.why, r.vest_text.to_string()]);
                }
            }
        }
        seen.extend(FIRST_NAMES.iter().map(|n| n.to_string()));
        seen.extend(CLAN_SURNAMES.iter().map(|n| n.to_string()));
        seen.extend(all_nicks().iter().map(|w| w.to_string()));
        for kind in ["hdd", "ssd", ""] {
            for size in [None, Some(100.0), Some(1000.0), Some(2000.0)] {
                let r = rat(&with(|d| {
                    d.name = "Drive".into();
                    d.kind = kind.into();
                    d.size_gb = size;
                }));
                seen.extend([r.nickname, r.short_name, r.name_why, r.clan_why]);
            }
        }
        for t in &seen {
            let words: Vec<String> = t.to_lowercase().split(|c: char| !(c.is_alphanumeric() || c == '\'')).map(str::to_string).collect();
            let lower = t.to_lowercase();
            for b in banned {
                let hit = if b.contains(' ') { lower.contains(b) } else { words.iter().any(|w| w == b) };
                assert!(!hit, "{t:?} contains {b:?}");
            }
        }
        assert!(seen.len() > 40);
    }

    #[test]
    fn the_colour_family_is_the_verdicts_own_for_a_drive_with_a_problem_and_never_softer() {
        let family = |v: &str| rat(&with(|d| d.verdict = v.into())).family;
        assert_eq!(family("FAILING"), "failing");
        assert_eq!(family("ALERT"), "alert");
        assert_eq!(family("WARN"), "warn");
        assert_eq!(family("WATCH"), "watch");
        assert_eq!(family("STALE"), "stale");
        assert_eq!(family("OK"), "ok");
        assert_ne!(family("UNKNOWN"), "ok");
        assert_ne!(
            rat(&with(|d| {
                d.connected = false;
                d.verdict = "NOT CONNECTED".into();
            }))
            .family,
            "ok"
        );
    }

    #[test]
    fn the_look_follows_the_mood_and_the_role() {
        let panic = rat(&fixtures()[5].1);
        assert!(panic.look.sweat && panic.look.eyes == "wide" && panic.look.mouth == "open");
        let missing = rat(&fixtures()[6].1);
        assert!(missing.look.ghost && missing.look.question);
        assert!(rat(&with(|d| d.kind = "hdd".into())).look.zz, "a calm sleeper dozes");
        assert!(
            !rat(&with(|d| {
                d.kind = "hdd".into();
                d.verdict = "WARN".into();
            }))
            .look
            .zz
        );
        assert!(rat(&with(|d| d.used_percent = Some(80.0))).look.bag, "the hoarder carries the money bag");
        assert_eq!(rat(&with(|d| d.kind = "boot".into())).look.hat, "fedora");
        assert!(rat(&drive()).look.coat < 4);
    }
}
