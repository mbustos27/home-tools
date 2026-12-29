//! Static game data from CommunityDragon: Riot's recommended rune pages and
//! the names of champions, runes and summoner spells. Cached on disk, fetched
//! at most once a day, and a stale copy is used when the fetch fails.

use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

pub const BASE_URL: &str = "https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default/v1/";
pub const FILES: [&str; 5] = [
    "champion-rune-recommendations.json",
    "champion-summary.json",
    "perks.json",
    "perkstyles.json",
    "summoner-spells.json",
];
const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
pub const SUMMONERS_RIFT: i64 = 11;

/// One recommended page. There are about two thousand of these in memory
/// while the client is open, so the lists are boxed slices: exactly as
/// long as their content, with no spare room.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Rec {
    #[serde(default)]
    pub position: Box<str>,
    #[serde(default)]
    pub map_id: i64,
    #[serde(default)]
    pub is_default_position: bool,
    #[serde(default)]
    pub perk_ids: Box<[i64]>,
    #[serde(default)]
    pub primary_perk_style_id: i64,
    #[serde(default)]
    pub secondary_perk_style_id: i64,
    #[serde(default)]
    pub summoner_spell_ids: Box<[i64]>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawChampion {
    champion_id: i64,
    #[serde(default)]
    rune_recommendations: Vec<Rec>,
}

#[derive(Deserialize)]
struct Named {
    id: i64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    alias: String,
    /// Where the icon is, as the game data says it. Checked when used.
    #[serde(default, rename = "iconPath")]
    icon_path: String,
}

#[derive(Deserialize)]
struct Styles {
    styles: Vec<Named>,
}

#[derive(Default)]
pub struct Statics {
    recs: HashMap<i64, Vec<Rec>>,
    champions: HashMap<i64, String>,
    aliases: HashMap<i64, String>,
    perks: HashMap<i64, String>,
    styles: HashMap<i64, String>,
    spells: HashMap<i64, String>,
    /// Icon paths of runes, rune styles and summoner spells, by id.
    perk_icons: HashMap<i64, String>,
    style_icons: HashMap<i64, String>,
    spell_icons: HashMap<i64, String>,
}

/// What is kept of one of the five files. Each file is read into this
/// once and its text is let go at once, so the texts and what is read from
/// them are never all in memory together.
enum Part {
    Recs(Vec<RawChampion>),
    Names(Vec<Named>),
}

impl Part {
    fn len(&self) -> usize {
        match self {
            Part::Recs(list) => list.len(),
            Part::Names(list) => list.len(),
        }
    }

    fn recs(self) -> Vec<RawChampion> {
        match self {
            Part::Recs(list) => list,
            Part::Names(_) => Vec::new(),
        }
    }

    fn names(self) -> Vec<Named> {
        match self {
            Part::Names(list) => list,
            Part::Recs(_) => Vec::new(),
        }
    }
}

/// What each of [`FILES`] holds, for error messages.
#[cfg(test)]
const WHAT: [&str; 5] = ["rune recommendations", "champions", "runes", "rune styles", "summoner spells"];

/// Reads file number `index` of [`FILES`]. Fields that are not used
/// (descriptions, tooltips and the like) are skipped, never kept.
fn parse(index: usize, text: &str) -> Result<Part, serde_json::Error> {
    Ok(match index {
        0 => Part::Recs(serde_json::from_str(text)?),
        3 => Part::Names(serde_json::from_str::<Styles>(text)?.styles),
        _ => Part::Names(serde_json::from_str(text)?),
    })
}

fn names(list: &[Named]) -> HashMap<i64, String> {
    list.iter().map(|n| (n.id, n.name.clone())).collect()
}

fn icons(list: Vec<Named>) -> HashMap<i64, String> {
    list.into_iter().filter(|n| !n.icon_path.is_empty()).map(|n| (n.id, n.icon_path)).collect()
}

fn name_of(map: &HashMap<i64, String>, id: i64) -> String {
    map.get(&id).cloned().unwrap_or_else(|| format!("#{id}"))
}

impl Statics {
    /// `texts` in the order of [`FILES`].
    #[cfg(test)]
    pub fn from_json(texts: &[String; 5]) -> Result<Statics, String> {
        let mut parts = Vec::with_capacity(texts.len());
        for (i, text) in texts.iter().enumerate() {
            parts.push(parse(i, text).map_err(|e| format!("{}: {e}", WHAT[i]))?);
        }
        Ok(Statics::from_parts(parts))
    }

    /// `parts` in the order of [`FILES`].
    fn from_parts(parts: Vec<Part>) -> Statics {
        let mut parts = parts.into_iter();
        let mut next = || parts.next();
        let raw = next().map(Part::recs).unwrap_or_default();
        let [champion_list, perks, styles, spells] = [(); 4].map(|()| next().map(Part::names).unwrap_or_default());
        Statics {
            aliases: champion_list.iter().map(|n| (n.id, n.alias.to_ascii_lowercase())).collect(),
            recs: raw.into_iter().map(|c| (c.champion_id, c.rune_recommendations)).collect(),
            champions: names(&champion_list),
            perks: names(&perks),
            styles: names(&styles),
            spells: names(&spells),
            perk_icons: icons(perks),
            style_icons: icons(styles),
            spell_icons: icons(spells),
        }
    }

    pub fn champion(&self, id: i64) -> String {
        name_of(&self.champions, id)
    }
    /// The champion's name, or None for an id the files do not list.
    pub fn champion_known(&self, id: i64) -> Option<&str> {
        self.champions.get(&id).map(String::as_str)
    }
    /// The lowercase short name used in web addresses; letters and digits only.
    pub fn alias(&self, id: i64) -> Option<String> {
        self.aliases.get(&id).filter(|a| !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric())).cloned()
    }
    pub fn perk(&self, id: i64) -> String {
        name_of(&self.perks, id)
    }
    pub fn style(&self, id: i64) -> String {
        name_of(&self.styles, id)
    }
    pub fn spell(&self, id: i64) -> String {
        name_of(&self.spells, id)
    }
    /// The `iconPath` of a rune, as the game data has it.
    pub fn perk_icon(&self, id: i64) -> Option<&str> {
        self.perk_icons.get(&id).map(String::as_str)
    }
    pub fn style_icon(&self, id: i64) -> Option<&str> {
        self.style_icons.get(&id).map(String::as_str)
    }
    pub fn spell_icon(&self, id: i64) -> Option<&str> {
        self.spell_icons.get(&id).map(String::as_str)
    }

    /// Riot's recommended pages for a champion on a map and position.
    /// Falls back: unknown map → Summoner's Rift; no page for the position →
    /// the champion's default position; still none → every page for the map.
    pub fn pick(&self, champion: i64, map: i64, position: &str) -> Vec<&Rec> {
        let Some(all) = self.recs.get(&champion) else { return Vec::new() };
        let map = if all.iter().any(|r| r.map_id == map) { map } else { SUMMONERS_RIFT };
        let on_map: Vec<&Rec> = all.iter().filter(|r| r.map_id == map).collect();
        let position = position.to_ascii_uppercase();
        let mut chosen: Vec<&Rec> = Vec::new();
        if !position.is_empty() {
            chosen = on_map.iter().copied().filter(|r| *r.position == *position).collect();
        }
        if chosen.is_empty() {
            chosen = on_map.iter().copied().filter(|r| r.is_default_position).collect();
        }
        if chosen.is_empty() {
            chosen = on_map;
        }
        let mut seen: Vec<&[i64]> = Vec::new();
        chosen.retain(|r| {
            if seen.contains(&&*r.perk_ids) {
                false
            } else {
                seen.push(&r.perk_ids);
                true
            }
        });
        chosen
    }
}

/// Reads `text` as file number `index` of [`FILES`]: it must have the
/// expected JSON shape and not be empty. A cut-off or garbage answer fails
/// here.
fn checked(index: usize, text: &str) -> Result<Part, String> {
    let part = parse(index, text).map_err(|e| format!("not the expected data: {e}"))?;
    if part.len() == 0 {
        return Err("the file is empty".to_string());
    }
    Ok(part)
}

/// Writes to a temporary file in the same folder, then renames it over the
/// real one, so a crash never leaves a half-written cache file. The file's
/// time is set to `now`, the moment it was fetched.
fn write_cache(path: &Path, text: &str, now: SystemTime) -> std::io::Result<()> {
    use std::io::Write;
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = std::path::PathBuf::from(temp);
    let written = (|| {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(text.as_bytes())?;
        let _ = file.set_modified(now);
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

/// Reads the five files from `dir`, fetching any that is missing, older than
/// a day, dated in the future or unreadable. A fetched file is checked before
/// it is saved; a failed or invalid fetch falls back to the stale copy if
/// there is a good one.
pub fn load_or_fetch(dir: &Path, now: SystemTime, fetch: &dyn Fn(&str) -> Result<String, String>) -> Result<Statics, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create the cache folder: {e}"))?;
    let mut parts = Vec::with_capacity(FILES.len());
    for (i, file) in FILES.iter().enumerate() {
        let path = dir.join(file);
        // A time in the future (clock change, copied file) is not trusted.
        let fresh = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .map(|t| now.duration_since(t).map(|age| age < MAX_AGE).unwrap_or(false))
            .unwrap_or(false);
        // The text is let go as soon as it is read into what is kept.
        let cached = || std::fs::read_to_string(&path).ok().and_then(|text| checked(i, &text).ok());
        let part = match if fresh { cached() } else { None } {
            Some(part) => part,
            None => match fetch(file).and_then(|text| checked(i, &text).map(|part| (part, text))) {
                Ok((part, text)) => {
                    let _ = write_cache(&path, &text, now);
                    part
                }
                Err(e) => cached().ok_or(format!("could not get {file}: {e}"))?,
            },
        };
        parts.push(part);
    }
    Ok(Statics::from_parts(parts))
}

/// Fetches one file from CommunityDragon. No key, no account, no user data.
pub fn fetch_file(file: &str) -> Result<String, String> {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(20)))
        .input_buffer_size(crate::lcu::INPUT_BUFFER)
        .output_buffer_size(crate::lcu::OUTPUT_BUFFER)
        .user_agent(concat!("lane-check/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let mut response = agent.get(&format!("{BASE_URL}{file}")).call().map_err(|e| e.to_string())?;
    response.body_mut().read_to_string().map_err(|e| e.to_string())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::Cell;

    pub fn sample_texts() -> [String; 5] {
        [
            r#"[{"championId":266,"isOverride":false,"runeRecommendations":[
                {"position":"NONE","mapId":12,"isDefaultPosition":true,"perkIds":[8010,9111],"primaryPerkStyleId":8000,"secondaryPerkStyleId":8400,"summonerSpellIds":[4,32]},
                {"position":"JUNGLE","mapId":11,"isDefaultPosition":false,"perkIds":[8010,8347],"primaryPerkStyleId":8000,"secondaryPerkStyleId":8300,"summonerSpellIds":[4,11]},
                {"position":"TOP","mapId":11,"isDefaultPosition":true,"perkIds":[8010,8473],"primaryPerkStyleId":8000,"secondaryPerkStyleId":8400,"summonerSpellIds":[4,14]},
                {"position":"TOP","mapId":11,"isDefaultPosition":true,"perkIds":[8010,8473],"primaryPerkStyleId":8000,"secondaryPerkStyleId":8400,"summonerSpellIds":[4,14]},
                {"position":"TOP","mapId":11,"isDefaultPosition":true,"perkIds":[8010,8139],"primaryPerkStyleId":8000,"secondaryPerkStyleId":8100,"summonerSpellIds":[4,14]}]}]"#
                .to_string(),
            r#"[{"id":-1,"name":"None"},{"id":266,"name":"Aatrox","alias":"Aatrox"}]"#.to_string(),
            r#"[{"id":8010,"name":"Conqueror","tooltip":"x","iconPath":"/lol-game-data/assets/v1/perk-images/Styles/Precision/Conqueror/Conqueror.png"},{"id":8473,"name":"Bone Plating"}]"#.to_string(),
            r#"{"schemaVersion":2,"styles":[{"id":8000,"name":"Precision","iconPath":"/lol-game-data/assets/v1/perk-images/Styles/7201_Precision.png"},{"id":8400,"name":"Resolve"}]}"#.to_string(),
            r#"[{"id":4,"name":"Flash","iconPath":"/lol-game-data/assets/DATA/Spells/Icons2D/Summoner_flash.png"},{"id":14,"name":"Ignite","iconPath":"../../evil"}]"#.to_string(),
        ]
    }

    pub fn sample() -> Statics {
        Statics::from_json(&sample_texts()).unwrap()
    }

    #[test]
    fn names_resolve_and_unknown_ids_show_the_number() {
        let s = sample();
        assert_eq!(s.champion(266), "Aatrox");
        assert_eq!(s.perk(8010), "Conqueror");
        assert_eq!(s.style(8400), "Resolve");
        assert_eq!(s.spell(14), "Ignite");
        assert_eq!(s.perk(1), "#1");
        assert_eq!((s.champion_known(266), s.champion_known(1)), (Some("Aatrox"), None));
    }

    #[test]
    fn icon_paths_are_kept_by_id_for_runes_styles_and_spells() {
        let s = sample();
        assert_eq!(s.perk_icon(8010), Some("/lol-game-data/assets/v1/perk-images/Styles/Precision/Conqueror/Conqueror.png"));
        assert_eq!(s.style_icon(8000), Some("/lol-game-data/assets/v1/perk-images/Styles/7201_Precision.png"));
        assert_eq!(s.spell_icon(4), Some("/lol-game-data/assets/DATA/Spells/Icons2D/Summoner_flash.png"));
        // No path in the data, or an unknown id: none. A rune id is not a spell id.
        assert_eq!(s.perk_icon(8473), None);
        assert_eq!(s.style_icon(8400), None);
        assert_eq!(s.spell_icon(8010), None);
        assert_eq!(s.perk_icon(4), None);
        // Stored as the data has it; a bad path is refused where it is used.
        assert_eq!(s.spell_icon(14), Some("../../evil"));
        assert_eq!(crate::images::asset_url(s.spell_icon(14).unwrap()), None);
    }

    #[test]
    fn pick_matches_position_and_drops_duplicates() {
        let s = sample();
        let top = s.pick(266, 11, "top");
        assert_eq!(top.len(), 2);
        assert_eq!(*top[0].perk_ids, [8010, 8473]);
        let jungle = s.pick(266, 11, "JUNGLE");
        assert_eq!(jungle.len(), 1);
        assert_eq!(*jungle[0].summoner_spell_ids, [4, 11]);
    }

    #[test]
    fn pick_falls_back() {
        let s = sample();
        // No position, or a position with no page: the default position.
        assert_eq!(s.pick(266, 11, "").len(), 2);
        assert_eq!(&*s.pick(266, 11, "utility")[0].position, "TOP");
        // ARAM has its own pages; an unknown map uses Summoner's Rift.
        assert_eq!(s.pick(266, 12, "")[0].map_id, 12);
        assert_eq!(s.pick(266, 30, "top")[0].map_id, 11);
        // Unknown champion: nothing.
        assert!(s.pick(999, 11, "top").is_empty());
    }

    #[test]
    fn bad_json_is_an_error_that_names_the_file() {
        for (i, what) in WHAT.iter().enumerate() {
            let mut texts = sample_texts();
            texts[i] = "not json".to_string();
            let error = Statics::from_json(&texts).err().unwrap();
            assert!(error.starts_with(&format!("{what}: ")), "{error}");
        }
    }

    #[test]
    fn loading_from_disk_gives_the_same_data_as_the_texts() {
        let dir = tempfile::tempdir().unwrap();
        let texts = sample_texts();
        let calls = Cell::new(0);
        let now = SystemTime::now();
        // Once from the fetch, once from the files it left on disk.
        for _ in 0..2 {
            let s = load_or_fetch(dir.path(), now, &fetcher(&texts, &calls)).unwrap();
            assert_eq!((s.champion(266), s.perk(8473), s.style(8000), s.spell(4)), ("Aatrox".to_string(), "Bone Plating".to_string(), "Precision".to_string(), "Flash".to_string()));
            assert_eq!(s.alias(266).as_deref(), Some("aatrox"));
            assert_eq!(s.pick(266, 11, "top"), sample().pick(266, 11, "top"));
            assert_eq!((s.perk_icon(8010), s.style_icon(8000), s.spell_icon(4)), (sample().perk_icon(8010), sample().style_icon(8000), sample().spell_icon(4)));
        }
        assert_eq!(calls.get(), 5);
    }

    #[test]
    fn recommended_pages_take_no_more_room_than_their_content() {
        // A boxed slice has no spare room; a list that grew while it was read would.
        assert_eq!(std::mem::size_of::<Rec>(), 3 * 2 * std::mem::size_of::<usize>() + 4 * 8);
        let s = sample();
        let top = s.pick(266, 11, "top");
        assert_eq!((top[0].perk_ids.len(), top[0].summoner_spell_ids.len(), top[0].position.len()), (2, 2, 3));
    }

    #[test]
    fn cache_is_used_while_fresh_and_stale_copy_survives_a_failed_fetch() {
        let dir = tempfile::tempdir().unwrap();
        let texts = sample_texts();
        let calls = Cell::new(0);
        let good = |file: &str| -> Result<String, String> {
            calls.set(calls.get() + 1);
            Ok(texts[FILES.iter().position(|f| *f == file).unwrap()].clone())
        };
        let now = SystemTime::now();
        load_or_fetch(dir.path(), now, &good).unwrap();
        assert_eq!(calls.get(), 5);
        // Fresh: no fetch.
        load_or_fetch(dir.path(), now, &good).unwrap();
        assert_eq!(calls.get(), 5);
        // Two days later: fetched again.
        let later = now + Duration::from_secs(2 * 24 * 60 * 60);
        load_or_fetch(dir.path(), later, &good).unwrap();
        assert_eq!(calls.get(), 10);
        // Fetch fails: the stale copy still loads.
        let bad = |_: &str| -> Result<String, String> { Err("offline".to_string()) };
        assert_eq!(load_or_fetch(dir.path(), later + MAX_AGE * 3, &bad).unwrap().champion(266), "Aatrox");
    }

    fn fetcher<'a>(texts: &'a [String; 5], calls: &'a Cell<usize>) -> impl Fn(&str) -> Result<String, String> + 'a {
        move |file: &str| {
            calls.set(calls.get() + 1);
            Ok(texts[FILES.iter().position(|f| *f == file).unwrap()].clone())
        }
    }

    fn files_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn a_garbage_or_empty_fetch_is_never_cached() {
        let texts = sample_texts();
        let calls = Cell::new(0);
        for garbage in [&texts[1][..20], "<html>busy</html>", "[]", "{\"styles\":[]}", ""] {
            let bad = |_: &str| -> Result<String, String> { Ok(garbage.to_string()) };
            // Nothing cached: an error, and nothing is written.
            let empty = tempfile::tempdir().unwrap();
            assert!(load_or_fetch(empty.path(), SystemTime::now(), &bad).is_err(), "{garbage}");
            assert!(files_in(empty.path()).is_empty(), "{garbage}");
            // A stale good copy: it is used and stays on disk untouched.
            let dir = tempfile::tempdir().unwrap();
            let now = SystemTime::now();
            load_or_fetch(dir.path(), now, &fetcher(&texts, &calls)).unwrap();
            let later = now + MAX_AGE * 2;
            assert_eq!(load_or_fetch(dir.path(), later, &bad).unwrap().champion(266), "Aatrox", "{garbage}");
            for (i, file) in FILES.iter().enumerate() {
                assert_eq!(std::fs::read_to_string(dir.path().join(file)).unwrap(), texts[i], "{garbage}");
            }
            assert_eq!(files_in(dir.path()).len(), 5, "no temporary file is left behind");
            // Still stale, so the next good fetch replaces it.
            let before = calls.get();
            load_or_fetch(dir.path(), later, &fetcher(&texts, &calls)).unwrap();
            assert_eq!(calls.get(), before + 5, "{garbage}");
        }
    }

    #[test]
    fn a_cache_file_dated_in_the_future_is_stale() {
        let dir = tempfile::tempdir().unwrap();
        let texts = sample_texts();
        let calls = Cell::new(0);
        let now = SystemTime::now();
        load_or_fetch(dir.path(), now + MAX_AGE * 30, &fetcher(&texts, &calls)).unwrap();
        assert_eq!(calls.get(), 5);
        // The files now carry a time a month ahead of this call.
        load_or_fetch(dir.path(), now, &fetcher(&texts, &calls)).unwrap();
        assert_eq!(calls.get(), 10);
        // Refetched and dated now: fresh again.
        load_or_fetch(dir.path(), now + Duration::from_secs(60), &fetcher(&texts, &calls)).unwrap();
        assert_eq!(calls.get(), 10);
    }

    #[test]
    fn a_broken_cache_file_is_fetched_again() {
        let dir = tempfile::tempdir().unwrap();
        let texts = sample_texts();
        let calls = Cell::new(0);
        let now = SystemTime::now();
        load_or_fetch(dir.path(), now, &fetcher(&texts, &calls)).unwrap();
        let path = dir.path().join(FILES[2]);
        std::fs::write(&path, &texts[2][..15]).unwrap();
        // Well within the day, by the file's own time.
        let soon = now + Duration::from_secs(3600);
        assert_eq!(load_or_fetch(dir.path(), soon, &fetcher(&texts, &calls)).unwrap().perk(8010), "Conqueror");
        assert_eq!(calls.get(), 6);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), texts[2]);
        // Broken and offline: an error, not a half-loaded set.
        std::fs::write(&path, "not json").unwrap();
        let offline = |_: &str| -> Result<String, String> { Err("offline".to_string()) };
        assert!(load_or_fetch(dir.path(), soon, &offline).is_err());
    }

    #[test]
    fn no_cache_and_no_network_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let bad = |_: &str| -> Result<String, String> { Err("offline".to_string()) };
        assert!(load_or_fetch(dir.path(), SystemTime::now(), &bad).is_err());
    }
}

#[cfg(test)]
mod live {
    use super::*;

    /// One real fetch of the five files. Run by hand: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn live_files_parse_and_have_pages() {
        let dir = tempfile::tempdir().unwrap();
        let s = load_or_fetch(dir.path(), SystemTime::now(), &fetch_file).unwrap();
        assert_eq!(s.champion(266), "Aatrox");
        let pages = s.pick(266, SUMMONERS_RIFT, "top");
        assert!(!pages.is_empty());
        assert!(!s.perk(pages[0].perk_ids[0]).starts_with('#'));
        assert!(!s.style(pages[0].primary_perk_style_id).starts_with('#'));
        assert!(!s.spell(pages[0].summoner_spell_ids[0]).starts_with('#'));
        // Every icon path in the real data passes the path check.
        for path in [s.perk_icon(pages[0].perk_ids[0]), s.style_icon(pages[0].primary_perk_style_id), s.spell_icon(pages[0].summoner_spell_ids[0])] {
            assert!(crate::images::asset_url(path.unwrap()).is_some(), "{path:?}");
        }
    }
}
