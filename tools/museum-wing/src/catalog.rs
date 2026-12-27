//! Reads ES-DE's own files (gamelists, media, systems) without ever writing to them.
//! Two homes can be read: the PC's ES-DE (games here can be played) and the handheld card's
//! (shown in the museum, played on the Handheld). Gamelists are never mixed on disk; the
//! museum only merges them in memory.

use crate::consoles::{self, Console};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Home {
    /// The PC's ES-DE: launch files live on this PC.
    Pc,
    /// The handheld card's ES-DE: the games live on the handheld.
    Handheld,
}

#[derive(Clone, Debug, Default)]
pub struct Game {
    pub name: String,
    pub desc: String,
    pub year: Option<u16>,
    pub developer: String,
    pub publisher: String,
    pub genre: String,
    pub players: String,
    pub system: String,
    /// The launch file on this PC (PC home only).
    pub rom: Option<PathBuf>,
    pub art: Option<PathBuf>,
    pub on_pc: bool,
    pub on_handheld: bool,
    /// Marked as a favourite in ES-DE (either home).
    pub favorite: bool,
    /// Times ES-DE started it (both homes added).
    pub playcount: u32,
    /// Last time ES-DE started it, "2026-10-20".
    pub lastplayed: Option<String>,
    /// Where it sits on the handheld card, "gba/Pokemon Emerald (USA).gba".
    pub handheld_file: Option<String>,
}

/// "20261020T120108" to "2026-10-20".
pub fn parse_day(s: &str) -> Option<String> {
    let d = s.get(0..8)?;
    if !d.bytes().all(|b| b.is_ascii_digit()) || parse_year(d).is_none() {
        return None;
    }
    Some(format!("{}-{}-{}", &d[0..4], &d[4..6], &d[6..8]))
}

#[derive(Clone, Debug)]
pub struct Wing {
    pub console: &'static Console,
    pub games: Vec<Game>,
    /// Plaque text: the console's blurb, or the offline-Wikipedia opening when cached.
    pub plaque: String,
    pub plaque_source: String,
}

/// One ES-DE home folder (the folder holding `gamelists`, `downloaded_media`, `settings`).
#[derive(Clone, Debug)]
pub struct HomeDir {
    pub kind: Home,
    pub dir: PathBuf,
}

/// Turns `<releasedate>20191108T000000</releasedate>` into 2019.
pub fn parse_year(s: &str) -> Option<u16> {
    let y: u16 = s.get(0..4)?.parse().ok()?;
    (1970..=2100).contains(&y).then_some(y)
}

/// Name used to merge the same game from two homes: lower case, letters and digits only.
pub fn merge_key(name: &str) -> String {
    fold_ascii(name).chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase()
}

/// The pixel font is ASCII; accented letters become their plain form, other symbols drop.
pub fn fold_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let m = match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => "a",
            'Á' | 'À' | 'Â' | 'Ä' | 'Ã' | 'Å' => "A",
            'é' | 'è' | 'ê' | 'ë' => "e",
            'É' | 'È' | 'Ê' | 'Ë' => "E",
            'í' | 'ì' | 'î' | 'ï' => "i",
            'Í' | 'Ì' | 'Î' | 'Ï' => "I",
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' => "o",
            'Ó' | 'Ò' | 'Ô' | 'Ö' | 'Õ' | 'Ø' => "O",
            'ú' | 'ù' | 'û' | 'ü' => "u",
            'Ú' | 'Ù' | 'Û' | 'Ü' => "U",
            'ñ' => "n",
            'Ñ' => "N",
            'ç' => "c",
            'Ç' => "C",
            'ß' => "ss",
            '’' | '‘' | '´' => "'",
            '“' | '”' => "\"",
            '–' | '—' => "-",
            '…' => "...",
            '×' => "x",
            '\t' | '\r' => " ",
            '\n' => "\n",
            c if c.is_ascii() && !c.is_ascii_control() => {
                out.push(c);
                continue;
            }
            _ => "",
        };
        out.push_str(m);
    }
    out
}

/// Reads ES-DE's `ROMDirectory` setting (empty means ES-DE's default `<home>\ROMs`).
fn rom_directory(home: &Path) -> PathBuf {
    let settings = home.join("settings").join("es_settings.xml");
    if let Ok(text) = fs::read_to_string(&settings) {
        for line in text.lines() {
            if line.contains("name=\"ROMDirectory\"")
                && let Some(v) = attr(line, "value")
                    && !v.is_empty() {
                        return PathBuf::from(v);
                    }
        }
    }
    home.join("ROMs")
}

fn attr<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("{key}=\"");
    let start = line.find(&pat)? + pat.len();
    let end = line[start..].find('"')? + start;
    Some(&line[start..end])
}

/// System folder overrides and launch commands from `custom_systems/es_systems.xml`.
#[derive(Clone, Debug, Default)]
pub struct CustomSystems {
    pub paths: BTreeMap<String, PathBuf>,
    /// Every `<command>` of a system, in file order (ES-DE allows several).
    pub commands: BTreeMap<String, Vec<String>>,
}

/// Fills ES-DE's path variables: `%ROMPATH%` (the ROMs folder) and `%ESPATH%` (the home).
pub fn expand_es_path(raw: &str, home: &Path) -> PathBuf {
    let roms = rom_directory(home);
    let s = raw.replace("%ROMPATH%", &roms.to_string_lossy()).replace("%ESPATH%", &home.to_string_lossy());
    PathBuf::from(s.replace('/', "\\"))
}

pub fn read_custom_systems(home: &Path) -> CustomSystems {
    let mut out = CustomSystems::default();
    let Ok(text) = fs::read_to_string(home.join("custom_systems").join("es_systems.xml")) else {
        return out;
    };
    let Ok(doc) = roxmltree::Document::parse(&text) else {
        return out;
    };
    for sys in doc.descendants().filter(|n| n.has_tag_name("system")) {
        let child = |tag: &str| sys.children().find(|n| n.has_tag_name(tag)).and_then(|n| n.text()).map(str::trim);
        let Some(name) = child("name") else { continue };
        if let Some(p) = child("path") {
            out.paths.insert(name.to_ascii_lowercase(), expand_es_path(p, home));
        }
        let cmds: Vec<String> = sys.children().filter(|n| n.has_tag_name("command")).filter_map(|n| n.text()).map(|t| t.trim().to_string()).collect();
        if !cmds.is_empty() {
            out.commands.insert(name.to_ascii_lowercase(), cmds);
        }
    }
    out
}

/// ES-DE puts an `<alternativeEmulator>` element before `<gameList>` when a system uses a
/// non-default emulator, so the file has two top-level elements. Wrap them in one root.
fn wrap_roots(xml: &str) -> String {
    let body = match xml.find("?>") {
        Some(i) if xml.trim_start().starts_with("<?xml") => &xml[i + 2..],
        _ => xml,
    };
    format!("<museumroot>{body}</museumroot>")
}

/// Parses one gamelist.xml. Hidden games are skipped.
pub fn parse_gamelist(xml: &str, system: &str) -> Vec<Game> {
    let wrapped;
    let doc = match roxmltree::Document::parse(xml) {
        Ok(d) => d,
        Err(_) => {
            wrapped = wrap_roots(xml);
            match roxmltree::Document::parse(&wrapped) {
                Ok(d) => d,
                Err(_) => return Vec::new(),
            }
        }
    };
    let mut games = Vec::new();
    for g in doc.descendants().filter(|n| n.has_tag_name("game")) {
        let get = |tag: &str| {
            g.children().find(|n| n.has_tag_name(tag)).and_then(|n| n.text()).map(|t| t.trim().to_string()).unwrap_or_default()
        };
        if get("hidden").eq_ignore_ascii_case("true") {
            continue;
        }
        let path = get("path");
        // Fold first: a title in another script folds to nothing, so fall back to the
        // file name, then to a plain label.
        let stem = Path::new(&path).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let name = [get("name"), stem]
            .iter()
            .map(|n| fold_ascii(n).trim().to_string())
            .find(|n| n.chars().any(|c| c.is_ascii_alphanumeric()))
            .unwrap_or_else(|| "Untitled".to_string());
        if path.is_empty() && name == "Untitled" {
            continue;
        }
        games.push(Game {
            name,
            desc: fold_ascii(&get("desc")),
            year: parse_year(&get("releasedate")),
            developer: fold_ascii(&get("developer")),
            publisher: fold_ascii(&get("publisher")),
            genre: fold_ascii(&get("genre")),
            players: get("players"),
            system: system.to_string(),
            // `path` is relative to the system folder; resolved by the caller.
            rom: (!path.is_empty()).then(|| PathBuf::from(path)),
            art: None,
            on_pc: false,
            on_handheld: false,
            favorite: get("favorite").eq_ignore_ascii_case("true"),
            playcount: get("playcount").parse().unwrap_or(0),
            lastplayed: parse_day(&get("lastplayed")),
            handheld_file: None,
        });
    }
    games
}

const ART_FOLDERS: &[&str] = &["covers", "miximages", "titlescreens", "screenshots"];
const ART_EXT: &[&str] = &["png", "jpg", "jpeg"];

/// Finds the best picture ES-DE scraped for a launch file: a cover first.
/// ES-DE mirrors sub-folders: art for `./sub/Game.nsp` is `covers/sub/Game.png`.
pub fn find_art(media_dir: &Path, system: &str, rom_rel: &Path) -> Option<PathBuf> {
    let s = rom_rel.to_string_lossy().replace('\\', "/");
    let s = s.strip_prefix("./").unwrap_or(&s);
    if s.starts_with('/') || s.contains(':') || s.split('/').any(|p| p == "..") {
        return None;
    }
    let rel = Path::new(s);
    let stem = rel.file_stem()?.to_string_lossy().to_string();
    let sub = rel.parent().map(Path::to_path_buf).unwrap_or_default();
    for folder in ART_FOLDERS {
        for ext in ART_EXT {
            let p = media_dir.join(system).join(folder).join(&sub).join(format!("{stem}.{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Joins `./Game.nsp` onto the system folder; refuses anything that climbs out of it.
pub fn resolve_rom(system_dir: &Path, rel: &Path) -> Option<PathBuf> {
    let s = rel.to_string_lossy().replace('\\', "/");
    let s = s.strip_prefix("./").unwrap_or(&s);
    if s.is_empty() || s.starts_with('/') || s.split('/').any(|part| part == "..") || Path::new(s).is_absolute() || s.contains(':') {
        return None;
    }
    Some(system_dir.join(s))
}

/// The folder ES-DE reads a system's games from in a home.
pub fn system_dir(home: &Path, system: &str) -> PathBuf {
    let custom = read_custom_systems(home);
    custom.paths.get(&system.to_ascii_lowercase()).cloned().unwrap_or_else(|| rom_directory(home).join(system))
}

/// Which (home, system) lists an entry was filled from. The same name twice in ONE list
/// means two different games (keep both). The same name in another list (the handheld card,
/// or a Steam link next to a desktop shortcut) is the same game reached another way.
type Seen = Vec<String>;

/// Reads every home and builds the wings, in console order. Wings with no games are kept
/// out, so the museum only shows what is really in the collection.
pub fn load(homes: &[HomeDir]) -> Vec<Wing> {
    let mut by_console: BTreeMap<&'static str, BTreeMap<String, (Game, Seen)>> = BTreeMap::new();
    for home in homes {
        let gamelists = home.dir.join("gamelists");
        let media = home.dir.join("downloaded_media");
        let custom = read_custom_systems(&home.dir);
        let roms = rom_directory(&home.dir);
        let Ok(rd) = fs::read_dir(&gamelists) else { continue };
        let mut systems: Vec<String> = rd.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().to_string()).collect();
        systems.sort();
        for system in systems {
            let Some(console) = consoles::for_system(&system) else { continue };
            let Ok(xml) = fs::read_to_string(gamelists.join(&system).join("gamelist.xml")) else { continue };
            let system_dir = custom.paths.get(&system.to_ascii_lowercase()).cloned().unwrap_or_else(|| roms.join(&system));
            for mut g in parse_gamelist(&xml, &system) {
                let rel = g.rom.take();
                if let Some(rel) = &rel {
                    g.art = find_art(&media, &system, rel);
                    if home.kind == Home::Pc {
                        g.rom = resolve_rom(&system_dir, rel);
                    }
                }
                match home.kind {
                    Home::Pc => g.on_pc = true,
                    Home::Handheld => {
                        g.on_handheld = true;
                        g.handheld_file = rel.as_ref().map(|r| format!("{system}/{}", r.to_string_lossy().trim_start_matches("./").replace('\\', "/")));
                    }
                }
                let here = format!("{:?}:{}", home.kind, system.to_ascii_lowercase());
                let base = merge_key(&g.name);
                let shelf = by_console.entry(console.id).or_default();
                // The first entry under this name that this home has not filled yet.
                let mut n = 0;
                loop {
                    let key = if n == 0 { base.clone() } else { format!("{base}~{n}") };
                    match shelf.get_mut(&key) {
                        Some((existing, seen)) if !seen.contains(&here) => {
                            merge_into(existing, g);
                            seen.push(here);
                            break;
                        }
                        Some(_) => n += 1,
                        None => {
                            shelf.insert(key, (g, vec![here]));
                            break;
                        }
                    }
                }
            }
        }
    }
    consoles::CONSOLES
        .iter()
        .filter_map(|c| {
            let games: Vec<Game> = by_console.remove(c.id)?.into_values().map(|(g, _)| g).collect();
            (!games.is_empty()).then(|| Wing { console: c, games, plaque: c.blurb.to_string(), plaque_source: "Museum notes".into() })
        })
        .collect()
}

/// The same game found in both homes: keep the PC launch file, fill gaps from the other.
fn merge_into(a: &mut Game, b: Game) {
    a.on_pc |= b.on_pc;
    a.on_handheld |= b.on_handheld;
    if a.rom.is_none() && b.rom.is_some() {
        // The launch file and its system travel together.
        a.rom = b.rom;
        a.system = b.system;
    }
    if a.art.is_none() {
        a.art = b.art;
    }
    for (x, y) in [(&mut a.desc, b.desc), (&mut a.developer, b.developer), (&mut a.publisher, b.publisher), (&mut a.genre, b.genre), (&mut a.players, b.players)] {
        if x.is_empty() {
            *x = y;
        }
    }
    if a.year.is_none() {
        a.year = b.year;
    }
    a.favorite |= b.favorite;
    // The card's gamelist may have been copied from the PC's, so adding would count the
    // same plays twice; the larger count is the safe reading.
    a.playcount = a.playcount.max(b.playcount);
    if b.lastplayed > a.lastplayed {
        a.lastplayed = b.lastplayed;
    }
    if a.handheld_file.is_none() {
        a.handheld_file = b.handheld_file;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0"?>
<gameList>
  <game><path>./Celeste [01002B30028F6000][v0].nsp</path><name>Celeste</name><releasedate>20180125T000000</releasedate><developer>Maddy Makes Games</developer><players>1</players></game>
  <game><path>./Hidden.nsp</path><name>Hidden</name><hidden>true</hidden></game>
  <game><path>./Pokémon Émerald.gba</path><name>Pokémon Emerald</name><desc>Line one
line two</desc></game>
  <game><path>./NoName (USA).chd</path></game>
</gameList>"#;

    #[test]
    fn parses_games_and_skips_hidden() {
        let g = parse_gamelist(XML, "switch");
        let names: Vec<_> = g.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Celeste", "Pokemon Emerald", "NoName (USA)"]);
        assert_eq!(g[0].year, Some(2018));
        assert_eq!(g[0].developer, "Maddy Makes Games");
        assert!(g[1].desc.contains('\n'));
    }

    #[test]
    fn alternative_emulator_block_is_tolerated() {
        let xml = "<?xml version=\"1.0\"?>\n<alternativeEmulator>\n\t<label>DuckStation (Standalone)</label>\n</alternativeEmulator>\n<gameList>\n<game><path>./Apocalypse (USA).chd</path><name>Apocalypse</name></game>\n</gameList>\n";
        let g = parse_gamelist(xml, "psx");
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].name, "Apocalypse");
    }

    #[test]
    fn titles_in_other_scripts_fall_back_to_the_file_name() {
        let xml = "<gameList><game><path>./Touhou Kaeizuka.iso</path><name>東方花映塚</name></game><game><path>./東方.iso</path><name>東方</name></game></gameList>";
        let g = parse_gamelist(xml, "psx");
        assert_eq!(g[0].name, "Touhou Kaeizuka");
        assert_eq!(g[1].name, "Untitled");
    }

    #[test]
    fn same_name_twice_in_one_home_stays_two_games() {
        let tmp = std::env::temp_dir().join(format!("museum-dupe-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("gamelists/windows")).unwrap();
        fs::write(tmp.join("gamelists/windows/gamelist.xml"), "<gameList><game><path>./Doom.lnk</path><name>Doom</name></game><game><path>./DOOM 2016.lnk</path><name>DOOM</name></game></gameList>").unwrap();
        fs::create_dir_all(tmp.join("gamelists/steam")).unwrap();
        fs::write(tmp.join("gamelists/steam/gamelist.xml"), "<gameList><game><path>./Doom.url</path><name>Doom</name></game></gameList>").unwrap();
        let wings = load(&[HomeDir { kind: Home::Pc, dir: tmp.clone() }]);
        assert_eq!(wings[0].games.len(), 2, "Doom (shortcut + Steam link) is one game, DOOM 2016 another");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rompath_variables_expand() {
        let home = Path::new(r"C:\ES");
        assert_eq!(expand_es_path("%ROMPATH%/switch", home), PathBuf::from(r"C:\ES\ROMs\switch"));
        assert_eq!(expand_es_path("%ESPATH%/x", home), PathBuf::from(r"C:\ES\x"));
    }

    #[test]
    fn art_in_subfolders_is_found() {
        let tmp = std::env::temp_dir().join(format!("museum-art-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("gba/covers/sub")).unwrap();
        fs::write(tmp.join("gba/covers/sub/Game.png"), b"x").unwrap();
        assert_eq!(find_art(&tmp, "gba", Path::new("./sub/Game.gba")), Some(tmp.join("gba/covers/sub/Game.png")));
        assert_eq!(find_art(&tmp, "gba", Path::new("./Game.gba")), None);
        assert_eq!(find_art(&tmp, "gba", Path::new("../x/Game.gba")), None);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn play_history_is_read() {
        let xml = "<gameList><game><path>./A.nsp</path><name>A</name><favorite>true</favorite><playcount>3</playcount><lastplayed>20261020T120108</lastplayed></game><game><path>./B.nsp</path><name>B</name><lastplayed>not a date</lastplayed></game></gameList>";
        let g = parse_gamelist(xml, "switch");
        assert!(g[0].favorite);
        assert_eq!(g[0].playcount, 3);
        assert_eq!(g[0].lastplayed.as_deref(), Some("2026-10-20"));
        assert!(!g[1].favorite);
        assert_eq!(g[1].lastplayed, None);
        assert_eq!(parse_day("20261020T1"), Some("2026-10-20".into()));
        assert_eq!(parse_day("2026"), None);
    }

    #[test]
    fn broken_xml_gives_no_games_not_a_panic() {
        assert!(parse_gamelist("<gameList><game>", "gba").is_empty());
    }

    #[test]
    fn year_parsing() {
        assert_eq!(parse_year("20191108T000000"), Some(2019));
        assert_eq!(parse_year("19"), None);
        assert_eq!(parse_year("0000"), None);
        assert_eq!(parse_year(""), None);
    }

    #[test]
    fn rom_paths_cannot_escape_the_system_folder() {
        let base = Path::new(r"D:\ROMs\switch");
        assert_eq!(resolve_rom(base, Path::new("./Celeste.nsp")).unwrap(), base.join("Celeste.nsp"));
        assert!(resolve_rom(base, Path::new("../secret.nsp")).is_none());
        assert!(resolve_rom(base, Path::new("./a/../../x")).is_none());
        assert!(resolve_rom(base, Path::new(r"C:\Windows\x.exe")).is_none());
        assert!(resolve_rom(base, Path::new("")).is_none());
        assert!(resolve_rom(base, Path::new(r"\Windows\x.lnk")).is_none(), "rooted path");
        assert!(resolve_rom(base, Path::new("/Windows/x.lnk")).is_none(), "rooted path");
    }

    #[test]
    fn folding_keeps_the_font_ascii() {
        assert_eq!(fold_ascii("Pokémon — Ñu’s"), "Pokemon - Nu's");
        assert!(fold_ascii("日本 Game").is_ascii());
        assert_eq!(merge_key("Pokémon: Let's Go, Eevee!"), merge_key("pokemon lets go eevee"));
    }

    #[test]
    fn load_merges_homes_and_keeps_pc_launch_file() {
        let tmp = std::env::temp_dir().join(format!("museum-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let pc = tmp.join("pc");
        let handheld = tmp.join("handheld");
        for (home, body) in [(&pc, "<gameList><game><path>./Celeste.nsp</path><name>Celeste</name></game></gameList>"), (&handheld, "<gameList><game><path>./Celeste.nsp</path><name>Celeste</name><desc>Climb.</desc></game><game><path>./Hades.nsp</path><name>Hades</name></game></gameList>")] {
            fs::create_dir_all(home.join("gamelists/switch")).unwrap();
            fs::write(home.join("gamelists/switch/gamelist.xml"), body).unwrap();
        }
        fs::create_dir_all(handheld.join("downloaded_media/switch/covers")).unwrap();
        fs::write(handheld.join("downloaded_media/switch/covers/Hades.png"), b"x").unwrap();
        fs::create_dir_all(handheld.join("gamelists/atari2600")).unwrap();
        fs::write(handheld.join("gamelists/atari2600/gamelist.xml"), "<gameList><game><path>./P.a26</path><name>Pitfall</name></game></gameList>").unwrap();

        let wings = load(&[HomeDir { kind: Home::Pc, dir: pc.clone() }, HomeDir { kind: Home::Handheld, dir: handheld.clone() }]);
        assert_eq!(wings.len(), 1, "unknown systems are left out");
        let w = &wings[0];
        assert_eq!(w.console.id, "switch");
        assert_eq!(w.games.len(), 2);
        let celeste = w.games.iter().find(|g| g.name == "Celeste").unwrap();
        assert!(celeste.on_pc && celeste.on_handheld);
        assert_eq!(celeste.desc, "Climb.");
        assert_eq!(celeste.rom.as_deref(), Some(pc.join("ROMs/switch/Celeste.nsp").as_path()));
        let hades = w.games.iter().find(|g| g.name == "Hades").unwrap();
        assert!(!hades.on_pc && hades.on_handheld);
        assert!(hades.rom.is_none(), "handheld-only games have no launch file on this PC");
        assert!(hades.art.is_some());
        let _ = fs::remove_dir_all(&tmp);
    }
}
