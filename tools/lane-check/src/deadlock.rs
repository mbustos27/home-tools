//! Deadlock side: hero statistics, matchups, items, public builds and player
//! profiles from the free community API at api.deadlock-api.com (not Valve).
//! No key, no sign-in.
//!
//! Manners toward that API: every answer is kept on disk (an hour for
//! statistics and searches, ten minutes for a player, a day for names and
//! icons, thirty days for a finished match), requests go out one at a time,
//! and after a "busy" answer nothing is asked again until its `Retry-After`
//! passes.
//!
//! "My profile" needs to know which Steam account is signed in on this
//! computer. That comes from one local file, Steam's `config/loginusers.vdf`,
//! and only the account number of the latest user is taken from it.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const BASE: &str = "https://api.deadlock-api.com";
/// Every image address in the assets data is on this host (checked against
/// the full heroes and items lists). Nothing else is ever fetched as an image.
const IMAGE_HOSTS: [&str; 1] = ["assets-bucket.deadlock-api.com"];

const STATS_AGE: Duration = Duration::from_secs(60 * 60);
const ASSETS_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// A player's matches, rank and records: short, so that the last game shows
/// soon after it ends.
const PLAYER_AGE: Duration = Duration::from_secs(10 * 60);
const SEARCH_AGE: Duration = Duration::from_secs(60 * 60);
const IMAGE_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// A finished match never changes.
const MATCH_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// A match the API does not have (yet) is asked for again after this long.
const MATCH_WAIT_AGE: Duration = Duration::from_secs(2 * 60);
/// Cache files nobody refreshed for this long are removed.
const PRUNE_AGE: Duration = Duration::from_secs(14 * 24 * 60 * 60);
const MAX_JSON: usize = 32 * 1024 * 1024;
const MAX_IMAGE: usize = 1024 * 1024;

const DAY: u64 = 24 * 60 * 60;
/// Statistics cover matches of the last 30 days.
const STATS_DAYS: u64 = 30;
/// A build counts as current when it was updated in the last 180 days. The
/// all-time favorites are builds from 2024 that no longer fit the item shop.
const BUILD_DAYS: u64 = 180;
const PLAYERS_PER_MATCH: u64 = 12;

const TOP_ITEMS: usize = 12;
/// An item needs to be bought in at least 5% of the hero's matches.
const ITEM_MIN_SHARE: f64 = 0.05;
const ITEM_MIN_MATCHES: u64 = 50;
/// The shop's three categories, as the assets name them.
const ITEM_SLOTS: [&str; 3] = ["weapon", "vitality", "spirit"];
const TOP_MATCHUPS: usize = 5;
/// A matchup needs at least 200 matches and 0.5% of the hero's matchups.
const MATCHUP_MIN_MATCHES: u64 = 200;
const MATCHUP_MIN_SHARE_DIVISOR: u64 = 200;
const TOP_BUILDS: usize = 5;

const RECENT_MATCHES: usize = 20;
const TOP_PLAYER_HEROES: usize = 8;
const TOP_MATES: usize = 5;
const MAX_SEARCH_RESULTS: usize = 10;
const MAX_SEARCH_CHARS: usize = 40;
/// Rank tiers go from 0 (Obscurus, no rank) to 11 (Eternus).
const MAX_RANK_TIER: u64 = 11;
/// A SteamID64 of a person is this number plus the 32-bit account number.
const STEAM64_BASE: u64 = 76_561_197_960_265_728;
const MAX_LOGIN_FILE: u64 = 1024 * 1024;

/// Seconds to stay quiet after a busy answer without a usable `Retry-After`.
const DEFAULT_RETRY: u64 = 60;
const MAX_RETRY: u64 = 60 * 60;
/// Seconds to stay quiet after a network error or a server error.
const ERROR_PAUSE: u64 = 20;

const UNAVAILABLE: &str = "Deadlock data is not available right now.";

// ---------------------------------------------------------------------------
// Rank brackets
// ---------------------------------------------------------------------------

/// A badge is `tier * 10 + subtier`: tiers 1 (Initiate) to 11 (Eternus), six
/// subtiers each, so 11 to 116. Tier 0 (Obscurus) means "no rank known".
///
/// The eleven ranks are cut into thirds of the ladder:
/// - low: Initiate, Seeker, Acolyte, Sentinel (badges 11 to 46)
/// - mid: Mystic, Ritualist, Emissary (badges 51 to 76)
/// - high: Oracle, Phantom, Ascendant, Eternus (badges 81 to 116)
///
/// Of the matches that have a rank, about 47% are low, 40% mid and 13% high
/// (measured December 2026). Low starts at 11, not 0, because most matches
/// carry no average badge at all and would drown the low bracket; those
/// matches are only counted under "all".
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Bracket {
    All,
    Low,
    Mid,
    High,
}

/// The `rank` parameter. Missing or empty means all ranks.
pub fn parse_rank(value: Option<&str>) -> Option<Bracket> {
    match value.unwrap_or("") {
        "" | "all" => Some(Bracket::All),
        "low" => Some(Bracket::Low),
        "mid" => Some(Bracket::Mid),
        "high" => Some(Bracket::High),
        _ => None,
    }
}

/// The lowest and highest average badge of a bracket; `None` for all ranks.
pub fn badge_range(bracket: Bracket) -> Option<(u32, u32)> {
    match bracket {
        Bracket::All => None,
        Bracket::Low => Some((11, 46)),
        Bracket::Mid => Some((51, 76)),
        Bracket::High => Some((81, 116)),
    }
}

fn badge_params(bracket: Bracket) -> String {
    match badge_range(bracket) {
        Some((min, max)) => format!("&min_average_badge={min}&max_average_badge={max}"),
        None => String::new(),
    }
}

// ---------------------------------------------------------------------------
// Addresses
// ---------------------------------------------------------------------------

fn epoch(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The start of the UTC day `days` days before `now`. Whole days keep the
/// address the same all day, so the API's own cache can answer it.
pub fn days_ago(now: u64, days: u64) -> u64 {
    now.saturating_sub(days * DAY) / DAY * DAY
}

fn heroes_url() -> String {
    format!("{BASE}/v1/assets/heroes")
}

fn items_url() -> String {
    format!("{BASE}/v1/assets/items/by-type/upgrade")
}

pub fn hero_stats_url(bracket: Bracket, now: u64) -> String {
    format!("{BASE}/v1/analytics/hero-stats?min_unix_timestamp={}{}", days_ago(now, STATS_DAYS), badge_params(bracket))
}

/// Every hero against every enemy hero in one answer, shared by all hero pages.
/// The API's default applies: only enemies who were in the same lane.
pub fn counters_url(bracket: Bracket, now: u64) -> String {
    format!("{BASE}/v1/analytics/hero-counter-stats?min_unix_timestamp={}{}", days_ago(now, STATS_DAYS), badge_params(bracket))
}

/// Item numbers for one hero, or for every hero together when `hero` is `None`.
pub fn item_stats_url(hero: Option<u64>, bracket: Bracket, now: u64) -> String {
    let hero = hero.map(|id| format!("hero_id={id}&")).unwrap_or_default();
    format!("{BASE}/v1/analytics/item-stats?{hero}min_unix_timestamp={}{}", days_ago(now, STATS_DAYS), badge_params(bracket))
}

pub fn builds_url(hero: u64, now: u64) -> String {
    format!(
        "{BASE}/v1/builds?hero_id={hero}&sort_by=favorites&sort_direction=desc&limit={TOP_BUILDS}&only_latest=true&min_unix_timestamp={}",
        days_ago(now, BUILD_DAYS)
    )
}

fn profiles_url(accounts: &[u64]) -> String {
    let list: Vec<String> = accounts.iter().map(u64::to_string).collect();
    format!("{BASE}/v1/players/steam?account_ids={}", list.join(","))
}

fn ranks_url() -> String {
    format!("{BASE}/v1/assets/ranks")
}

fn history_url(account: u64) -> String {
    format!("{BASE}/v1/players/{account}/match-history")
}

/// The list form: an account without a rank comes back with zeros, and a
/// protected account is left out, both as a normal answer.
fn rank_url(account: u64) -> String {
    format!("{BASE}/v1/players/rank?account_ids={account}")
}

fn player_heroes_url(account: u64) -> String {
    format!("{BASE}/v1/players/hero-stats?account_ids={account}")
}

fn mates_url(account: u64) -> String {
    format!("{BASE}/v1/players/{account}/mate-stats")
}

/// One match with a row per player, from the API's own database: no replay is
/// downloaded and Steam is not asked. The modes are named because the default
/// leaves out matches against bots and private lobbies.
fn match_url(id: u64) -> String {
    format!("{BASE}/v1/matches/metadata?match_ids={id}&include_info=true&include_player_info=true&match_mode=unranked,ranked,private_lobby,coop_bot,hero_labs&limit=1")
}

/// `text` is the search text as typed; it is encoded here.
fn search_url(text: &str) -> String {
    format!("{BASE}/v1/players/steam-search?search_query={}&limit={MAX_SEARCH_RESULTS}", encode_query(text))
}

// ---------------------------------------------------------------------------
// Query string
// ---------------------------------------------------------------------------

/// The first value of `name` in a raw query string. No decoding: the values
/// used here are plain words and digits, and anything else is refused later.
pub fn query_param<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (key == name).then_some(value)
    })
}

/// A number of 1 to 10 digits, nothing else.
pub fn parse_id(text: &str) -> Option<u64> {
    if text.is_empty() || text.len() > 10 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// A match number: 1 to 12 digits, not zero.
pub fn parse_match_id(text: &str) -> Option<u64> {
    if text.is_empty() || text.len() > 12 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|id| *id > 0)
}

/// The 32-bit account number of a person's SteamID64.
pub fn account_from_steam64(steam64: u64) -> Option<u64> {
    steam64.checked_sub(STEAM64_BASE).filter(|account| (1..=u64::from(u32::MAX)).contains(account))
}

/// A player as typed: the 32-bit account number (1 to 10 digits) or the
/// 17-digit SteamID64. Digits only. The answer is the account number.
pub fn parse_account(text: &str) -> Option<u64> {
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match text.len() {
        17 => account_from_steam64(text.parse().ok()?),
        1..=10 => text.parse().ok().filter(|account| (1..=u64::from(u32::MAX)).contains(account)),
        _ => None,
    }
}

/// Undoes the encoding of a query value (`%41`, and `+` for a space). `None`
/// when it is not valid or not UTF-8.
pub fn decode_query(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'%' => {
                let hex = bytes.get(at + 1..at + 3)?;
                let hex = std::str::from_utf8(hex).ok().filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                at += 3;
            }
            b'+' => {
                out.push(b' ');
                at += 1;
            }
            other => {
                out.push(other);
                at += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Encodes a value for a query string: letters, digits and `-_.~` stay.
pub fn encode_query(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The search text of a raw `q` value: 1 to 40 characters after trimming, no
/// control characters.
pub fn search_text(raw: &str) -> Option<String> {
    let text = decode_query(raw)?;
    let text = text.trim();
    let ok = (1..=MAX_SEARCH_CHARS).contains(&text.chars().count()) && !text.chars().any(char::is_control);
    ok.then(|| text.to_string())
}

// ---------------------------------------------------------------------------
// The Steam account signed in on this computer
// ---------------------------------------------------------------------------
//
// Steam keeps the list of accounts that signed in here in
// `config/loginusers.vdf`, a text file. Each user is a block named by its
// SteamID64, and the latest one carries "MostRecent" "1". Nothing else of the
// file is kept, and no other file of Steam is opened.

enum VdfToken {
    Text(String),
    Open,
    Close,
}

fn vdf_tokens(text: &str) -> Vec<VdfToken> {
    let mut tokens = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' => tokens.push(VdfToken::Open),
            '}' => tokens.push(VdfToken::Close),
            '"' => {
                let mut word = String::new();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => word.extend(chars.next()),
                        other => word.push(other),
                    }
                }
                tokens.push(VdfToken::Text(word));
            }
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            c if c.is_whitespace() => {}
            c => {
                let mut word = String::from(c);
                while let Some(next) = chars.next_if(|n| !n.is_whitespace() && !matches!(n, '{' | '}' | '"')) {
                    word.push(next);
                }
                tokens.push(VdfToken::Text(word));
            }
        }
    }
    tokens
}

/// The account number of the user Steam marks as the latest in the text of
/// `loginusers.vdf`; without a mark, the only user. `None` when the text is
/// not such a file, has no user, or has several users and no mark.
pub fn login_user(text: &str) -> Option<u64> {
    let tokens = vdf_tokens(text);
    let is_users = matches!(tokens.first(), Some(VdfToken::Text(root)) if root.eq_ignore_ascii_case("users"));
    if !is_users || !matches!(tokens.get(1), Some(VdfToken::Open)) {
        return None;
    }
    // (account number if the block's name is a SteamID64, marked as latest)
    let mut users: Vec<(Option<u64>, bool)> = Vec::new();
    let mut at = 2;
    loop {
        match (tokens.get(at)?, tokens.get(at + 1)) {
            (VdfToken::Close, _) => break,
            (VdfToken::Text(name), Some(VdfToken::Open)) => {
                at += 2;
                let (mut depth, mut key, mut recent) = (1usize, None::<&str>, false);
                while depth > 0 {
                    match tokens.get(at)? {
                        VdfToken::Open => (depth, key) = (depth + 1, None),
                        VdfToken::Close => (depth, key) = (depth - 1, None),
                        VdfToken::Text(word) if depth == 1 => match key.take() {
                            Some(k) => recent |= k.eq_ignore_ascii_case("MostRecent") && word == "1",
                            None => key = Some(word.as_str()),
                        },
                        VdfToken::Text(_) => {}
                    }
                    at += 1;
                }
                let account = (name.len() == 17).then(|| parse_account(name)).flatten();
                users.push((account, recent));
            }
            (VdfToken::Text(_), Some(VdfToken::Text(_))) => at += 2,
            _ => return None,
        }
    }
    match users.iter().find(|(_, recent)| *recent) {
        Some((account, _)) => *account,
        None if users.len() == 1 => users[0].0,
        None => None,
    }
}

/// The value of a string entry in the output of `reg.exe query ... /v name`.
pub fn reg_value(output: &str, name: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let rest = line.trim_start().strip_prefix(name)?;
        let value = rest.trim_start().strip_prefix("REG_SZ")?.trim();
        (rest.starts_with(char::is_whitespace) && !value.is_empty()).then(|| value.to_string())
    })
}

const NO_STEAM: &str = "Steam was not found on this computer.";
const NO_STEAM_USER: &str = "No signed-in Steam account was found on this computer.";

/// The account number in the first of these Steam folders that has a list of
/// users. Only `config/loginusers.vdf` is opened.
#[cfg_attr(not(windows), allow(dead_code))]
fn local_account_in(steam_dirs: &[PathBuf]) -> Result<u64, String> {
    use std::io::Read;
    for dir in steam_dirs {
        let Ok(file) = std::fs::File::open(dir.join("config").join("loginusers.vdf")) else { continue };
        let mut bytes = Vec::new();
        if file.take(MAX_LOGIN_FILE).read_to_end(&mut bytes).is_err() {
            continue;
        }
        return login_user(&String::from_utf8_lossy(&bytes)).ok_or_else(|| NO_STEAM_USER.to_string());
    }
    Err(NO_STEAM.to_string())
}

/// Where Steam says it is installed: the `SteamPath` value of its registry
/// key, read with Windows' own `reg.exe`, without showing a window.
#[cfg(windows)]
fn registry_steam_dir() -> Option<PathBuf> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let reg = PathBuf::from(std::env::var_os("SystemRoot")?).join("System32").join("reg.exe");
    let output = Command::new(reg)
        .args(["query", r"HKCU\Software\Valve\Steam", "/v", "SteamPath"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    reg_value(&String::from_utf8_lossy(&output.stdout), "SteamPath").map(PathBuf::from)
}

/// The account number of the Steam user signed in on this computer, or a
/// sentence saying why it is not known.
#[cfg(windows)]
fn local_account() -> Result<u64, String> {
    let mut dirs: Vec<PathBuf> = registry_steam_dir().into_iter().collect();
    if let Some(programs) = std::env::var_os("ProgramFiles(x86)") {
        dirs.push(PathBuf::from(programs).join("Steam"));
    }
    local_account_in(&dirs)
}

#[cfg(not(windows))]
fn local_account() -> Result<u64, String> {
    Err("Finding the Steam account works on Windows only.".to_string())
}

// ---------------------------------------------------------------------------
// The shapes kept from the API's answers
// ---------------------------------------------------------------------------
//
// Every field is optional so that a missing or null field never throws away
// the whole answer. What is written to disk is only these fields.

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct HeroImages {
    #[serde(skip_serializing_if = "Option::is_none")]
    icon_image_small: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon_image_small_webp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon_hero_card: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct HeroAsset {
    id: Option<u64>,
    name: Option<String>,
    player_selectable: Option<bool>,
    disabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    images: Option<HeroImages>,
}

impl HeroAsset {
    /// A hero people can pick in a normal match. The assets also list heroes
    /// that are disabled or still being built; those are not selectable. The
    /// separate `in_development` flag is not used: the API's own "active" list
    /// keeps released heroes that still carry it, and they have real matches.
    fn selectable(&self) -> bool {
        self.id.is_some() && self.player_selectable == Some(true) && self.disabled != Some(true) && self.real_name().is_some()
    }

    fn real_name(&self) -> Option<&str> {
        self.name.as_deref().map(str::trim).filter(|n| !n.is_empty() && !n.starts_with("hero_"))
    }

    fn icon(&self) -> Option<&str> {
        let images = self.images.as_ref()?;
        [&images.icon_image_small, &images.icon_image_small_webp, &images.icon_hero_card].into_iter().flatten().map(String::as_str).find(|url| allowed_image_url(url))
    }
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct ItemAsset {
    id: Option<u64>,
    name: Option<String>,
    class_name: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    shopable: Option<bool>,
    /// The shop category: "weapon", "vitality" or "spirit".
    #[serde(skip_serializing_if = "Option::is_none")]
    item_slot_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    item_tier: Option<u64>,
    /// The price in souls.
    #[serde(skip_serializing_if = "Option::is_none")]
    cost: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shop_image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shop_image_webp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    image: Option<String>,
}

impl ItemAsset {
    /// Something sold in the shop under a real name. Abilities, weapons,
    /// removed items and event items without a name (the API then repeats the
    /// internal name, such as `upgrade_...`) are not.
    fn in_shop(&self) -> bool {
        self.id.is_some() && self.kind.as_deref() == Some("upgrade") && self.shopable == Some(true) && self.real_name().is_some()
    }

    fn real_name(&self) -> Option<&str> {
        self.name.as_deref().map(str::trim).filter(|n| !n.is_empty() && Some(*n) != self.class_name.as_deref() && !n.starts_with("upgrade_"))
    }

    fn icon(&self) -> Option<&str> {
        [&self.shop_image, &self.shop_image_webp, &self.image].into_iter().flatten().map(String::as_str).find(|url| allowed_image_url(url))
    }

    /// The shop category as one of the three known words; anything else is
    /// no category.
    fn slot(&self) -> Option<&'static str> {
        ITEM_SLOTS.into_iter().find(|slot| self.item_slot_type.as_deref() == Some(slot))
    }
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct HeroStat {
    hero_id: Option<u64>,
    wins: Option<u64>,
    matches: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bucket_matches_since_first_day: Option<u64>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct CounterStat {
    hero_id: Option<u64>,
    enemy_hero_id: Option<u64>,
    wins: Option<u64>,
    matches_played: Option<u64>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct ItemStat {
    item_id: Option<u64>,
    wins: Option<u64>,
    matches: Option<u64>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct BuildInfo {
    hero_id: Option<u64>,
    hero_build_id: Option<u64>,
    author_account_id: Option<u64>,
    name: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct BuildRow {
    hero_build: Option<BuildInfo>,
    num_favorites: Option<u64>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct Profile {
    account_id: Option<u64>,
    personaname: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct RankImages {
    #[serde(skip_serializing_if = "Option::is_none")]
    small: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    small_webp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    large: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    large_webp: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct RankAsset {
    tier: Option<u64>,
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    images: Option<RankImages>,
}

impl RankAsset {
    /// The plain badge of the tier. The badges with a subrank number drawn on
    /// them are made by the API itself, not files on the image host, and are
    /// not used.
    fn icon(&self) -> Option<&str> {
        let images = self.images.as_ref()?;
        [&images.small_webp, &images.small, &images.large_webp, &images.large].into_iter().flatten().map(String::as_str).find(|url| allowed_image_url(url))
    }
}

/// One match of a player's history. The account number is not kept.
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct MatchRow {
    match_id: Option<u64>,
    hero_id: Option<u64>,
    start_time: Option<u64>,
    player_team: Option<i64>,
    /// The team that won.
    match_result: Option<i64>,
    /// 1 = win, 2 = loss; other values say nothing about the result.
    player_match_outcome: Option<i64>,
    player_kills: Option<u64>,
    player_deaths: Option<u64>,
    player_assists: Option<u64>,
    net_worth: Option<u64>,
    match_duration_s: Option<u64>,
    /// The second of the match at which the player left it for good; 0 or
    /// nothing when the player stayed.
    #[serde(skip_serializing_if = "Option::is_none")]
    abandoned_time_s: Option<u64>,
}

impl MatchRow {
    fn won(&self) -> Option<bool> {
        match (self.player_team, self.match_result, self.player_match_outcome) {
            (Some(team), Some(winner), _) => Some(team == winner),
            (_, _, Some(1)) => Some(true),
            (_, _, Some(2)) => Some(false),
            _ => None,
        }
    }
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct RankRow {
    rank: Option<u64>,
    subrank: Option<u64>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct PlayerHeroStat {
    hero_id: Option<u64>,
    matches_played: Option<u64>,
    wins: Option<u64>,
    kills: Option<u64>,
    deaths: Option<u64>,
    assists: Option<u64>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct MateStat {
    mate_id: Option<u64>,
    wins: Option<u64>,
    matches_played: Option<u64>,
}

/// Epoch seconds of a UTC time written as `2026-12-21 01:22:49` (a `T` in
/// the middle and anything after the seconds are fine too).
pub fn parse_utc(text: &str) -> Option<u64> {
    let b = text.trim().as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b' ' | b'T') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let number = |from: usize, to: usize| std::str::from_utf8(&b[from..to]).ok().filter(|t| t.bytes().all(|c| c.is_ascii_digit())).and_then(|t| t.parse::<u64>().ok());
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    // Days since 1970-01-01, counting years from March so that the leap day
    // is the last day of a year.
    let y = if month <= 2 { year - 1 } else { year };
    let (era, year_of_era) = (y / 400, y % 400);
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year - 719_468;
    Some(days * DAY + hour * 3600 + minute * 60 + second)
}

/// A team as the answers write it: 0 or 1, or "Team0" or "Team1".
fn team_number(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.strip_prefix("Team").unwrap_or(text).parse().ok(),
        _ => None,
    }
    .filter(|team| *team <= 1)
}

fn flex_team<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<u64>, D::Error> {
    Ok(team_number(&Value::deserialize(from)?))
}

/// A time as epoch seconds or as UTC text.
fn flex_time<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<u64>, D::Error> {
    Ok(match Value::deserialize(from)? {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => parse_utc(&text),
        _ => None,
    })
}

/// A short word, such as the name of a mode; anything else is nothing.
fn flex_word<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(from)? {
        Value::String(text) if !text.is_empty() && text.len() <= 40 && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') => Some(text),
        _ => None,
    })
}

/// One player of a match.
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct MatchPlayer {
    account_id: Option<u64>,
    hero_id: Option<u64>,
    #[serde(deserialize_with = "flex_team")]
    team: Option<u64>,
    kills: Option<u64>,
    deaths: Option<u64>,
    assists: Option<u64>,
    net_worth: Option<u64>,
}

/// One finished match with its players.
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct MatchInfo {
    match_id: Option<u64>,
    #[serde(deserialize_with = "flex_time")]
    start_time: Option<u64>,
    #[serde(deserialize_with = "flex_team")]
    winning_team: Option<u64>,
    duration_s: Option<u64>,
    #[serde(deserialize_with = "flex_word")]
    match_mode: Option<String>,
    #[serde(deserialize_with = "flex_word")]
    game_mode: Option<String>,
    players: Option<Vec<MatchPlayer>>,
}

/// The mode of a match in words; `None` for a mode not known here.
fn mode_label(match_mode: Option<&str>, game_mode: Option<&str>) -> Option<&'static str> {
    let key = |word: Option<&str>| word.unwrap_or("").chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect::<String>();
    if key(game_mode) == "streetbrawl" {
        return Some("Street Brawl");
    }
    match key(match_mode).as_str() {
        "ranked" => Some("Ranked"),
        "unranked" => Some("Unranked"),
        "coopbot" => Some("Bots"),
        "privatelobby" => Some("Private lobby"),
        "herolabs" => Some("Hero Labs"),
        _ => None,
    }
}

fn rows<T: DeserializeOwned>(text: &str) -> Vec<T> {
    serde_json::from_str(text).unwrap_or_default()
}

/// Checks an answer and cuts it down to the fields used here. `None` when it
/// is not a list of the expected rows (an error page, a cut-off answer).
fn slim<T: DeserializeOwned + Serialize>(text: &str, keep: impl Fn(&T) -> bool, need_rows: bool) -> Option<String> {
    let mut list: Vec<T> = serde_json::from_str(text).ok()?;
    list.retain(keep);
    if need_rows && list.is_empty() {
        return None;
    }
    serde_json::to_string(&list).ok()
}

fn slim_heroes(text: &str) -> Option<String> {
    slim::<HeroAsset>(text, |h| h.id.is_some(), true)
}
/// At least one item must carry its shop category. A copy saved before the
/// category was kept has none, so it does not count and is fetched again.
fn slim_items(text: &str) -> Option<String> {
    let mut list: Vec<ItemAsset> = serde_json::from_str(text).ok()?;
    list.retain(ItemAsset::in_shop);
    list.iter().any(|item| item.slot().is_some()).then(|| serde_json::to_string(&list).ok()).flatten()
}
fn slim_hero_stats(text: &str) -> Option<String> {
    slim::<HeroStat>(text, |s| s.hero_id.is_some(), false)
}
fn slim_counters(text: &str) -> Option<String> {
    slim::<CounterStat>(text, |c| c.hero_id.is_some() && c.enemy_hero_id.is_some(), false)
}
fn slim_item_stats(text: &str) -> Option<String> {
    slim::<ItemStat>(text, |s| s.item_id.is_some(), false)
}
fn slim_builds(text: &str) -> Option<String> {
    slim::<BuildRow>(text, |b| b.hero_build.as_ref().is_some_and(|h| h.hero_build_id.is_some()), false)
}
/// Only the account number and the display name are kept, never the rest of
/// the profile.
fn slim_profiles(text: &str) -> Option<String> {
    slim::<Profile>(text, |p| p.account_id.is_some(), false)
}

fn slim_ranks(text: &str) -> Option<String> {
    slim::<RankAsset>(text, |r| r.tier.is_some(), true)
}
/// Only the newest matches are kept, strictly by start time, newest first
/// (the later match number first when two started in the same second; a match
/// without a start time last). The history reaches back over years, so two
/// neighbors can be months apart, and a match the player left early is still
/// a match: it stays, in its place.
fn slim_history(text: &str) -> Option<String> {
    let mut list: Vec<MatchRow> = serde_json::from_str(text).ok()?;
    let mut seen = std::collections::BTreeSet::new();
    list.retain(|m| m.match_id.is_some_and(|id| seen.insert(id)));
    list.sort_by(|a, b| b.start_time.cmp(&a.start_time).then_with(|| b.match_id.cmp(&a.match_id)));
    list.truncate(RECENT_MATCHES);
    serde_json::to_string(&list).ok()
}
/// The one match of a match answer, cut down to the rows shown. An empty list
/// is an answer too: the API does not have the match (yet).
fn slim_match(text: &str) -> Option<String> {
    let mut list: Vec<MatchInfo> = serde_json::from_str(text).ok()?;
    list.retain(|m| m.match_id.is_some() && m.players.as_ref().is_some_and(|players| players.iter().any(|p| p.team.is_some())));
    list.truncate(1);
    serde_json::to_string(&list).ok()
}
fn slim_rank(text: &str) -> Option<String> {
    slim::<RankRow>(text, |_| true, false)
}
fn slim_player_heroes(text: &str) -> Option<String> {
    slim::<PlayerHeroStat>(text, |s| s.hero_id.is_some(), false)
}
/// Only the mates played with most are kept; the answer lists every player
/// who was ever on the same team, with every match number.
fn slim_mates(text: &str) -> Option<String> {
    let mut list: Vec<MateStat> = serde_json::from_str(text).ok()?;
    list.retain(|m| m.mate_id.is_some() && m.matches_played.unwrap_or(0) > 0);
    list.sort_by(|a, b| b.matches_played.cmp(&a.matches_played).then_with(|| a.mate_id.cmp(&b.mate_id)));
    list.dedup_by_key(|m| m.mate_id);
    list.truncate(TOP_MATES);
    serde_json::to_string(&list).ok()
}

// ---------------------------------------------------------------------------
// Math and selection (pure)
// ---------------------------------------------------------------------------

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Wins as a percentage of matches; `None` without matches.
pub fn win_rate(wins: u64, matches: u64) -> Option<f64> {
    (matches > 0).then(|| 100.0 * wins.min(matches) as f64 / matches as f64)
}

/// The share of matches a hero is in, as a percentage.
///
/// `hero_slots` is the sum of every hero's matches, which counts each match
/// once per player. A match has 12 players, so matches = slots / 12 and
/// pick rate = hero matches / (slots / 12). Over all heroes the pick rates add
/// up to 1200%: twelve heroes are picked in every match.
pub fn pick_rate(hero_matches: u64, hero_slots: u64) -> Option<f64> {
    (hero_slots > 0).then(|| (100.0 * hero_matches as f64 * PLAYERS_PER_MATCH as f64 / hero_slots as f64).min(100.0))
}

#[derive(Clone, Debug, PartialEq)]
pub struct HeroLine {
    pub id: u64,
    pub name: String,
    pub matches: u64,
    pub win_rate: f64,
    pub pick_rate: f64,
}

impl HeroLine {
    fn json(&self) -> Value {
        json!({"id": self.id, "name": self.name, "matches": self.matches, "win_rate": round1(self.win_rate), "pick_rate": round1(self.pick_rate)})
    }
}

struct Totals {
    wins: u64,
    matches: u64,
    /// The API's own count of hero slots since this hero's first match, which
    /// keeps a hero released mid-month from looking rarely picked.
    slots: u64,
}

fn totals(stats: &[HeroStat]) -> (BTreeMap<u64, Totals>, u64) {
    let mut map: BTreeMap<u64, Totals> = BTreeMap::new();
    let mut all = 0u64;
    for row in stats {
        let Some(id) = row.hero_id else { continue };
        let matches = row.matches.unwrap_or(0);
        all += matches;
        let entry = map.entry(id).or_insert(Totals { wins: 0, matches: 0, slots: 0 });
        entry.wins += row.wins.unwrap_or(0);
        entry.matches += matches;
        entry.slots = entry.slots.max(row.bucket_matches_since_first_day.unwrap_or(0));
    }
    (map, all)
}

/// The hero list: selectable heroes that have matches, best win rate first.
/// Heroes in the statistics that the assets do not know, or list as disabled,
/// are left out but still count toward the number of matches.
pub fn hero_list(heroes_json: &str, stats_json: &str) -> Vec<HeroLine> {
    let heroes: Vec<HeroAsset> = rows(heroes_json);
    let (map, all) = totals(&rows::<HeroStat>(stats_json));
    let mut list: Vec<HeroLine> = heroes
        .iter()
        .filter(|h| h.selectable())
        .filter_map(|h| {
            let id = h.id?;
            let t = map.get(&id)?;
            let slots = if t.slots >= t.matches && t.slots > 0 { t.slots } else { all };
            Some(HeroLine { id, name: h.real_name()?.to_string(), matches: t.matches, win_rate: win_rate(t.wins, t.matches)?, pick_rate: pick_rate(t.matches, slots)? })
        })
        .collect();
    list.sort_by(|a, b| b.win_rate.total_cmp(&a.win_rate).then_with(|| a.name.cmp(&b.name)));
    list.dedup_by_key(|h| h.id);
    list
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub id: u64,
    pub name: String,
    pub win_rate: f64,
    pub matches: u64,
}

impl Line {
    fn json(&self) -> Value {
        json!({"id": self.id, "name": self.name, "win_rate": round1(self.win_rate), "matches": self.matches})
    }
}

fn by_win_rate_desc(a: &Line, b: &Line) -> std::cmp::Ordering {
    b.win_rate.total_cmp(&a.win_rate).then_with(|| b.matches.cmp(&a.matches)).then_with(|| a.id.cmp(&b.id))
}

/// The hero's best shop items by win rate, among items bought in a meaningful
/// share of the hero's matches. `hero_matches` 0 means unknown: the most
/// bought item then stands in for the number of matches.
pub fn top_items(items_json: &str, stats_json: &str, hero_matches: u64) -> Vec<Line> {
    let sums = item_sums(stats_json);
    let base = if hero_matches > 0 { hero_matches } else { sums.values().map(|s| s.1).max().unwrap_or(0) };
    let floor = ((base as f64 * ITEM_MIN_SHARE).ceil() as u64).max(ITEM_MIN_MATCHES);
    let mut list: Vec<Line> = shop_items(items_json, &sums, floor).into_iter().map(|item| item.line).collect();
    list.truncate(TOP_ITEMS);
    list
}

/// (wins, matches) per item number, added up over the rows of an item
/// statistics answer.
fn item_sums(stats_json: &str) -> BTreeMap<u64, (u64, u64)> {
    let mut sums: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
    for row in rows::<ItemStat>(stats_json) {
        let Some(id) = row.item_id else { continue };
        let entry = sums.entry(id).or_insert((0, 0));
        entry.0 += row.wins.unwrap_or(0);
        entry.1 += row.matches.unwrap_or(0);
    }
    sums
}

/// One shop item with its numbers and what the shop says about it.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemLine {
    pub line: Line,
    /// "weapon", "vitality" or "spirit".
    pub slot: Option<&'static str>,
    pub tier: Option<u64>,
    /// The price in souls.
    pub cost: Option<u64>,
}

impl ItemLine {
    /// `player_slots` is the sum of every hero's matches (one per player per
    /// match), when it is known: the pick rate is then the share of players
    /// who bought the item.
    fn json(&self, player_slots: Option<u64>) -> Value {
        let mut entry = self.line.json();
        for (key, value) in [("tier", self.tier), ("cost", self.cost)] {
            if let Some(value) = value {
                entry[key] = json!(value);
            }
        }
        if let Some(slot) = self.slot {
            entry["slot"] = json!(slot);
        }
        if let Some(rate) = player_slots.and_then(|slots| buy_rate(self.line.matches, slots)) {
            entry["pick_rate"] = json!(round1(rate));
        }
        entry
    }
}

/// The share of players who bought an item, as a percentage. An item's
/// matches and `player_slots` both count a match once per player.
pub fn buy_rate(item_matches: u64, player_slots: u64) -> Option<f64> {
    (player_slots > 0).then(|| (100.0 * item_matches as f64 / player_slots as f64).min(100.0))
}

/// The shop items that have at least `floor` matches in `sums`, best win rate
/// first. An item number the assets do not know, or do not sell under a real
/// name, is left out.
fn shop_items(items_json: &str, sums: &BTreeMap<u64, (u64, u64)>, floor: u64) -> Vec<ItemLine> {
    let mut list: Vec<ItemLine> = rows::<ItemAsset>(items_json)
        .iter()
        .filter(|item| item.in_shop())
        .filter_map(|item| {
            let id = item.id?;
            let (wins, matches) = *sums.get(&id)?;
            (matches >= floor).then_some(())?;
            let line = Line { id, name: item.real_name()?.to_string(), win_rate: win_rate(wins, matches)?, matches };
            Some(ItemLine { line, slot: item.slot(), tier: item.item_tier, cost: item.cost })
        })
        .collect();
    list.sort_by(|a, b| by_win_rate_desc(&a.line, &b.line));
    list.dedup_by_key(|item| item.line.id);
    list
}

/// Every shop item with a real sample, for the Items view: best win rate
/// first.
pub fn item_list(items_json: &str, stats_json: &str) -> Vec<ItemLine> {
    shop_items(items_json, &item_sums(stats_json), ITEM_MIN_MATCHES)
}

/// (weak against, strong against): the enemy heroes this hero wins least and
/// most often against, among matchups with a meaningful sample. No enemy is
/// in both lists.
pub fn matchups(heroes_json: &str, counters_json: &str, hero: u64) -> (Vec<Line>, Vec<Line>) {
    let heroes: Vec<HeroAsset> = rows(heroes_json);
    let mut sums: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
    for row in rows::<CounterStat>(counters_json) {
        let (Some(id), Some(enemy)) = (row.hero_id, row.enemy_hero_id) else { continue };
        if id != hero || enemy == hero {
            continue;
        }
        let entry = sums.entry(enemy).or_insert((0, 0));
        entry.0 += row.wins.unwrap_or(0);
        entry.1 += row.matches_played.unwrap_or(0);
    }
    let total: u64 = sums.values().map(|s| s.1).sum();
    let floor = (total / MATCHUP_MIN_SHARE_DIVISOR).max(MATCHUP_MIN_MATCHES);
    let mut list: Vec<Line> = heroes
        .iter()
        .filter(|h| h.selectable())
        .filter_map(|h| {
            let id = h.id?;
            let (wins, matches) = *sums.get(&id)?;
            (matches >= floor).then_some(())?;
            Some(Line { id, name: h.real_name()?.to_string(), win_rate: win_rate(wins, matches)?, matches })
        })
        .collect();
    list.sort_by(by_win_rate_desc);
    list.dedup_by_key(|l| l.id);
    // With few enemies the list is split in two, not all called weak.
    let weak_count = TOP_MATCHUPS.min(list.len().div_ceil(2));
    let mut weak = list.split_off(list.len() - weak_count);
    weak.reverse();
    list.truncate(TOP_MATCHUPS);
    (weak, list)
}

#[derive(Clone, Debug, PartialEq)]
pub struct BuildLine {
    pub id: u64,
    pub name: String,
    pub author_account: Option<u64>,
    pub favorites: Option<u64>,
}

/// The hero's most favorited builds from a builds answer.
pub fn top_builds(builds_json: &str, hero: u64) -> Vec<BuildLine> {
    let mut list: Vec<BuildLine> = rows::<BuildRow>(builds_json)
        .into_iter()
        .filter_map(|row| {
            let build = row.hero_build?;
            (build.hero_id == Some(hero)).then_some(())?;
            let name = build.name.as_deref().map(str::trim).filter(|n| !n.is_empty())?.to_string();
            Some(BuildLine { id: build.hero_build_id?, name, author_account: build.author_account_id.filter(|a| *a > 0), favorites: row.num_favorites })
        })
        .collect();
    list.sort_by(|a, b| b.favorites.unwrap_or(0).cmp(&a.favorites.unwrap_or(0)).then_with(|| a.id.cmp(&b.id)));
    let mut seen: Vec<u64> = Vec::new();
    list.retain(|b| !seen.contains(&b.id) && {
        seen.push(b.id);
        true
    });
    list.truncate(TOP_BUILDS);
    list
}

/// The display name of a build's author, if the profiles answer has one.
pub fn author_name(profiles_json: &str, account: u64) -> Option<String> {
    rows::<Profile>(profiles_json).into_iter().find(|p| p.account_id == Some(account)).and_then(|p| p.personaname).map(|n| n.trim().to_string()).filter(|n| !n.is_empty())
}

/// The display name of an account, if the profiles answer has one.
fn profile_name(profiles: &[Profile], account: u64) -> Option<String> {
    profiles.iter().find(|p| p.account_id == Some(account)).and_then(|p| p.personaname.as_deref()).map(str::trim).filter(|n| !n.is_empty()).map(str::to_string)
}

/// The names of the heroes by number, playable or not: an old match may be on
/// a hero that has since been disabled.
fn hero_names(heroes_json: &str) -> BTreeMap<u64, String> {
    rows::<HeroAsset>(heroes_json).iter().filter_map(|h| Some((h.id?, h.real_name()?.to_string()))).collect()
}

/// (tier, subrank) of a rank answer. `None` without a rank: tier 0, or no row
/// at all, which is how a protected account answers.
pub fn player_rank(rank_json: &str) -> Option<(u64, u64)> {
    let row = rows::<RankRow>(rank_json).into_iter().next()?;
    let tier = row.rank.filter(|tier| (1..=MAX_RANK_TIER).contains(tier))?;
    Some((tier, row.subrank.unwrap_or(0)))
}

/// A rank in words, such as "Oracle 3", from the rank names.
pub fn rank_label(ranks_json: &str, tier: u64, subrank: u64) -> Option<String> {
    let ranks: Vec<RankAsset> = rows(ranks_json);
    let name = ranks.iter().find(|r| r.tier == Some(tier))?.name.as_deref().map(str::trim).filter(|n| !n.is_empty())?;
    Some(if subrank > 0 { format!("{name} {subrank}") } else { name.to_string() })
}

/// The newest matches of a history answer as the page shows them, newest
/// first, with the wins and losses among them. A field the answer does not
/// have is left out; a match without a known result counts as neither.
pub fn recent_matches(history_json: &str, heroes_json: &str) -> (Vec<Value>, u64, u64) {
    let names = hero_names(heroes_json);
    let mut list: Vec<MatchRow> = rows(&slim_history(history_json).unwrap_or_default());
    list.truncate(RECENT_MATCHES);
    let (mut wins, mut losses) = (0, 0);
    let lines = list
        .iter()
        .filter_map(|m| {
            let mut line = json!({"match_id": m.match_id?});
            let mut put = |key: &str, value: Option<Value>| {
                if let Some(value) = value {
                    line[key] = value;
                }
            };
            put("hero_id", m.hero_id.map(Value::from));
            put("hero", m.hero_id.and_then(|id| names.get(&id)).map(|n| json!(n)));
            put("win", m.won().map(Value::from));
            put("kills", m.player_kills.map(Value::from));
            put("deaths", m.player_deaths.map(Value::from));
            put("assists", m.player_assists.map(Value::from));
            put("net_worth", m.net_worth.map(Value::from));
            put("when", m.start_time.map(Value::from));
            put("minutes", m.match_duration_s.map(|s| json!((s + 30) / 60)));
            // Only said when true: the player left this match before its end.
            put("abandoned", m.abandoned_time_s.filter(|s| *s > 0).map(|_| json!(true)));
            match m.won() {
                Some(true) => wins += 1,
                Some(false) => losses += 1,
                None => {}
            }
            Some(line)
        })
        .collect();
    (lines, wins, losses)
}

/// The heroes a player played most, with the win rate and (kills + assists)
/// per death on each.
pub fn player_heroes(stats_json: &str, heroes_json: &str) -> Vec<Value> {
    let names = hero_names(heroes_json);
    let mut sums: BTreeMap<u64, PlayerHeroStat> = BTreeMap::new();
    for row in rows::<PlayerHeroStat>(stats_json) {
        let Some(id) = row.hero_id else { continue };
        let entry = sums.entry(id).or_default();
        let add = |total: &mut Option<u64>, more: Option<u64>| *total = Some(total.unwrap_or(0) + more.unwrap_or(0));
        add(&mut entry.matches_played, row.matches_played);
        add(&mut entry.wins, row.wins);
        add(&mut entry.kills, row.kills);
        add(&mut entry.deaths, row.deaths);
        add(&mut entry.assists, row.assists);
    }
    let mut list: Vec<(u64, PlayerHeroStat)> = sums.into_iter().filter(|(_, s)| s.matches_played.unwrap_or(0) > 0).collect();
    list.sort_by(|a, b| b.1.matches_played.cmp(&a.1.matches_played).then_with(|| a.0.cmp(&b.0)));
    list.truncate(TOP_PLAYER_HEROES);
    list.iter()
        .map(|(id, s)| {
            let matches = s.matches_played.unwrap_or(0);
            let kda = (s.kills.unwrap_or(0) + s.assists.unwrap_or(0)) as f64 / s.deaths.unwrap_or(0).max(1) as f64;
            let mut line = json!({"id": id, "matches": matches, "win_rate": round1(win_rate(s.wins.unwrap_or(0), matches).unwrap_or(0.0)), "kda": round1(kda)});
            if let Some(name) = names.get(id) {
                line["name"] = json!(name);
            }
            line
        })
        .collect()
}

/// The players someone was on a team with most often: (account, matches,
/// win rate together).
pub fn top_mates(mates_json: &str) -> Vec<(u64, u64, f64)> {
    rows::<MateStat>(&slim_mates(mates_json).unwrap_or_default())
        .iter()
        .filter_map(|m| {
            let matches = m.matches_played?;
            Some((m.mate_id?, matches, win_rate(m.wins.unwrap_or(0), matches)?))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Images (pure parts)
// ---------------------------------------------------------------------------

/// An https address on the fixed list of image hosts, with nothing odd in it.
pub fn allowed_image_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let Some((host, path)) = rest.split_once('/') else { return false };
    IMAGE_HOSTS.contains(&host) && !path.is_empty() && path.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'\\' | b'"' | b'<' | b'>' | b'#'))
}

/// The content type of a PNG, JPEG or WebP picture; `None` for anything else.
pub fn sniff_image(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Cache and manners
// ---------------------------------------------------------------------------

/// Why a request to the API failed, and how long to stay quiet afterwards.
#[derive(Debug, Clone, PartialEq)]
pub struct FetchError {
    pub message: String,
    /// Seconds during which nothing more is asked. `None`: no pause.
    pub pause: Option<u64>,
    /// The status the API answered with, when it answered at all.
    pub status: Option<u16>,
}

/// A GET of an address, reading at most the given number of bytes.
pub type Fetch<'a> = &'a dyn Fn(&str, usize) -> Result<Vec<u8>, FetchError>;

/// The seconds of a `Retry-After` header. Only the plain-seconds form is
/// understood; a date falls back to the default.
pub fn retry_after_seconds(header: Option<&str>) -> u64 {
    header.map(str::trim).filter(|h| !h.is_empty() && h.len() <= 9 && h.bytes().all(|b| b.is_ascii_digit())).and_then(|h| h.parse().ok()).unwrap_or(DEFAULT_RETRY).clamp(1, MAX_RETRY)
}

/// What a status other than 200 means for the next requests.
pub fn status_error(status: u16, retry_after: Option<&str>) -> FetchError {
    let pause = match status {
        429 | 503 | 504 => Some(retry_after_seconds(retry_after)),
        500..=599 => Some(ERROR_PAUSE),
        _ => None,
    };
    FetchError { message: format!("the Deadlock API answered {status}"), pause, status: Some(status) }
}

/// Keeps requests one at a time and remembers until when the API asked to be
/// left alone.
pub struct Gate {
    quiet_until: AtomicU64,
    one_at_a_time: Mutex<()>,
}

impl Gate {
    pub const fn new() -> Gate {
        Gate { quiet_until: AtomicU64::new(0), one_at_a_time: Mutex::new(()) }
    }
    fn quiet(&self, now: u64) -> bool {
        now < self.quiet_until.load(Ordering::Relaxed)
    }
    fn pause(&self, now: u64, seconds: u64) {
        self.quiet_until.fetch_max(now.saturating_add(seconds), Ordering::Relaxed);
    }
    fn enter(&self) -> std::sync::MutexGuard<'_, ()> {
        self.one_at_a_time.lock().unwrap_or_else(|e| e.into_inner())
    }
}

static GATE: Gate = Gate::new();

/// Everything a request needs from outside, so tests can fake all of it.
pub struct Ctx<'a> {
    pub cache_dir: &'a Path,
    pub now: SystemTime,
    pub gate: &'a Gate,
    pub fetch: Fetch<'a>,
}

/// Whether a file saved at `saved` is still good at `now`. A time in the
/// future (clock change, copied file) is not trusted.
pub fn is_fresh(saved: SystemTime, now: SystemTime, max_age: Duration) -> bool {
    now.duration_since(saved).map(|age| age < max_age).unwrap_or(false)
}

/// The cache file name for an address: a readable part and a hash of the
/// address. Only letters, digits and dashes, whatever the address holds.
///
/// The value of `min_unix_timestamp` is left out of the hash: it moves by a
/// day at midnight, and yesterday's copy should be replaced (and stay usable
/// when the API is down), not pile up beside a new file every day.
pub fn cache_file_name(url: &str) -> String {
    let mut key = String::with_capacity(url.len());
    let mut rest = url;
    const MOVING: &str = "min_unix_timestamp=";
    while let Some(at) = rest.find(MOVING) {
        let end = at + MOVING.len();
        key.push_str(&rest[..end]);
        rest = rest[end..].trim_start_matches(|c: char| c.is_ascii_digit());
    }
    key.push_str(rest);

    let path = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let path = path.split_once('/').map(|(_, p)| p).unwrap_or("");
    let path = path.split(['?', '#']).next().unwrap_or("");
    // A part of the path that is only digits is an account number: the name
    // says "id" in its place.
    let parts: Vec<&str> = path.trim_start_matches("v1/").split('/').map(|part| if !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) { "id" } else { part }).collect();
    let mut readable: String = parts.join("/").chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).take(40).collect();
    if readable.is_empty() {
        readable.push_str("data");
    }
    // FNV-1a, 64 bits: the same name on every run and every version.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{readable}-{hash:016x}.json")
}

/// Writes to a temporary file in the same folder, then renames it over the
/// real one. The file's time is set to `now`, the moment it was fetched.
fn write_file(path: &Path, bytes: &[u8], now: SystemTime) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    let written = (|| {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(bytes)?;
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

/// Removes cache files that were not refreshed for two weeks (a hero that left
/// the game, an old list of build authors). A finished match is kept for as
/// long as it counts as fresh.
fn prune(dir: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let limit = if entry.file_name().to_string_lossy().starts_with("matches-metadata-") { MATCH_AGE.max(PRUNE_AGE) } else { PRUNE_AGE };
        let old = entry.metadata().and_then(|m| m.modified()).map(|t| now.duration_since(t).map(|age| age > limit).unwrap_or(false)).unwrap_or(false);
        if old && entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn read_saved<T>(path: &Path, check: impl Fn(Vec<u8>) -> Option<T>) -> Option<(T, SystemTime)> {
    let saved = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    Some((check(std::fs::read(path).ok()?)?, saved))
}

#[derive(Debug)]
struct Cached {
    text: String,
    /// When this copy was fetched, in epoch seconds.
    fetched: u64,
    /// True when the copy is too old but a new one could not be fetched.
    stale: bool,
}

/// The answer for an address: the copy on disk while it is fresh, else a new
/// one from the API (checked and cut down by `slim` before it is saved), else
/// the old copy if there is one.
fn cached_json(ctx: &Ctx, url: &str, max_age: Duration, slim: fn(&str) -> Option<String>) -> Result<Cached, String> {
    let dir = ctx.cache_dir.join("dl");
    let path = dir.join(cache_file_name(url));
    let read = || read_saved(&path, |bytes| slim(&String::from_utf8(bytes).ok()?));
    let done = |(text, t): (String, SystemTime), stale: bool| Cached { text, fetched: epoch(t), stale };

    if let Some(hit) = read().filter(|(_, t)| is_fresh(*t, ctx.now, max_age)) {
        return Ok(done(hit, false));
    }
    let _turn = ctx.gate.enter();
    // Another request may have fetched it while this one waited its turn.
    let saved = match read() {
        Some(hit) if is_fresh(hit.1, ctx.now, max_age) => return Ok(done(hit, false)),
        other => other,
    };
    let now = epoch(ctx.now);
    let attempt = if ctx.gate.quiet(now) {
        Err("the Deadlock API asked to wait".to_string())
    } else {
        match (ctx.fetch)(url, MAX_JSON) {
            Ok(bytes) => String::from_utf8(bytes).ok().and_then(|text| slim(&text)).ok_or_else(|| "the Deadlock API sent something unexpected".to_string()),
            Err(e) => {
                if let Some(seconds) = e.pause {
                    ctx.gate.pause(now, seconds);
                }
                Err(e.message)
            }
        }
    };
    match attempt {
        Ok(text) => {
            if write_file(&path, text.as_bytes(), ctx.now).is_ok() {
                prune(&dir, ctx.now);
            }
            Ok(Cached { text, fetched: now, stale: false })
        }
        Err(e) => saved.map(|s| done(s, true)).ok_or(e),
    }
}

// ---------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------

fn reply(status: u16, body: Value) -> (u16, String) {
    (status, body.to_string())
}

fn bad(message: &str) -> (u16, String) {
    reply(400, json!({ "error": message }))
}

fn unavailable() -> (u16, String) {
    reply(502, json!({ "error": UNAVAILABLE }))
}

const STALE_NOTE: &str = "Showing saved numbers. The latest could not be loaded.";

fn heroes_route(query: &str, ctx: &Ctx) -> (u16, String) {
    let Some(bracket) = parse_rank(query_param(query, "rank")) else { return bad("rank must be all, low, mid or high.") };
    let Ok(assets) = cached_json(ctx, &heroes_url(), ASSETS_AGE, slim_heroes) else { return unavailable() };
    let Ok(stats) = cached_json(ctx, &hero_stats_url(bracket, epoch(ctx.now)), STATS_AGE, slim_hero_stats) else { return unavailable() };
    let list = hero_list(&assets.text, &stats.text);
    let mut body = json!({"updated": stats.fetched, "heroes": list.iter().map(HeroLine::json).collect::<Vec<_>>()});
    if list.is_empty() {
        body["problem"] = json!("No matches were found for this rank range.");
    } else if stats.stale {
        body["problem"] = json!(STALE_NOTE);
    }
    reply(200, body)
}

/// The shop's items and the item numbers of one hero (or of all heroes), for
/// a rank bracket: the two answers the hero page and the Items view share.
fn items_and_stats(hero: Option<u64>, bracket: Bracket, ctx: &Ctx) -> Result<(Cached, Cached), String> {
    let names = cached_json(ctx, &items_url(), ASSETS_AGE, slim_items)?;
    let stats = cached_json(ctx, &item_stats_url(hero, bracket, epoch(ctx.now)), STATS_AGE, slim_item_stats)?;
    Ok((names, stats))
}

/// Every shop item with its win rate and how often it is bought, over all
/// heroes. The pick rate needs the hero numbers (the same answer the hero
/// list uses); without them the list still shows, with matches only.
fn items_route(query: &str, ctx: &Ctx) -> (u16, String) {
    let Some(bracket) = parse_rank(query_param(query, "rank")) else { return bad("rank must be all, low, mid or high.") };
    let Ok((names, stats)) = items_and_stats(None, bracket, ctx) else { return unavailable() };
    let heroes = cached_json(ctx, &hero_stats_url(bracket, epoch(ctx.now)), STATS_AGE, slim_hero_stats).ok();
    let player_slots = heroes.as_ref().map(|h| totals(&rows::<HeroStat>(&h.text)).1).filter(|slots| *slots > 0);
    let list = item_list(&names.text, &stats.text);
    let mut body = json!({"updated": stats.fetched, "items": list.iter().map(|item| item.json(player_slots)).collect::<Vec<_>>()});
    if list.is_empty() {
        body["problem"] = json!("No matches were found for this rank range.");
    } else if stats.stale || heroes.as_ref().is_some_and(|h| h.stale) {
        body["problem"] = json!(STALE_NOTE);
    } else if player_slots.is_none() {
        body["problem"] = json!("Could not load pick rates.");
    }
    reply(200, body)
}

fn hero_route(query: &str, ctx: &Ctx) -> (u16, String) {
    let Some(bracket) = parse_rank(query_param(query, "rank")) else { return bad("rank must be all, low, mid or high.") };
    let Some(id) = query_param(query, "id").and_then(parse_id) else { return bad("id must be a hero number.") };
    let Ok(assets) = cached_json(ctx, &heroes_url(), ASSETS_AGE, slim_heroes) else { return unavailable() };
    let Some(name) = rows::<HeroAsset>(&assets.text).iter().find(|h| h.id == Some(id) && h.selectable()).and_then(|h| h.real_name().map(str::to_string)) else {
        return bad("There is no hero with this number.");
    };
    let now = epoch(ctx.now);
    let mut missing: Vec<&str> = Vec::new();
    let mut stale = false;
    let mut body = json!({"id": id, "name": name});

    // The hero's own numbers. Without them the page still shows the rest.
    let mut hero_matches = 0;
    match cached_json(ctx, &hero_stats_url(bracket, now), STATS_AGE, slim_hero_stats) {
        Ok(stats) => {
            stale |= stats.stale;
            match hero_list(&assets.text, &stats.text).into_iter().find(|h| h.id == id) {
                Some(line) => {
                    hero_matches = line.matches;
                    body["win_rate"] = json!(round1(line.win_rate));
                    body["pick_rate"] = json!(round1(line.pick_rate));
                    body["matches"] = json!(line.matches);
                }
                None => body["matches"] = json!(0),
            }
        }
        Err(_) => missing.push("the hero's numbers"),
    }

    body["items"] = match items_and_stats(Some(id), bracket, ctx) {
        Ok((names, stats)) => {
            stale |= stats.stale;
            top_items(&names.text, &stats.text, hero_matches).iter().map(Line::json).collect()
        }
        Err(_) => {
            missing.push("items");
            json!([])
        }
    };

    let (weak, strong) = match cached_json(ctx, &counters_url(bracket, now), STATS_AGE, slim_counters) {
        Ok(counters) => {
            stale |= counters.stale;
            matchups(&assets.text, &counters.text, id)
        }
        Err(_) => {
            missing.push("matchups");
            (Vec::new(), Vec::new())
        }
    };
    body["weak_against"] = weak.iter().map(Line::json).collect();
    body["strong_against"] = strong.iter().map(Line::json).collect();

    body["builds"] = match cached_json(ctx, &builds_url(id, now), STATS_AGE, slim_builds) {
        Ok(builds) => {
            let list = top_builds(&builds.text, id);
            let mut accounts: Vec<u64> = list.iter().filter_map(|b| b.author_account).collect();
            accounts.sort_unstable();
            accounts.dedup();
            // Author names are a nicety: without them the builds still show.
            let profiles = if accounts.is_empty() { None } else { cached_json(ctx, &profiles_url(&accounts), ASSETS_AGE, slim_profiles).ok() };
            list.iter()
                .map(|build| {
                    let mut entry = json!({"id": build.id, "name": build.name});
                    if let Some(author) = build.author_account.and_then(|a| author_name(&profiles.as_ref()?.text, a)) {
                        entry["author"] = json!(author);
                    }
                    if let Some(favorites) = build.favorites {
                        entry["favorites"] = json!(favorites);
                    }
                    entry
                })
                .collect()
        }
        Err(_) => {
            missing.push("builds");
            json!([])
        }
    };

    if !missing.is_empty() {
        body["problem"] = json!(format!("Could not load {}.", missing.join(", ")));
    } else if stale {
        body["problem"] = json!(STALE_NOTE);
    }
    reply(200, body)
}

const NO_MATCHES: &str = "No Deadlock matches were found for this account.";

/// A player's profile, and whether any of the player's own data could be
/// loaded. A part that fails is left empty and named in "problem".
fn profile(account: u64, ctx: &Ctx) -> (Value, bool) {
    let mut missing: Vec<&str> = Vec::new();
    let (mut stale, mut loaded) = (false, false);
    let heroes = cached_json(ctx, &heroes_url(), ASSETS_AGE, slim_heroes).map(|found| found.text).unwrap_or_default();
    let mut part = |url: String, slim: fn(&str) -> Option<String>, label: &'static str| match cached_json(ctx, &url, PLAYER_AGE, slim) {
        Ok(found) => {
            stale |= found.stale;
            loaded = true;
            Some(found.text)
        }
        Err(_) => {
            missing.push(label);
            None
        }
    };
    let history = part(history_url(account), slim_history, "matches");
    let rank = part(rank_url(account), slim_rank, "the rank");
    let records = part(player_heroes_url(account), slim_player_heroes, "hero records");

    let mut body = json!({"id": account});
    if let Some((tier, subrank)) = rank.as_deref().and_then(player_rank) {
        body["rank_tier"] = json!(tier);
        // The names of the ranks are only asked for a player who has one.
        if let Some(label) = cached_json(ctx, &ranks_url(), ASSETS_AGE, slim_ranks).ok().and_then(|ranks| rank_label(&ranks.text, tier, subrank)) {
            body["rank"] = json!(label);
        }
    }
    let (matches, wins, losses) = recent_matches(history.as_deref().unwrap_or("[]"), &heroes);
    let records = player_heroes(records.as_deref().unwrap_or("[]"), &heroes);
    let nothing_played = matches.is_empty() && records.is_empty();
    body["record"] = json!({"wins": wins, "losses": losses});
    body["matches"] = json!(matches);
    body["heroes"] = json!(records);

    // Mates and names are a nicety: without them the rest still shows. One
    // request gives the player's own name and the names of the mates.
    let mates = cached_json(ctx, &mates_url(account), PLAYER_AGE, slim_mates).map(|found| top_mates(&found.text)).unwrap_or_default();
    let mut accounts = vec![account];
    accounts.extend(mates.iter().map(|mate| mate.0));
    let names: Vec<Profile> = cached_json(ctx, &profiles_url(&accounts), ASSETS_AGE, slim_profiles).map(|found| rows(&found.text)).unwrap_or_default();
    if let Some(name) = profile_name(&names, account) {
        body["name"] = json!(name);
    }
    body["mates"] = mates
        .iter()
        .filter_map(|(id, matches, rate)| Some(json!({"id": id, "name": profile_name(&names, *id)?, "matches": matches, "win_rate": round1(*rate)})))
        .collect();

    if !missing.is_empty() {
        body["problem"] = json!(format!("Could not load {}.", missing.join(", ")));
    } else if stale {
        body["problem"] = json!(STALE_NOTE);
    } else if nothing_played {
        body["problem"] = json!(NO_MATCHES);
    }
    (body, loaded)
}

fn player_route(query: &str, ctx: &Ctx) -> (u16, String) {
    let Some(account) = query_param(query, "id").and_then(parse_account) else { return bad("id must be a Steam account number.") };
    match profile(account, ctx) {
        (body, true) => reply(200, body),
        _ => unavailable(),
    }
}

/// `account` is the Steam account found on this computer, or the reason why
/// there is none.
fn me_route(account: Result<u64, String>, ctx: &Ctx) -> (u16, String) {
    let account = match account {
        Ok(account) => account,
        Err(reason) => return reply(200, json!({"found": false, "reason": reason})),
    };
    let (mut body, loaded) = profile(account, ctx);
    body["found"] = json!(true);
    if !loaded {
        body["problem"] = json!(UNAVAILABLE);
    }
    reply(200, body)
}

fn search_route(query: &str, ctx: &Ctx) -> (u16, String) {
    let Some(text) = query_param(query, "q").and_then(search_text) else { return bad("q must be 1 to 40 characters.") };
    // "Nobody found" is a 404 there; here it is an empty list, kept like any
    // other answer.
    let fetch = |url: &str, limit: usize| match (ctx.fetch)(url, limit) {
        Err(e) if e.status == Some(404) => Ok(b"[]".to_vec()),
        other => other,
    };
    let ctx = Ctx { cache_dir: ctx.cache_dir, now: ctx.now, gate: ctx.gate, fetch: &fetch };
    let Ok(found) = cached_json(&ctx, &search_url(&text), SEARCH_AGE, slim_profiles) else { return unavailable() };
    let players: Vec<Value> = rows::<Profile>(&found.text)
        .iter()
        .filter_map(|p| {
            let id = p.account_id?;
            Some(json!({"id": id, "name": profile_name(std::slice::from_ref(p), id)?}))
        })
        .take(MAX_SEARCH_RESULTS)
        .collect();
    reply(200, json!({ "players": players }))
}

const NO_MATCH: &str = "That match is not available.";

/// One finished match for the review after it: both teams, each player's hero,
/// kills, deaths, assists and net worth, the richest first.
fn match_route(query: &str, ctx: &Ctx) -> (u16, String) {
    let Some(id) = query_param(query, "id").and_then(parse_match_id) else { return bad("id must be a match number.") };
    let url = match_url(id);
    // "No such match" is a 404 there; here it is an empty list that is kept
    // for two minutes, so a match that just ended is asked for again soon.
    let fetch = |url: &str, limit: usize| match (ctx.fetch)(url, limit) {
        Err(e) if e.status == Some(404) => Ok(b"[]".to_vec()),
        other => other,
    };
    let lenient = Ctx { cache_dir: ctx.cache_dir, now: ctx.now, gate: ctx.gate, fetch: &fetch };
    let waiting = std::fs::read_to_string(ctx.cache_dir.join("dl").join(cache_file_name(&url))).is_ok_and(|saved| rows::<MatchInfo>(&saved).is_empty());
    let Ok(found) = cached_json(&lenient, &url, if waiting { MATCH_WAIT_AGE } else { MATCH_AGE }, slim_match) else { return unavailable() };
    let Some(info) = rows::<MatchInfo>(&found.text).into_iter().find(|m| m.match_id == Some(id)) else {
        // An old "not there" that could not be asked again says nothing.
        return if found.stale { unavailable() } else { reply(404, json!({ "error": NO_MATCH })) };
    };

    let heroes = cached_json(ctx, &heroes_url(), ASSETS_AGE, slim_heroes).map(|found| found.text).ok();
    let hero_names = hero_names(heroes.as_deref().unwrap_or(""));
    let mut players = info.players.unwrap_or_default();
    players.retain(|p| p.team.is_some());
    let person =|p: &MatchPlayer| p.account_id.filter(|account| (1..=u64::from(u32::MAX)).contains(account));
    let mut accounts: Vec<u64> = players.iter().filter_map(person).collect();
    accounts.sort_unstable();
    accounts.dedup();
    // Names are a nicety, asked for all players at once: without them the
    // match still shows.
    let names: Vec<Profile> = if accounts.is_empty() { Vec::new() } else { cached_json(ctx, &profiles_url(&accounts), ASSETS_AGE, slim_profiles).map(|found| rows(&found.text)).unwrap_or_default() };

    let teams: Vec<Value> = (0..=1u64)
        .map(|team| {
            let mut list: Vec<&MatchPlayer> = players.iter().filter(|p| p.team == Some(team)).collect();
            list.sort_by_key(|p| std::cmp::Reverse(p.net_worth.unwrap_or(0)));
            let list: Vec<Value> = list
                .iter()
                .map(|p| {
                    let hero = p.hero_id.unwrap_or(0);
                    let mut line = json!({"hero_id": hero, "kills": p.kills.unwrap_or(0), "deaths": p.deaths.unwrap_or(0), "assists": p.assists.unwrap_or(0), "net_worth": p.net_worth.unwrap_or(0)});
                    if let Some(name) = hero_names.get(&hero) {
                        line["hero"] = json!(name);
                    }
                    if let Some(account) = person(p) {
                        line["id"] = json!(account);
                        if let Some(name) = profile_name(&names, account) {
                            line["name"] = json!(name);
                        }
                    }
                    line
                })
                .collect();
            let mut entry = json!({"team": team, "players": list});
            if let Some(winner) = info.winning_team {
                entry["won"] = json!(winner == team);
            }
            entry
        })
        .collect();

    let mut body = json!({"match_id": id, "teams": teams});
    let mut put = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            body[key] = value;
        }
    };
    put("win_team", info.winning_team.map(Value::from));
    put("minutes", info.duration_s.map(|s| json!((s + 30) / 60)));
    put("when", info.start_time.map(Value::from));
    put("mode", mode_label(info.match_mode.as_deref(), info.game_mode.as_deref()).map(Value::from));
    put("problem", heroes.is_none().then(|| json!("Could not load hero names.")));
    reply(200, body)
}

fn respond(path: &str, query: &str, ctx: &Ctx) -> Option<(u16, String)> {
    match path {
        "/api/dl/match" => Some(match_route(query, ctx)),
        "/api/dl/heroes" => Some(heroes_route(query, ctx)),
        "/api/dl/hero" => Some(hero_route(query, ctx)),
        "/api/dl/items" => Some(items_route(query, ctx)),
        "/api/dl/player" => Some(player_route(query, ctx)),
        "/api/dl/search" => Some(search_route(query, ctx)),
        "/api/dl/me" => Some(me_route(local_account(), ctx)),
        _ => None,
    }
}

fn icon_url(kind: &str, id: u64, ctx: &Ctx) -> Option<String> {
    match kind {
        "hero" => {
            let assets = cached_json(ctx, &heroes_url(), ASSETS_AGE, slim_heroes).ok()?;
            rows::<HeroAsset>(&assets.text).iter().find(|h| h.id == Some(id))?.icon().map(str::to_string)
        }
        "item" => {
            let assets = cached_json(ctx, &items_url(), ASSETS_AGE, slim_items).ok()?;
            rows::<ItemAsset>(&assets.text).iter().find(|i| i.id == Some(id))?.icon().map(str::to_string)
        }
        "rank" => {
            let assets = cached_json(ctx, &ranks_url(), ASSETS_AGE, slim_ranks).ok()?;
            rows::<RankAsset>(&assets.text).iter().find(|r| r.tier == Some(id))?.icon().map(str::to_string)
        }
        _ => None,
    }
}

fn image_with(kind: &str, id: &str, ctx: &Ctx) -> Option<(String, Vec<u8>)> {
    if !matches!(kind, "hero" | "item" | "rank") {
        return None;
    }
    let id = parse_id(id).filter(|id| kind != "rank" || *id <= MAX_RANK_TIER)?;
    let path = ctx.cache_dir.join("img").join("dl").join(format!("{kind}-{id}"));
    let picture = |bytes: Vec<u8>| (bytes.len() < MAX_IMAGE).then(|| sniff_image(&bytes)).flatten().map(|kind| (kind.to_string(), bytes));
    let saved = read_saved(&path, picture);
    if let Some((found, time)) = &saved {
        if is_fresh(*time, ctx.now, IMAGE_AGE) {
            return Some(found.clone());
        }
    }
    let fetched = (|| {
        let url = icon_url(kind, id, ctx).filter(|url| allowed_image_url(url))?;
        let _turn = ctx.gate.enter();
        let now = epoch(ctx.now);
        if ctx.gate.quiet(now) {
            return None;
        }
        match (ctx.fetch)(&url, MAX_IMAGE) {
            Ok(bytes) => {
                let found = picture(bytes)?;
                let _ = write_file(&path, &found.1, ctx.now);
                Some(found)
            }
            Err(e) => {
                if let Some(seconds) = e.pause {
                    ctx.gate.pause(now, seconds);
                }
                None
            }
        }
    })();
    fetched.or(saved.map(|(found, _)| found))
}

// ---------------------------------------------------------------------------
// The network, and the two functions the window's server calls
// ---------------------------------------------------------------------------

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
        ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent(concat!("lane-check/", env!("CARGO_PKG_VERSION")))
            // A status such as 503 is read here, with its Retry-After header.
            .http_status_as_error(false)
            .build()
            .into()
    })
}

/// One GET. No key, no account, no user data.
fn http_get(url: &str, limit: usize) -> Result<Vec<u8>, FetchError> {
    let network = |e: ureq::Error| FetchError { message: e.to_string(), pause: Some(ERROR_PAUSE), status: None };
    let mut response = agent().get(url).call().map_err(network)?;
    let status = response.status().as_u16();
    if status != 200 {
        let retry_after = response.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string);
        return Err(status_error(status, retry_after.as_deref()));
    }
    // A body that is too large or cut off: an error, but no reason to pause.
    response.body_mut().with_config().limit(limit as u64).read_to_vec().map_err(|e| FetchError { message: e.to_string(), pause: None, status: None })
}

/// For request paths starting with /api/dl/. `query` is the raw query string
/// (no '?'). Returns (status, JSON body); None for an unknown path.
///
/// - `/api/dl/heroes?rank=`, `/api/dl/hero?id=&rank=`, `/api/dl/items?rank=`:
///   statistics.
/// - `/api/dl/player?id=`: a player's profile, by account number or SteamID64.
/// - `/api/dl/me`: the profile of the Steam account signed in on this computer.
/// - `/api/dl/search?q=`: players by name.
/// - `/api/dl/match?id=`: one finished match, both teams, by match number.
pub fn api(path: &str, query: &str, cache_dir: &Path) -> Option<(u16, String)> {
    respond(path, query, &Ctx { cache_dir, now: SystemTime::now(), gate: &GATE, fetch: &http_get })
}

/// For /img/dl/{kind}/{id} with kind "hero", "item" or "rank" (the id of a
/// rank is its tier, 0 to 11). Returns (content type, bytes); None → 404.
pub fn image(kind: &str, id: &str, cache_dir: &Path) -> Option<(String, Vec<u8>)> {
    image_with(kind, id, &Ctx { cache_dir, now: SystemTime::now(), gate: &GATE, fetch: &http_get })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    const ICONS: &str = "https://assets-bucket.deadlock-api.com/assets-api-res/images";

    /// Cut from /v1/assets/heroes: three playable heroes (Violet still carries
    /// in_development), two that are not, and two broken rows.
    fn heroes_json() -> String {
        format!(
            r#"[
            {{"id":1,"class_name":"hero_inferno","name":"Infernus","player_selectable":true,"development_state":"release","disabled":false,"in_development":false,
              "images":{{"icon_hero_card":"{ICONS}/heroes/inferno_card.png","icon_image_small":"{ICONS}/heroes/inferno_sm.png","name_image":"{ICONS}/../icons/heroes/hero_names/infernus.svg"}}}},
            {{"id":2,"class_name":"hero_gigawatt","name":"Seven","player_selectable":true,"disabled":false,"in_development":false,"images":{{"icon_image_small_webp":"{ICONS}/heroes/gigawatt_sm.webp"}}}},
            {{"id":21,"class_name":"hero_kali","name":"Kali","player_selectable":false,"disabled":true,"in_development":false,"images":{{}}}},
            {{"id":38,"class_name":"hero_gunslinger","name":"Gunslinger","player_selectable":false,"disabled":true,"in_development":true}},
            {{"id":83,"name":"hero_testhero","player_selectable":true,"disabled":false}},
            {{"id":86,"class_name":"hero_violet","name":"Violet","player_selectable":true,"disabled":false,"in_development":true,"images":{{"icon_image_small":"http://example.com/violet.png"}}}},
            {{"name":"No number","player_selectable":true}},
            {{"id":90,"name":null,"player_selectable":true,"disabled":null}}
            ]"#
        )
    }

    /// Cut from /v1/analytics/hero-stats (real numbers for 1, 2 and 86), plus a
    /// disabled hero, an unknown hero, a row without matches and a broken row.
    const STATS: &str = r#"[
        {"hero_id":1,"bucket":0,"wins":1274835,"losses":1313346,"matches":2588181,"matches_per_bucket":2588181,"bucket_matches_since_first_day":85410073},
        {"hero_id":2,"bucket":0,"wins":1550059,"losses":1201783,"matches":2751842,"matches_per_bucket":2751842,"bucket_matches_since_first_day":85410073},
        {"hero_id":86,"bucket":0,"wins":696942,"losses":722259,"matches":1419201,"matches_per_bucket":1419201,"bucket_matches_since_first_day":85410073},
        {"hero_id":21,"bucket":0,"wins":300,"losses":200,"matches":500,"bucket_matches_since_first_day":85410073},
        {"hero_id":99,"bucket":0,"wins":10,"losses":10,"matches":20},
        {"hero_id":83,"wins":0,"losses":0,"matches":0},
        {"wins":5,"matches":9}
    ]"#;

    #[test]
    fn hero_list_keeps_playable_heroes_with_matches() {
        let list = hero_list(&heroes_json(), STATS);
        let ids: Vec<u64> = list.iter().map(|h| h.id).collect();
        // Best win rate first; Kali (disabled), 99 (unknown) and the test hero
        // (no matches, no real name) are out; Violet stays.
        assert_eq!(ids, vec![2, 1, 86]);
        let infernus = &list[1];
        assert_eq!(infernus.name, "Infernus");
        assert_eq!(infernus.matches, 2588181);
        assert_eq!(round1(infernus.win_rate), 49.3);
        assert_eq!(round1(infernus.pick_rate), 36.4);
        assert_eq!(round1(list[0].win_rate), 56.3);
        assert_eq!(infernus.json().to_string(), r#"{"id":1,"matches":2588181,"name":"Infernus","pick_rate":36.4,"win_rate":49.3}"#);
    }

    #[test]
    fn hero_list_survives_bad_input() {
        assert!(hero_list("not json", STATS).is_empty());
        assert!(hero_list(&heroes_json(), "{\"error\":\"x\"}").is_empty());
        assert!(hero_list(&heroes_json(), "[]").is_empty());
        // Zero matches: no division by zero, no row.
        assert!(hero_list(&heroes_json(), r#"[{"hero_id":1,"wins":0,"matches":0}]"#).is_empty());
        // Missing wins count as none; more wins than matches is capped.
        let list = hero_list(&heroes_json(), r#"[{"hero_id":1,"matches":10},{"hero_id":2,"wins":50,"matches":14}]"#);
        assert_eq!((list[0].id, list[0].win_rate), (2, 100.0));
        assert_eq!((list[1].id, list[1].win_rate), (1, 0.0));
    }

    #[test]
    fn pick_rates_add_up_to_twelve_heroes_per_match() {
        // 100 matches of 12 players: 24 heroes, each in 50 of them.
        let heroes: Vec<String> = (1..=24).map(|id| format!(r#"{{"id":{id},"name":"H{id}","player_selectable":true,"disabled":false}}"#)).collect();
        let stats: Vec<String> = (1..=24).map(|id| format!(r#"{{"hero_id":{id},"wins":25,"matches":50}}"#)).collect();
        let list = hero_list(&format!("[{}]", heroes.join(",")), &format!("[{}]", stats.join(",")));
        assert_eq!(list.len(), 24);
        assert!(list.iter().all(|h| h.pick_rate == 50.0 && h.win_rate == 50.0));
        assert_eq!(list.iter().map(|h| h.pick_rate).sum::<f64>(), 1200.0);

        assert_eq!(pick_rate(0, 1200), Some(0.0));
        assert_eq!(pick_rate(5, 0), None);
        assert_eq!(pick_rate(500, 1200), Some(100.0), "never above every match");
        assert_eq!(win_rate(1, 0), None);
        // The real sample: Infernus is in 36.4% of the 7.1 million matches.
        assert_eq!(round1(pick_rate(2588181, 85410073).unwrap()), 36.4);
    }

    #[test]
    fn a_hero_released_mid_range_uses_its_own_denominator() {
        let heroes = r#"[{"id":1,"name":"Old","player_selectable":true},{"id":2,"name":"New","player_selectable":true}]"#;
        // The new hero only existed for the last tenth of the matches: 200 of
        // 2,000. It was in half of those, as the old hero was in half of all.
        let stats = r#"[{"hero_id":1,"wins":50,"matches":1000,"bucket_matches_since_first_day":24000},
                        {"hero_id":2,"wins":50,"matches":100,"bucket_matches_since_first_day":2400}]"#;
        let list = hero_list(heroes, stats);
        assert_eq!(list.iter().map(|h| (h.id, h.pick_rate)).collect::<Vec<_>>(), vec![(2, 50.0), (1, 50.0)]);
        // A count smaller than the hero's own matches is not believed: the sum
        // of all heroes is used.
        let odd = r#"[{"hero_id":1,"wins":50,"matches":100,"bucket_matches_since_first_day":5},{"hero_id":2,"wins":50,"matches":2300}]"#;
        assert_eq!(hero_list(heroes, odd).iter().find(|h| h.id == 1).unwrap().pick_rate, 50.0);
    }

    #[test]
    fn rank_brackets() {
        assert_eq!(parse_rank(None), Some(Bracket::All));
        assert_eq!(parse_rank(Some("")), Some(Bracket::All));
        assert_eq!(parse_rank(Some("all")), Some(Bracket::All));
        assert_eq!(parse_rank(Some("low")), Some(Bracket::Low));
        assert_eq!(parse_rank(Some("mid")), Some(Bracket::Mid));
        assert_eq!(parse_rank(Some("high")), Some(Bracket::High));
        assert_eq!(parse_rank(Some("HIGH")), None);
        assert_eq!(parse_rank(Some("eternus")), None);
        assert_eq!(badge_range(Bracket::All), None);
        // Together the three cover every badge from 11 to 116, with no overlap.
        let (low, mid, high) = (badge_range(Bracket::Low).unwrap(), badge_range(Bracket::Mid).unwrap(), badge_range(Bracket::High).unwrap());
        assert_eq!((low.0, high.1), (11, 116));
        assert!(low.1 < mid.0 && mid.1 < high.0);
        assert_eq!((mid.0 / 10 - low.1 / 10, high.0 / 10 - mid.1 / 10), (1, 1), "no rank is skipped");
    }

    #[test]
    fn addresses_are_stable_within_a_day() {
        let morning = 1_798_200_000; // some moment
        let day_start = morning / DAY * DAY;
        assert_eq!(days_ago(morning, 30), day_start - 30 * DAY);
        assert_eq!(days_ago(day_start, 30), days_ago(day_start + DAY - 1, 30));
        assert_ne!(days_ago(day_start, 30), days_ago(day_start + DAY, 30));
        assert_eq!(days_ago(5, 30), 0);
        assert_eq!(hero_stats_url(Bracket::All, morning), format!("{BASE}/v1/analytics/hero-stats?min_unix_timestamp={}", day_start - 30 * DAY));
        assert!(hero_stats_url(Bracket::Low, morning).ends_with("&min_average_badge=11&max_average_badge=46"));
        assert!(counters_url(Bracket::High, morning).ends_with("&min_average_badge=81&max_average_badge=116"));
        assert!(item_stats_url(Some(7), Bracket::Mid, morning).contains("item-stats?hero_id=7&min_unix_timestamp="));
        assert!(item_stats_url(Some(7), Bracket::Mid, morning).ends_with("&min_average_badge=51&max_average_badge=76"));
        assert_eq!(item_stats_url(None, Bracket::All, morning), format!("{BASE}/v1/analytics/item-stats?min_unix_timestamp={}", day_start - 30 * DAY));
        assert!(item_stats_url(None, Bracket::High, morning).ends_with("&min_average_badge=81&max_average_badge=116"));
        assert_eq!(
            builds_url(7, morning),
            format!("{BASE}/v1/builds?hero_id=7&sort_by=favorites&sort_direction=desc&limit=5&only_latest=true&min_unix_timestamp={}", day_start - 180 * DAY)
        );
        assert_eq!(profiles_url(&[3, 44]), format!("{BASE}/v1/players/steam?account_ids=3,44"));
    }

    #[test]
    fn query_strings() {
        assert_eq!(query_param("id=5&rank=low", "rank"), Some("low"));
        assert_eq!(query_param("id=5&rank=low", "id"), Some("5"));
        assert_eq!(query_param("rank=low&rank=high", "rank"), Some("low"), "the first one counts");
        assert_eq!(query_param("", "rank"), None);
        assert_eq!(query_param("ranked=1", "rank"), None);
        assert_eq!(query_param("rank", "rank"), Some(""));
        assert_eq!(query_param("a=b=c", "a"), Some("b=c"));
        assert_eq!(parse_id("15"), Some(15));
        assert_eq!(parse_id("4294967295"), Some(4294967295));
        for bad in ["", "-1", "+1", "1.0", " 1", "1%20", "12345678901", "abc", "٣"] {
            assert_eq!(parse_id(bad), None, "{bad:?}");
        }
    }

    /// Cut from /v1/assets/items/by-type/upgrade, with the odd kinds added.
    fn items_json() -> String {
        format!(
            r#"[
            {{"type":"upgrade","id":7409189,"class_name":"upgrade_soaring_spirit","name":"Improved Spirit","shop_image":"{ICONS}/items/spirit/improved_spirit.png","item_slot_type":"spirit","item_tier":2,"shopable":true,"cost":1600,"is_active_item":false}},
            {{"type":"upgrade","id":26002154,"class_name":"upgrade_melee_charge","name":"Melee Charge","shop_image":"{ICONS}/items/weapon/melee_charge.png","item_slot_type":"weapon","item_tier":2,"shopable":true,"cost":1600}},
            {{"type":"upgrade","id":3919289022,"class_name":"upgrade_ethereal_bullets","name":"Mercurial Magnum","image":"{ICONS}/upgrades/mercurial.png","item_slot_type":"weapon","item_tier":3,"shopable":true,"cost":3200}},
            {{"type":"upgrade","id":230297145,"class_name":"upgrade_eternal_gift","name":"Eternal Gift","item_slot_type":"gift","shopable":true}},
            {{"type":"upgrade","id":4022609210,"class_name":"upgrade_white_elephant_gift","name":"upgrade_white_elephant_gift","shopable":true}},
            {{"type":"upgrade","id":111,"class_name":"upgrade_old","name":"Removed Item","shopable":false}},
            {{"type":"ability","id":2521299219,"class_name":"ability_golden_idol","name":"Soul Urn","image":"{ICONS}/abilities/wraith_lift.png"}},
            {{"type":"weapon","id":222,"name":"Some Gun","shopable":true}},
            {{"type":"upgrade","name":"No number","shopable":true}}
            ]"#
        )
    }

    /// Cut from /v1/analytics/item-stats?hero_id=1 (the first two are real rows).
    const ITEM_STATS: &str = r#"[
        {"item_id":7409189,"bucket":0,"wins":1198596,"losses":1227079,"matches":2425675,"players":560323,"avg_buy_time_s":427.88,"sold":1365471},
        {"item_id":26002154,"bucket":0,"wins":20049,"losses":22700,"matches":42749,"players":19282},
        {"item_id":3919289022,"wins":124283,"losses":94525,"matches":218808},
        {"item_id":230297145,"wins":1129,"losses":524,"matches":1653},
        {"item_id":4022609210,"wins":253000,"matches":500000},
        {"item_id":111,"wins":400000,"matches":500000},
        {"item_id":2521299219,"wins":400000,"matches":500000},
        {"item_id":222,"wins":400000,"matches":500000},
        {"item_id":999,"wins":400000,"matches":500000},
        {"wins":3}
    ]"#;

    #[test]
    fn top_items_need_a_real_sample_and_a_shop_entry() {
        let list = top_items(&items_json(), ITEM_STATS, 2588181);
        // Melee Charge (1.7% of matches) and Eternal Gift (0.1%, 68% wins) are
        // under the 5% floor; the unnamed event item, the removed item, the
        // ability, the weapon and the unknown id are not shop entries.
        let names: Vec<&str> = list.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, vec!["Mercurial Magnum", "Improved Spirit"]);
        assert_eq!(list[0].json().to_string(), r#"{"id":3919289022,"matches":218808,"name":"Mercurial Magnum","win_rate":56.8}"#);
        assert_eq!(round1(list[1].win_rate), 49.4);
        // A hero with few matches: the floor never drops under 50 matches.
        let small = r#"[{"item_id":7409189,"wins":30,"matches":49},{"item_id":26002154,"wins":20,"matches":50}]"#;
        assert_eq!(top_items(&items_json(), small, 100).iter().map(|l| l.id).collect::<Vec<_>>(), vec![26002154]);
        // Matches unknown (0): the most bought item stands in.
        assert_eq!(top_items(&items_json(), ITEM_STATS, 0).len(), 2);
        assert!(top_items(&items_json(), "nope", 100).is_empty());
        assert!(top_items("nope", ITEM_STATS, 100).is_empty());
    }

    #[test]
    fn top_items_stop_at_twelve() {
        let items: Vec<String> = (1..=20).map(|id| format!(r#"{{"type":"upgrade","id":{id},"name":"Item {id}","class_name":"upgrade_{id}","shopable":true}}"#)).collect();
        let stats: Vec<String> = (1..=20).map(|id| format!(r#"{{"item_id":{id},"wins":{},"matches":1000}}"#, 400 + id * 10)).collect();
        let list = top_items(&format!("[{}]", items.join(",")), &format!("[{}]", stats.join(",")), 2000);
        assert_eq!(list.len(), 12);
        assert_eq!(list.iter().map(|l| l.id).collect::<Vec<_>>(), (9..=20).rev().collect::<Vec<u64>>());
    }

    #[test]
    fn the_item_list_is_every_shop_item_with_a_sample() {
        let list = item_list(&items_json(), ITEM_STATS);
        // No share-of-matches floor here, so Melee Charge and Eternal Gift
        // stay. The unnamed event item, the removed item, the ability, the
        // weapon and the unknown id 999 are still not shop entries.
        let names: Vec<&str> = list.iter().map(|item| item.line.name.as_str()).collect();
        assert_eq!(names, vec!["Eternal Gift", "Mercurial Magnum", "Improved Spirit", "Melee Charge"]);
        assert_eq!(list[1].json(None), json!({"id": 3919289022u64, "name": "Mercurial Magnum", "win_rate": 56.8, "matches": 218808, "slot": "weapon", "tier": 3, "cost": 3200}));
        assert_eq!(list[2].json(Some(4851350))["pick_rate"], json!(50.0));
        // A category the shop does not have, no tier and no price: left out.
        assert_eq!(list[0].json(Some(0)), json!({"id": 230297145, "name": "Eternal Gift", "win_rate": 68.3, "matches": 1653}));
        // Under 50 matches is no sample.
        let small = r#"[{"item_id":7409189,"wins":30,"matches":49},{"item_id":26002154,"wins":20,"matches":50},{"item_id":26002154,"wins":5,"matches":10}]"#;
        let list = item_list(&items_json(), small);
        assert_eq!(list.iter().map(|item| (item.line.id, item.line.matches)).collect::<Vec<_>>(), vec![(26002154, 60)]);
        assert!(item_list(&items_json(), "nope").is_empty());
        assert!(item_list("nope", ITEM_STATS).is_empty());
    }

    #[test]
    fn buy_rates_are_a_share_of_players() {
        assert_eq!(buy_rate(25, 100), Some(25.0));
        assert_eq!(buy_rate(0, 100), Some(0.0));
        assert_eq!(buy_rate(300, 100), Some(100.0), "never over 100%");
        assert_eq!(buy_rate(5, 0), None);
    }

    fn matchup_heroes() -> String {
        let heroes: Vec<String> = (1..=14).map(|id| format!(r#"{{"id":{id},"name":"H{id}","player_selectable":true,"disabled":{}}}"#, id == 14)).collect();
        format!("[{}]", heroes.join(","))
    }

    #[test]
    fn matchups_pick_the_five_lowest_and_highest() {
        // Hero 1 against 2..=13: win rates 40%, 42%, ... 62%. Then the odd
        // rows: a tiny sample, a disabled enemy, an unknown enemy, itself,
        // another hero's row and a broken row.
        let mut counters: Vec<String> = (2..=13).map(|id| format!(r#"{{"hero_id":1,"enemy_hero_id":{id},"wins":{},"matches_played":1000,"kills":5}}"#, 360 + id * 20)).collect();
        counters.push(r#"{"hero_id":1,"enemy_hero_id":12,"wins":0,"matches_played":0}"#.to_string());
        counters.push(r#"{"hero_id":1,"enemy_hero_id":14,"wins":1,"matches_played":1000}"#.to_string());
        counters.push(r#"{"hero_id":1,"enemy_hero_id":77,"wins":999,"matches_played":1000}"#.to_string());
        counters.push(r#"{"hero_id":1,"enemy_hero_id":1,"wins":999,"matches_played":1000}"#.to_string());
        counters.push(r#"{"hero_id":2,"enemy_hero_id":1,"wins":999,"matches_played":1000}"#.to_string());
        counters.push(r#"{"hero_id":1,"wins":5}"#.to_string());
        let (weak, strong) = matchups(&matchup_heroes(), &format!("[{}]", counters.join(",")), 1);
        assert_eq!(weak.iter().map(|l| l.id).collect::<Vec<_>>(), vec![2, 3, 4, 5, 6]);
        assert_eq!(strong.iter().map(|l| l.id).collect::<Vec<_>>(), vec![13, 12, 11, 10, 9]);
        assert_eq!(weak[0].json().to_string(), r#"{"id":2,"matches":1000,"name":"H2","win_rate":40.0}"#);
        assert_eq!(strong[0].win_rate, 62.0);
    }

    #[test]
    fn matchups_need_a_sample_and_never_repeat_an_enemy() {
        // 199 matches is under the floor of 200.
        let few = r#"[{"hero_id":1,"enemy_hero_id":2,"wins":10,"matches_played":199},{"hero_id":1,"enemy_hero_id":3,"wins":100,"matches_played":200}]"#;
        let (weak, strong) = matchups(&matchup_heroes(), few, 1);
        assert_eq!((weak.len(), strong.len()), (1, 0));
        assert_eq!(weak[0].id, 3);
        // With many matches the floor is 0.5% of them.
        let share = r#"[{"hero_id":1,"enemy_hero_id":2,"wins":10,"matches_played":499},{"hero_id":1,"enemy_hero_id":3,"wins":50000,"matches_played":100000}]"#;
        assert_eq!(matchups(&matchup_heroes(), share, 1).0.iter().map(|l| l.id).collect::<Vec<_>>(), vec![3]);
        // Seven enemies: the lower four weak, the other three strong.
        let seven: Vec<String> = (2..=8).map(|id| format!(r#"{{"hero_id":1,"enemy_hero_id":{id},"wins":{},"matches_played":1000}}"#, id * 100)).collect();
        let (weak, strong) = matchups(&matchup_heroes(), &format!("[{}]", seven.join(",")), 1);
        assert_eq!(weak.iter().map(|l| l.id).collect::<Vec<_>>(), vec![2, 3, 4, 5]);
        assert_eq!(strong.iter().map(|l| l.id).collect::<Vec<_>>(), vec![8, 7, 6]);
        // Nothing for a hero without rows, or with a broken answer.
        assert_eq!(matchups(&matchup_heroes(), few, 9), (vec![], vec![]));
        assert_eq!(matchups(&matchup_heroes(), "{}", 1), (vec![], vec![]));
    }

    /// Cut from /v1/builds (the first two are real rows, long parts removed).
    const BUILDS: &str = r#"[
        {"hero_build":{"hero_id":1,"hero_build_id":854356,"author_account_id":1004874093,"last_updated_timestamp":1791302025,"publish_timestamp":1791302025,"name":"Sockin-em Supernova Style","language":0,"version":1,"tags":[3401565923],"development_build":null},"num_favorites":28,"num_ignores":null,"num_reports":null,"num_weekly_favorites":null,"rollup_category":null},
        {"hero_build":{"hero_id":1,"hero_build_id":682651,"author_account_id":1044484875,"last_updated_timestamp":1790784059,"name":"Wally west. (Roam Infernus)","language":0,"version":38},"num_favorites":44,"num_weekly_favorites":null},
        {"hero_build":{"hero_id":1,"hero_build_id":682651,"author_account_id":1044484875,"name":"Wally west, older version","version":37},"num_favorites":40},
        {"hero_build":{"hero_id":2,"hero_build_id":5,"name":"Another hero's build"},"num_favorites":99999},
        {"hero_build":{"hero_id":1,"hero_build_id":6,"name":"   "},"num_favorites":500},
        {"hero_build":{"hero_id":1,"hero_build_id":7,"author_account_id":0,"name":"No favorites count"},"num_favorites":null},
        {"hero_build":{"hero_id":1,"name":"No number"},"num_favorites":600},
        {"num_favorites":700},
        {"hero_build":null}
    ]"#;

    #[test]
    fn builds_are_the_most_favorited_for_the_hero() {
        let list = top_builds(BUILDS, 1);
        assert_eq!(list.iter().map(|b| b.id).collect::<Vec<_>>(), vec![682651, 854356, 7]);
        assert_eq!(list[0], BuildLine { id: 682651, name: "Wally west. (Roam Infernus)".to_string(), author_account: Some(1044484875), favorites: Some(44) });
        assert_eq!((list[2].author_account, list[2].favorites), (None, None));
        assert!(top_builds(BUILDS, 3).is_empty());
        assert!(top_builds("[]", 1).is_empty());
        assert!(top_builds("{\"error\":1}", 1).is_empty());
        // Only five.
        let many: Vec<String> = (1..=9).map(|id| format!(r#"{{"hero_build":{{"hero_id":1,"hero_build_id":{id},"name":"B{id}"}},"num_favorites":{id}}}"#)).collect();
        assert_eq!(top_builds(&format!("[{}]", many.join(",")), 1).iter().map(|b| b.id).collect::<Vec<_>>(), vec![9, 8, 7, 6, 5]);
    }

    const PROFILES: &str = r#"[{"account_id":1044484875,"personaname":"Big Belly Man","profileurl":"https://example.com/","realname":null,"friends":[{"account_id":5}]},
        {"account_id":1004874093,"personaname":"  "},{"personaname":"Nobody"}]"#;

    #[test]
    fn author_names_and_what_is_kept_of_a_profile() {
        assert_eq!(author_name(PROFILES, 1044484875).as_deref(), Some("Big Belly Man"));
        assert_eq!(author_name(PROFILES, 1004874093), None);
        assert_eq!(author_name(PROFILES, 5), None);
        assert_eq!(author_name("oops", 5), None);
        // Only the number and the display name reach the disk.
        assert_eq!(slim_profiles(PROFILES).unwrap(), r#"[{"account_id":1044484875,"personaname":"Big Belly Man"},{"account_id":1004874093,"personaname":"  "}]"#);
    }

    #[test]
    fn answers_are_checked_and_cut_down() {
        let heroes = slim_heroes(&heroes_json()).unwrap();
        assert!(!heroes.contains("class_name") && !heroes.contains("name_image") && !heroes.contains("No number"));
        assert_eq!(hero_list(&heroes, STATS).len(), 3, "the cut-down copy works like the original");
        assert_eq!(slim_heroes(&heroes).unwrap(), heroes, "cutting down twice changes nothing");
        let items = slim_items(&items_json()).unwrap();
        assert!(!items.contains("Soul Urn") && !items.contains("Removed Item") && !items.contains("white_elephant") && !items.contains("is_active_item"));
        assert_eq!(slim_items(&items).unwrap(), items);
        assert_eq!(top_items(&items, ITEM_STATS, 2588181).len(), 2);
        assert_eq!(item_list(&items, ITEM_STATS), item_list(&items_json(), ITEM_STATS));
        // A copy saved before the shop category was kept does not count.
        assert_eq!(slim_items(r#"[{"type":"upgrade","id":1,"class_name":"upgrade_a","name":"A","shopable":true}]"#), None);
        assert_eq!(slim_hero_stats(STATS).unwrap().matches("hero_id").count(), 6);
        assert!(!slim_item_stats(ITEM_STATS).unwrap().contains("avg_buy_time_s"));
        assert_eq!(slim_builds(BUILDS).unwrap().matches("hero_build_id").count(), 6);
        assert_eq!(slim_counters(r#"[{"hero_id":1,"enemy_hero_id":2,"wins":3,"matches_played":4,"kills":9},{"hero_id":1}]"#).unwrap(), r#"[{"hero_id":1,"enemy_hero_id":2,"wins":3,"matches_played":4}]"#);
        // Names and icons must have rows; statistics may be empty.
        for garbage in ["", "<html>busy</html>", "{\"error\":\"rate limited\"}", "[1,2]", "[{\"id\":1"] {
            assert_eq!(slim_heroes(garbage), None, "{garbage}");
            assert_eq!(slim_items(garbage), None, "{garbage}");
            assert_eq!(slim_hero_stats(garbage), None, "{garbage}");
            assert_eq!(slim_builds(garbage), None, "{garbage}");
        }
        assert_eq!(slim_heroes("[]"), None);
        assert_eq!(slim_items("[]"), None);
        assert_eq!(slim_hero_stats("[]").as_deref(), Some("[]"));
        assert_eq!(slim_builds("[]").as_deref(), Some("[]"));
    }

    #[test]
    fn freshness() {
        let now = SystemTime::now();
        let hour = Duration::from_secs(3600);
        assert!(is_fresh(now, now, hour));
        assert!(is_fresh(now - Duration::from_secs(3599), now, hour));
        assert!(!is_fresh(now - hour, now, hour));
        assert!(!is_fresh(now - hour * 30, now, hour));
        assert!(!is_fresh(now + Duration::from_secs(1), now, hour), "a file from the future is not trusted");
        assert!(is_fresh(now - hour * 23, now, ASSETS_AGE));
        assert!(!is_fresh(now - hour * 23, now, STATS_AGE));
    }

    #[test]
    fn cache_file_names_are_safe_and_stable() {
        let name = cache_file_name("https://api.deadlock-api.com/v1/analytics/hero-stats?min_unix_timestamp=1795564800&min_average_badge=11");
        assert!(name.starts_with("analytics-hero-stats-") && name.ends_with(".json"), "{name}");
        assert_eq!(name.len(), "analytics-hero-stats-".len() + 16 + ".json".len());
        // The same tomorrow, when only the day in the address moved.
        assert_eq!(name, cache_file_name("https://api.deadlock-api.com/v1/analytics/hero-stats?min_unix_timestamp=1795651200&min_average_badge=11"));
        // Different for another rank, hero or route.
        let other = [
            "https://api.deadlock-api.com/v1/analytics/hero-stats?min_unix_timestamp=1795564800&min_average_badge=51",
            "https://api.deadlock-api.com/v1/analytics/hero-stats?min_unix_timestamp=1795564800",
            "https://api.deadlock-api.com/v1/analytics/item-stats?hero_id=1&min_unix_timestamp=1795564800",
            "https://api.deadlock-api.com/v1/analytics/item-stats?hero_id=11&min_unix_timestamp=1795564800",
            "https://api.deadlock-api.com/v1/analytics/item-stats?hero_id=1&min_unix_timestamp=1795564800&min_average_badge=1",
        ];
        let mut names: Vec<String> = other.iter().map(|u| cache_file_name(u)).collect();
        names.push(name);
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 6);
        // Nothing that could leave the folder, whatever the address is.
        for odd in ["https://x/../../etc/passwd?a=..\\..", "", "no scheme", "https://x/C:\\nul?<>|*\"", "https://x/v1/ünï/çödé", &"https://x/".repeat(50)] {
            let name = cache_file_name(odd);
            assert!(name.len() <= 40 + 1 + 16 + 5 && name.ends_with(".json"), "{name}");
            assert!(name.trim_end_matches(".json").chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'), "{name}");
        }
        assert!(cache_file_name("https://api.deadlock-api.com/v1/assets/heroes").starts_with("assets-heroes-"));
        assert!(cache_file_name("https://api.deadlock-api.com/v1/assets/items/by-type/upgrade").starts_with("assets-items-by-type-upgrade-"));
    }

    #[test]
    fn busy_answers_set_a_pause() {
        assert_eq!(retry_after_seconds(Some("120")), 120);
        assert_eq!(retry_after_seconds(Some(" 7 ")), 7);
        assert_eq!(retry_after_seconds(Some("0")), 1);
        assert_eq!(retry_after_seconds(Some("999999")), MAX_RETRY);
        assert_eq!(retry_after_seconds(Some("Wed, 21 Oct 2026 07:28:00 GMT")), DEFAULT_RETRY);
        assert_eq!(retry_after_seconds(Some("-5")), DEFAULT_RETRY);
        assert_eq!(retry_after_seconds(None), DEFAULT_RETRY);
        assert_eq!(status_error(503, Some("30")).pause, Some(30));
        assert_eq!(status_error(504, None).pause, Some(DEFAULT_RETRY));
        assert_eq!(status_error(429, Some("1")).pause, Some(1));
        assert_eq!(status_error(500, Some("30")).pause, Some(ERROR_PAUSE));
        assert_eq!(status_error(400, None).pause, None);
        assert_eq!(status_error(404, Some("30")).pause, None);
    }

    #[test]
    fn image_addresses_and_kinds() {
        assert!(allowed_image_url("https://assets-bucket.deadlock-api.com/assets-api-res/images/heroes/inferno_sm.png"));
        for bad in [
            "http://assets-bucket.deadlock-api.com/a.png",
            "https://assets-bucket.deadlock-api.com",
            "https://assets-bucket.deadlock-api.com/",
            "https://assets-bucket.deadlock-api.com.example.com/a.png",
            "https://example.com/assets-bucket.deadlock-api.com/a.png",
            "https://user@assets-bucket.deadlock-api.com/a.png",
            "https://assets-bucket.deadlock-api.com:8443/a.png",
            "https://ASSETS-bucket.deadlock-api.com/a.png",
            "https://assets-bucket.deadlock-api.com/a b.png",
            "https://assets-bucket.deadlock-api.com/a\n.png",
            "//assets-bucket.deadlock-api.com/a.png",
            "file:///a.png",
            "",
        ] {
            assert!(!allowed_image_url(bad), "{bad:?}");
        }
        assert_eq!(sniff_image(PNG), Some("image/png"));
        assert_eq!(sniff_image(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0]), Some("image/jpeg"));
        assert_eq!(sniff_image(b"RIFF\x10\x00\x00\x00WEBPVP8 "), Some("image/webp"));
        for bad in [&b"<svg xmlns='http://www.w3.org/2000/svg'/>"[..], b"<html>", b"GIF89a", b"RIFF\x10\x00\x00\x00WAVE", b"\x89PNG", b""] {
            assert_eq!(sniff_image(bad), None, "{bad:?}");
        }
        // Heroes and items give a picture address only from the allowed host.
        let heroes: Vec<HeroAsset> = rows(&heroes_json());
        assert_eq!(heroes[0].icon(), Some(format!("{ICONS}/heroes/inferno_sm.png").as_str()));
        assert_eq!(heroes[1].icon(), Some(format!("{ICONS}/heroes/gigawatt_sm.webp").as_str()));
        assert_eq!(heroes[2].icon(), None);
        assert_eq!(heroes.iter().find(|h| h.id == Some(86)).unwrap().icon(), None, "http and another host");
    }

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];

    // --- the routes, with a fake network -----------------------------------

    /// A text to look for in the address, and what to answer when it is there.
    type Rule = (&'static str, Result<Vec<u8>, FetchError>);

    /// A fake API: the first rule whose text is in the address answers.
    struct Fake {
        rules: RefCell<Vec<Rule>>,
        asked: RefCell<Vec<String>>,
        calls: Cell<usize>,
    }

    impl Fake {
        fn new() -> Fake {
            let counters = r#"[{"hero_id":1,"enemy_hero_id":2,"wins":45000,"matches_played":100000},{"hero_id":1,"enemy_hero_id":86,"wins":52000,"matches_played":100000},{"hero_id":1,"enemy_hero_id":21,"wins":1,"matches_played":100000}]"#;
            let fake = Fake { rules: RefCell::new(Vec::new()), asked: RefCell::new(Vec::new()), calls: Cell::new(0) };
            fake.set("/v1/assets/heroes", Ok(heroes_json().into_bytes()));
            fake.set("/v1/assets/items/by-type/upgrade", Ok(items_json().into_bytes()));
            fake.set("/v1/analytics/hero-stats", Ok(STATS.as_bytes().to_vec()));
            fake.set("/v1/analytics/hero-counter-stats", Ok(counters.as_bytes().to_vec()));
            fake.set("/v1/analytics/item-stats", Ok(ITEM_STATS.as_bytes().to_vec()));
            fake.set("/v1/builds", Ok(BUILDS.as_bytes().to_vec()));
            fake.set("/v1/players/steam", Ok(PROFILES.as_bytes().to_vec()));
            fake.set("/images/", Ok(PNG.to_vec()));
            fake
        }
        fn set(&self, part: &'static str, answer: Result<Vec<u8>, FetchError>) {
            let mut rules = self.rules.borrow_mut();
            rules.retain(|(p, _)| *p != part);
            // The newest rule is looked at first.
            rules.insert(0, (part, answer));
        }
        fn fail(&self, part: &'static str, pause: Option<u64>) {
            self.set(part, Err(FetchError { message: "down".to_string(), pause, status: None }));
        }
        fn get(&self, url: &str, _limit: usize) -> Result<Vec<u8>, FetchError> {
            self.calls.set(self.calls.get() + 1);
            self.asked.borrow_mut().push(url.to_string());
            self.rules.borrow().iter().find(|(part, _)| url.contains(part)).map(|(_, answer)| answer.clone()).unwrap_or(Err(FetchError { message: "404".to_string(), pause: None, status: Some(404) }))
        }
    }

    fn call(fake: &Fake, gate: &Gate, dir: &Path, now: SystemTime, path: &str, query: &str) -> (u16, Value) {
        let fetch = |url: &str, limit: usize| fake.get(url, limit);
        let (status, body) = respond(path, query, &Ctx { cache_dir: dir, now, gate, fetch: &fetch }).expect("a known path");
        (status, serde_json::from_str(&body).expect("the body is JSON"))
    }

    fn picture(fake: &Fake, gate: &Gate, dir: &Path, now: SystemTime, kind: &str, id: &str) -> Option<(String, Vec<u8>)> {
        let fetch = |url: &str, limit: usize| fake.get(url, limit);
        image_with(kind, id, &Ctx { cache_dir: dir, now, gate, fetch: &fetch })
    }

    #[test]
    fn heroes_route_answers_and_caches() {
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/heroes", "rank=all");
        assert_eq!(status, 200);
        assert_eq!(body["updated"], json!(epoch(now)));
        assert_eq!(body["heroes"].as_array().unwrap().len(), 3);
        assert_eq!(body["heroes"][0], json!({"id": 2, "name": "Seven", "matches": 2751842, "win_rate": 56.3, "pick_rate": 38.7}));
        assert!(body.get("problem").is_none());
        assert_eq!(fake.calls.get(), 2);
        assert!(fake.asked.borrow()[1].contains("hero-stats?min_unix_timestamp=") && !fake.asked.borrow()[1].contains("badge"));

        // Again within the hour: nothing is asked.
        let soon = now + Duration::from_secs(3500);
        let (_, again) = call(&fake, &gate, dir.path(), soon, "/api/dl/heroes", "");
        assert_eq!(again, body);
        assert_eq!(fake.calls.get(), 2);
        // Another rank is another request, with the badge range.
        call(&fake, &gate, dir.path(), soon, "/api/dl/heroes", "rank=high");
        assert_eq!(fake.calls.get(), 3);
        assert!(fake.asked.borrow()[2].ends_with("&min_average_badge=81&max_average_badge=116"));
        // After the hour: statistics again, names not (a day).
        let later = now + Duration::from_secs(3700);
        let (_, body) = call(&fake, &gate, dir.path(), later, "/api/dl/heroes", "rank=all");
        assert_eq!(fake.calls.get(), 4);
        assert_eq!(body["updated"], json!(epoch(later)));
        // Two files for statistics, one for names; no temporary file is left.
        let mut files: Vec<String> = std::fs::read_dir(dir.path().join("dl")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        files.sort();
        assert_eq!(files.len(), 3, "{files:?}");
        assert!(files.iter().all(|f| f.ends_with(".json")));
        assert!(!std::fs::read_to_string(dir.path().join("dl").join(&files[0])).unwrap().contains("matches_per_bucket"));
    }

    #[test]
    fn bad_requests_are_400_and_unknown_paths_are_none() {
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        let fetch = |url: &str, limit: usize| fake.get(url, limit);
        let ctx = Ctx { cache_dir: dir.path(), now, gate: &gate, fetch: &fetch };
        for path in ["/api/dl/", "/api/dl/heroes/", "/api/dl/hero/1", "/api/dl/other", "/api/state", ""] {
            assert!(respond(path, "", &ctx).is_none(), "{path}");
        }
        for (path, query) in [("/api/dl/heroes", "rank=best"), ("/api/dl/items", "rank=best"), ("/api/dl/items", "rank=High"), ("/api/dl/items", "rank=low,high"), ("/api/dl/hero", "id=1&rank=LOW"), ("/api/dl/hero", ""), ("/api/dl/hero", "id="), ("/api/dl/hero", "id=abc"), ("/api/dl/hero", "id=-1"), ("/api/dl/hero", "id=1.5")] {
            let (status, body) = call(&fake, &gate, dir.path(), now, path, query);
            assert_eq!(status, 400, "{path}?{query}");
            assert!(body["error"].as_str().is_some_and(|e| !e.is_empty()));
        }
        assert_eq!(fake.calls.get(), 0, "a bad request asks the API nothing");
        // Unknown, disabled and unfinished heroes.
        for id in ["999", "21", "38", "83"] {
            let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/hero", &format!("id={id}"));
            assert_eq!((status, body["error"].as_str()), (400, Some("There is no hero with this number.")), "{id}");
        }
        assert_eq!(fake.calls.get(), 1, "only the names were needed");
    }

    #[test]
    fn items_route_answers_and_caches() {
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/items", "rank=all");
        assert_eq!(status, 200);
        assert_eq!(body["updated"], json!(epoch(now)));
        // Best win rate first. The pick rate is a share of the 6,759,744
        // hero slots in the hero numbers.
        assert_eq!(
            body["items"],
            json!([
                {"id": 230297145, "name": "Eternal Gift", "win_rate": 68.3, "matches": 1653, "pick_rate": 0.0},
                {"id": 3919289022u64, "name": "Mercurial Magnum", "win_rate": 56.8, "matches": 218808, "pick_rate": 3.2, "slot": "weapon", "tier": 3, "cost": 3200},
                {"id": 7409189, "name": "Improved Spirit", "win_rate": 49.4, "matches": 2425675, "pick_rate": 35.9, "slot": "spirit", "tier": 2, "cost": 1600},
                {"id": 26002154, "name": "Melee Charge", "win_rate": 46.9, "matches": 42749, "pick_rate": 0.6, "slot": "weapon", "tier": 2, "cost": 1600},
            ])
        );
        assert!(body.get("problem").is_none());
        // Item names, item numbers of all heroes together, hero numbers.
        assert_eq!(fake.calls.get(), 3);
        assert!(fake.asked.borrow()[1].contains("item-stats?min_unix_timestamp=") && !fake.asked.borrow()[1].contains("hero_id") && !fake.asked.borrow()[1].contains("badge"));

        // Again within the hour: nothing is asked. The hero list then needs
        // only the hero names: its numbers are the ones already saved.
        let soon = now + Duration::from_secs(3500);
        let (_, again) = call(&fake, &gate, dir.path(), soon, "/api/dl/items", "");
        assert_eq!(again, body);
        assert_eq!(fake.calls.get(), 3);
        call(&fake, &gate, dir.path(), soon, "/api/dl/heroes", "");
        assert_eq!(fake.calls.get(), 4);
        // Another rank is asked for with its badge range, like the hero list.
        call(&fake, &gate, dir.path(), soon, "/api/dl/items", "rank=mid");
        assert_eq!(fake.calls.get(), 6);
        assert!(fake.asked.borrow()[4].contains("item-stats?min_unix_timestamp=") && fake.asked.borrow()[4].ends_with("&min_average_badge=51&max_average_badge=76"));
        // After the hour: both statistics again, names not (a day).
        let later = now + Duration::from_secs(3700);
        let (_, body) = call(&fake, &gate, dir.path(), later, "/api/dl/items", "rank=all");
        assert_eq!(fake.calls.get(), 8);
        assert_eq!(body["updated"], json!(epoch(later)));
        // The icons of the listed items come through the image route.
        assert!(picture(&fake, &gate, dir.path(), later, "item", "7409189").is_some());
    }

    #[test]
    fn items_route_when_the_api_fails() {
        // Nothing saved: no item numbers, or no item names, is a 502.
        for part in ["/v1/analytics/item-stats", "/v1/assets/items"] {
            let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
            fake.fail(part, None);
            let (status, body) = call(&fake, &gate, dir.path(), SystemTime::now(), "/api/dl/items", "rank=all");
            assert_eq!((status, body), (502, json!({"error": "Deadlock data is not available right now."})), "{part}");
        }
        // Garbage is not an answer either, and is never saved.
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        fake.set("/v1/analytics/item-stats", Ok(b"<html>busy</html>".to_vec()));
        assert_eq!(call(&fake, &gate, dir.path(), SystemTime::now(), "/api/dl/items", "").0, 502);

        // Without the hero numbers the list still shows, without pick rates.
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        fake.fail("/v1/analytics/hero-stats", None);
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/items", "rank=low");
        assert_eq!((status, body["problem"].as_str()), (200, Some("Could not load pick rates.")));
        assert_eq!(body["items"].as_array().unwrap().len(), 4);
        assert!(body["items"].as_array().unwrap().iter().all(|item| item.get("pick_rate").is_none() && item["matches"].as_u64().is_some()));

        // Saved numbers answer when the API is down two days later.
        let fake = Fake::new();
        let (_, first) = call(&fake, &gate, dir.path(), now, "/api/dl/items", "rank=high");
        let later = now + Duration::from_secs(2 * DAY);
        fake.fail("/v1/analytics/item-stats", None);
        fake.fail("/v1/analytics/hero-stats", None);
        fake.fail("/v1/assets/items", None);
        let (status, body) = call(&fake, &gate, dir.path(), later, "/api/dl/items", "rank=high");
        assert_eq!(status, 200);
        assert_eq!(body["items"], first["items"]);
        assert_eq!(body["updated"], json!(epoch(now)), "the time the numbers are from");
        assert_eq!(body["problem"], json!("Showing saved numbers. The latest could not be loaded."));
    }

    #[test]
    fn items_route_keeps_quiet_after_a_busy_answer() {
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        fake.set("/v1/analytics/item-stats", Err(status_error(503, Some("120"))));
        assert_eq!(call(&fake, &gate, dir.path(), now, "/api/dl/items", "").0, 502);
        // Item names, then the busy answer.
        assert_eq!(fake.calls.get(), 2);
        // Within the 120 seconds nothing is asked, by any route.
        fake.set("/v1/analytics/item-stats", Ok(ITEM_STATS.as_bytes().to_vec()));
        let soon = now + Duration::from_secs(119);
        assert_eq!(call(&fake, &gate, dir.path(), soon, "/api/dl/items", "").0, 502);
        assert_eq!(call(&fake, &gate, dir.path(), soon, "/api/dl/heroes", "").0, 502);
        assert_eq!(fake.calls.get(), 2);
        let (status, body) = call(&fake, &gate, dir.path(), now + Duration::from_secs(121), "/api/dl/items", "");
        assert_eq!(status, 200);
        assert!(body.get("problem").is_none());
        assert_eq!(fake.calls.get(), 4);
    }

    #[test]
    fn items_route_says_when_a_rank_range_has_no_matches() {
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        fake.set("/v1/analytics/item-stats", Ok(b"[]".to_vec()));
        let (status, body) = call(&fake, &gate, dir.path(), SystemTime::now(), "/api/dl/items", "rank=high");
        assert_eq!((status, &body["items"], body["problem"].as_str()), (200, &json!([]), Some("No matches were found for this rank range.")));
        // Only item numbers the shop does not know: the same.
        fake.set("/v1/analytics/item-stats", Ok(br#"[{"item_id":999,"wins":400000,"matches":500000},{"item_id":111,"wins":4,"matches":500}]"#.to_vec()));
        let (_, body) = call(&fake, &gate, dir.path(), SystemTime::now(), "/api/dl/items", "rank=mid");
        assert_eq!(body["items"], json!([]));
    }

    #[test]
    fn hero_route_puts_the_parts_together() {
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/hero", "id=1&rank=mid");
        assert_eq!(status, 200);
        assert_eq!(body["id"], json!(1));
        assert_eq!(body["name"], json!("Infernus"));
        assert_eq!((body["win_rate"].as_f64(), body["pick_rate"].as_f64(), body["matches"].as_u64()), (Some(49.3), Some(36.4), Some(2588181)));
        assert_eq!(body["items"], json!([{"id": 3919289022u64, "name": "Mercurial Magnum", "win_rate": 56.8, "matches": 218808}, {"id": 7409189, "name": "Improved Spirit", "win_rate": 49.4, "matches": 2425675}]));
        // Kali is disabled, so she is not a matchup; no enemy is listed twice.
        assert_eq!(body["weak_against"], json!([{"id": 2, "name": "Seven", "win_rate": 45.0, "matches": 100000}]));
        assert_eq!(body["strong_against"], json!([{"id": 86, "name": "Violet", "win_rate": 52.0, "matches": 100000}]));
        assert_eq!(
            body["builds"],
            json!([{"id": 682651, "name": "Wally west. (Roam Infernus)", "author": "Big Belly Man", "favorites": 44}, {"id": 854356, "name": "Sockin-em Supernova Style", "favorites": 28}, {"id": 7, "name": "No favorites count"}])
        );
        assert!(body.get("problem").is_none());
        // One request each: names, hero numbers, item names, item numbers,
        // matchups, builds, authors. Every statistics request carries the rank.
        let asked = fake.asked.borrow().clone();
        assert_eq!(asked.len(), 7, "{asked:?}");
        for url in asked.iter().filter(|u| u.contains("/analytics/")) {
            assert!(url.ends_with("&min_average_badge=51&max_average_badge=76"), "{url}");
        }
        assert!(asked[3].contains("item-stats?hero_id=1&"));
        assert!(asked[5].contains("/v1/builds?hero_id=1&sort_by=favorites&sort_direction=desc&limit=5&only_latest=true&min_unix_timestamp="));
        assert!(asked[6].ends_with("/v1/players/steam?account_ids=1004874093,1044484875"));
        // Again: all from disk.
        let (_, again) = call(&fake, &gate, dir.path(), now + Duration::from_secs(60), "/api/dl/hero", "id=1&rank=mid");
        assert_eq!(again, body);
        assert_eq!(fake.calls.get(), 7);
        // A playable hero the statistics do not list: no rates, zero matches.
        let (fake, dir) = (Fake::new(), tempfile::tempdir().unwrap());
        fake.set("/v1/analytics/hero-stats", Ok(br#"[{"hero_id":1,"wins":5,"matches":10}]"#.to_vec()));
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/hero", "id=86");
        assert_eq!((status, body["name"].as_str(), body["matches"].as_u64()), (200, Some("Violet"), Some(0)));
        assert!(body.get("win_rate").is_none() && body.get("pick_rate").is_none() && body.get("problem").is_none());
        // A hero without a name is not playable.
        assert_eq!(call(&fake, &gate, dir.path(), now, "/api/dl/hero", "id=90").0, 400);
    }

    #[test]
    fn hero_route_returns_the_rest_when_a_part_fails() {
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        fake.fail("/v1/analytics/item-stats", None);
        fake.set("/v1/builds", Ok(b"<html>busy</html>".to_vec()));
        fake.fail("/v1/players/steam", None);
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/hero", "id=2");
        assert_eq!(status, 200);
        assert_eq!(body["name"], json!("Seven"));
        assert_eq!(body["win_rate"], json!(56.3));
        assert_eq!(body["items"], json!([]));
        assert_eq!(body["builds"], json!([]));
        assert_eq!(body["weak_against"], json!([]), "no rows for this hero is not a failure");
        assert_eq!(body["problem"], json!("Could not load items, builds."));

        // The hero's own numbers fail too: the fields are left out.
        let dir = tempfile::tempdir().unwrap();
        fake.fail("/v1/analytics/hero-stats", None);
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/hero", "id=1");
        assert_eq!(status, 200);
        assert!(body.get("win_rate").is_none() && body.get("pick_rate").is_none() && body.get("matches").is_none());
        assert_eq!((body["weak_against"].as_array().unwrap().len(), body["strong_against"].as_array().unwrap().len()), (1, 1));
        assert_eq!(body["problem"], json!("Could not load the hero's numbers, items, builds."));

        // Author names missing is not a problem worth a sentence.
        let (fake, dir) = (Fake::new(), tempfile::tempdir().unwrap());
        fake.fail("/v1/players/steam", None);
        let (_, body) = call(&fake, &gate, dir.path(), now, "/api/dl/hero", "id=1");
        assert!(body.get("problem").is_none());
        assert_eq!(body["builds"][0], json!({"id": 682651, "name": "Wally west. (Roam Infernus)", "favorites": 44}));
    }

    #[test]
    fn nothing_cached_and_no_api_is_502() {
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        fake.fail("/v1/analytics/hero-stats", None);
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/heroes", "rank=all");
        assert_eq!((status, body), (502, json!({"error": "Deadlock data is not available right now."})));
        fake.fail("/v1/assets/heroes", None);
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(call(&fake, &gate, dir.path(), now, "/api/dl/heroes", "").0, 502);
        assert_eq!(call(&fake, &gate, dir.path(), now, "/api/dl/hero", "id=1").0, 502);
        // A garbage answer is never saved.
        fake.set("/v1/assets/heroes", Ok(b"<html>busy</html>".to_vec()));
        assert_eq!(call(&fake, &gate, dir.path(), now, "/api/dl/heroes", "").0, 502);
        fake.set("/v1/assets/heroes", Ok(vec![0xFF, 0xFE, 0x00]));
        assert_eq!(call(&fake, &gate, dir.path(), now, "/api/dl/heroes", "").0, 502);
        assert!(std::fs::read_dir(dir.path().join("dl")).map(|d| d.count()).unwrap_or(0) == 0);
    }

    #[test]
    fn a_stale_copy_is_used_when_the_api_fails() {
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        let (_, first) = call(&fake, &gate, dir.path(), now, "/api/dl/heroes", "rank=low");
        // Two days later, in a new day's address, the API is down.
        let later = now + Duration::from_secs(2 * DAY);
        fake.fail("/v1/analytics/hero-stats", None);
        fake.fail("/v1/assets/heroes", None);
        let (status, body) = call(&fake, &gate, dir.path(), later, "/api/dl/heroes", "rank=low");
        assert_eq!(status, 200);
        assert_eq!(body["heroes"], first["heroes"]);
        assert_eq!(body["updated"], json!(epoch(now)), "the time the numbers are from");
        assert_eq!(body["problem"], json!("Showing saved numbers. The latest could not be loaded."));
        // A broken file on disk is not a copy: 502, and it is replaced later.
        for entry in std::fs::read_dir(dir.path().join("dl")).unwrap() {
            std::fs::write(entry.unwrap().path(), "[{\"hero_id\":").unwrap();
        }
        assert_eq!(call(&fake, &gate, dir.path(), later, "/api/dl/heroes", "rank=low").0, 502);
        let fake = Fake::new();
        assert_eq!(call(&fake, &gate, dir.path(), later, "/api/dl/heroes", "rank=low").0, 200);
        assert_eq!(fake.calls.get(), 2);
    }

    #[test]
    fn a_file_from_the_future_is_fetched_again() {
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        call(&fake, &gate, dir.path(), now + Duration::from_secs(30 * DAY), "/api/dl/heroes", "");
        assert_eq!(fake.calls.get(), 2);
        call(&fake, &gate, dir.path(), now, "/api/dl/heroes", "");
        assert_eq!(fake.calls.get(), 4);
        call(&fake, &gate, dir.path(), now + Duration::from_secs(60), "/api/dl/heroes", "");
        assert_eq!(fake.calls.get(), 4);
    }

    #[test]
    fn retry_after_is_honored() {
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        call(&fake, &gate, dir.path(), now, "/api/dl/heroes", "");
        assert_eq!(fake.calls.get(), 2);
        // An hour later the API says: busy, come back in 120 seconds.
        let t1 = now + Duration::from_secs(3700);
        fake.set("/v1/analytics/hero-stats", Err(status_error(503, Some("120"))));
        let (status, body) = call(&fake, &gate, dir.path(), t1, "/api/dl/heroes", "");
        assert_eq!((status, body["problem"].as_str()), (200, Some("Showing saved numbers. The latest could not be loaded.")));
        assert_eq!(fake.calls.get(), 3);
        // Within the 120 seconds nothing at all is asked, whatever the route:
        // the saved copy answers, and what was never saved is not available.
        fake.set("/v1/analytics/hero-stats", Ok(STATS.as_bytes().to_vec()));
        let t2 = t1 + Duration::from_secs(119);
        assert_eq!(call(&fake, &gate, dir.path(), t2, "/api/dl/heroes", "").0, 200);
        assert_eq!(call(&fake, &gate, dir.path(), t2, "/api/dl/heroes", "rank=high").0, 502);
        let (status, body) = call(&fake, &gate, dir.path(), t2, "/api/dl/hero", "id=1");
        assert_eq!((status, body["problem"].as_str()), (200, Some("Could not load items, matchups, builds.")));
        assert_eq!(picture(&fake, &gate, dir.path(), t2, "hero", "1"), None);
        assert_eq!(fake.calls.get(), 3, "nothing was asked during the pause");
        // After it: asked again.
        let t3 = t1 + Duration::from_secs(121);
        let (status, body) = call(&fake, &gate, dir.path(), t3, "/api/dl/heroes", "");
        assert_eq!(status, 200);
        assert!(body.get("problem").is_none());
        assert_eq!(fake.calls.get(), 4);
    }

    #[test]
    fn a_failing_part_with_a_pause_stops_the_later_parts() {
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        fake.set("/v1/analytics/item-stats", Err(status_error(504, None)));
        let (status, body) = call(&fake, &gate, dir.path(), SystemTime::now(), "/api/dl/hero", "id=1");
        assert_eq!(status, 200);
        assert_eq!(body["win_rate"], json!(49.3));
        assert_eq!(body["problem"], json!("Could not load items, matchups, builds."));
        // Names, hero numbers, item names, item numbers; then silence.
        assert_eq!(fake.calls.get(), 4);
        // A plain 400 from the API does not silence the rest.
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        fake.set("/v1/analytics/item-stats", Err(status_error(400, None)));
        let (_, body) = call(&fake, &gate, dir.path(), SystemTime::now(), "/api/dl/hero", "id=1");
        assert_eq!(body["problem"], json!("Could not load items."));
        assert_eq!(fake.calls.get(), 7);
    }

    #[test]
    fn old_cache_files_are_removed() {
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        call(&fake, &gate, dir.path(), now, "/api/dl/hero", "id=1&rank=low");
        let count = || std::fs::read_dir(dir.path().join("dl")).unwrap().count();
        assert_eq!(count(), 7);
        // Three weeks later only the hero list is opened: its two files are
        // written again, the five others were not refreshed and go.
        call(&fake, &gate, dir.path(), now + Duration::from_secs(21 * DAY), "/api/dl/heroes", "rank=low");
        assert_eq!(count(), 2);
    }

    #[test]
    fn images_come_from_the_assets_and_are_cached() {
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        assert_eq!(picture(&fake, &gate, dir.path(), now, "hero", "1"), Some(("image/png".to_string(), PNG.to_vec())));
        assert_eq!(fake.asked.borrow().as_slice(), [format!("{BASE}/v1/assets/heroes"), format!("{ICONS}/heroes/inferno_sm.png")]);
        // From disk the next time, even with the API gone.
        fake.fail("/images/", None);
        fake.fail("/v1/assets/", None);
        assert_eq!(picture(&fake, &gate, dir.path(), now + Duration::from_secs(5 * DAY), "hero", "1").unwrap().1, PNG);
        assert_eq!(fake.calls.get(), 2);
        assert!(dir.path().join("img").join("dl").join("hero-1").is_file());
        // Too old and the API gone: the old picture still shows.
        assert_eq!(picture(&fake, &gate, dir.path(), now + Duration::from_secs(40 * DAY), "hero", "1").unwrap().1, PNG);

        let fake = Fake::new();
        assert_eq!(picture(&fake, &gate, dir.path(), now, "item", "7409189").unwrap().0, "image/png");
        assert_eq!(fake.asked.borrow().as_slice(), [format!("{BASE}/v1/assets/items/by-type/upgrade"), format!("{ICONS}/items/spirit/improved_spirit.png")]);
        // The second picture address of an item, and a WebP for a hero.
        assert!(picture(&fake, &gate, dir.path(), now, "item", "3919289022").is_some());
        assert!(fake.asked.borrow().last().unwrap().ends_with("/upgrades/mercurial.png"));
        fake.set("/images/", Ok(b"RIFF\x10\x00\x00\x00WEBPVP8 ".to_vec()));
        assert_eq!(picture(&fake, &gate, dir.path(), now, "hero", "2").unwrap().0, "image/webp");
    }

    #[test]
    fn images_refuse_what_is_not_a_known_picture() {
        let (fake, gate, dir) = (Fake::new(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        // Bad kinds and ids ask nothing.
        for (kind, id) in [("rank", "12"), ("rank", "x"), ("ranks", "1"), ("", "1"), ("hero", ""), ("hero", "1a"), ("hero", "../1"), ("hero", "-1"), ("item", "1/2"), ("HERO", "1"), ("hero", "12345678901")] {
            assert_eq!(picture(&fake, &gate, dir.path(), now, kind, id), None, "{kind}/{id}");
        }
        assert_eq!(fake.calls.get(), 0);
        // Unknown id; a hero without a picture; a picture on another host;
        // an item that is not in the shop.
        for (kind, id) in [("hero", "999"), ("hero", "21"), ("hero", "86"), ("item", "2521299219"), ("item", "230297145")] {
            assert_eq!(picture(&fake, &gate, dir.path(), now, kind, id), None, "{kind}/{id}");
        }
        assert!(fake.asked.borrow().iter().all(|url| url.starts_with(BASE)), "no picture address was asked");
        // An SVG, a web page or a too large body is not served and not saved.
        let mut large = PNG.to_vec();
        large.resize(MAX_IMAGE, 0);
        for body in [b"<svg xmlns='http://www.w3.org/2000/svg'><script/></svg>".to_vec(), b"<html>".to_vec(), Vec::new(), large] {
            fake.set("/images/", Ok(body));
            assert_eq!(picture(&fake, &gate, dir.path(), now, "hero", "1"), None);
        }
        assert!(!dir.path().join("img").join("dl").join("hero-1").exists());
        let mut fits = PNG.to_vec();
        fits.resize(MAX_IMAGE - 1, 0);
        fake.set("/images/", Ok(fits));
        assert!(picture(&fake, &gate, dir.path(), now, "hero", "1").is_some());
        // Something else in the cache file is not served either.
        std::fs::write(dir.path().join("img").join("dl").join("hero-1"), b"<html>").unwrap();
        fake.fail("/images/", None);
        assert_eq!(picture(&fake, &gate, dir.path(), now, "hero", "1"), None);
    }

    // --- the player side ----------------------------------------------------
    //
    // Every account number and name below is made up.

    const ME: u64 = 1234567;
    const ME_STEAM64: &str = "76561197961500295"; // the base + 1234567

    #[test]
    fn account_numbers() {
        assert_eq!(account_from_steam64(STEAM64_BASE + ME), Some(ME));
        assert_eq!(account_from_steam64(STEAM64_BASE + u64::from(u32::MAX)), Some(u64::from(u32::MAX)));
        assert_eq!(account_from_steam64(STEAM64_BASE), None, "account 0 is nobody");
        assert_eq!(account_from_steam64(STEAM64_BASE - 1), None);
        assert_eq!(account_from_steam64(STEAM64_BASE + u64::from(u32::MAX) + 1), None, "a group or a server, not a person");
        assert_eq!(account_from_steam64(0), None);
        assert_eq!(parse_account("1234567"), Some(ME));
        assert_eq!(parse_account(ME_STEAM64), Some(ME));
        assert_eq!(parse_account("4294967295"), Some(4294967295));
        for bad in ["", "0", "4294967296", "9999999999", "12345678901", "1234567890123456", "123456789012345678", "76561197960265728", "99999999999999999", "-1", "+1", "1.5", " 1", "1 ", "abc", "0x10", "1%20", "٣"] {
            assert_eq!(parse_account(bad), None, "{bad:?}");
        }
    }

    /// The shape of Steam's loginusers.vdf, with made-up users.
    fn login_file(users: &[(&str, Option<&str>)]) -> String {
        let mut text = String::from("\"users\"\n{\n");
        for (id, recent) in users {
            text.push_str(&format!("\t\"{id}\"\n\t{{\n\t\t\"AccountName\"\t\t\"someone\"\n\t\t\"PersonaName\"\t\t\"Some \\\"One\\\" {{}}\"\n\t\t\"RememberPassword\"\t\t\"1\"\n"));
            if let Some(recent) = recent {
                text.push_str(&format!("\t\t\"MostRecent\"\t\t\"{recent}\"\n"));
            }
            text.push_str("\t\t\"Timestamp\"\t\t\"1798000000\"\n\t}\n");
        }
        text.push_str("}\n");
        text
    }

    #[test]
    fn the_latest_steam_user_is_found_in_the_login_file() {
        let (a, b, c) = ("76561197960265729", ME_STEAM64, "76561197960265731");
        // Several users: the marked one, wherever it stands.
        assert_eq!(login_user(&login_file(&[(a, Some("0")), (b, Some("1")), (c, Some("0"))])), Some(ME));
        assert_eq!(login_user(&login_file(&[(b, Some("1")), (a, Some("0"))])), Some(ME));
        assert_eq!(login_user(&login_file(&[(a, None), (c, Some("1"))])), Some(3));
        // No mark: the only user, but no guess among several.
        assert_eq!(login_user(&login_file(&[(b, None)])), Some(ME));
        assert_eq!(login_user(&login_file(&[(b, Some("0"))])), Some(ME));
        assert_eq!(login_user(&login_file(&[(a, None), (b, None)])), None);
        assert_eq!(login_user(&login_file(&[(a, Some("0")), (b, Some("0"))])), None);
        assert_eq!(login_user(&login_file(&[])), None);
        // Another spelling of the key, a comment, a nested block, no quotes.
        let odd = format!("// saved by Steam\nusers {{ {a} {{ mostrecent 0 }} \"{b}\" {{ \"extra\" {{ \"MostRecent\" \"0\" }} \"MOSTRECENT\" \"1\" }} }}");
        assert_eq!(login_user(&odd), Some(ME));
        // A name that is not a person's SteamID64 is never an account.
        assert_eq!(login_user(&login_file(&[("1234567", Some("1"))])), None);
        assert_eq!(login_user(&login_file(&[("76561197960265728", None)])), None);
        assert_eq!(login_user(&login_file(&[("someone", Some("1")), (b, Some("0"))])), None, "the marked user is the answer or nothing");
        // Not such a file, or cut off.
        let whole = login_file(&[(b, Some("1"))]);
        for garbage in ["", "{}", "}", "\"users\"", "\"users\" \"x\"", "\"other\" { }", "<html>users</html>", "\u{0}\u{1}\u{2}", "\"users\" { { } }", &whole[..whole.len() - 3], &whole[..40], "\"users\" { \"a"] {
            assert_eq!(login_user(garbage), None, "{garbage:?}");
        }
        // The account name and the display name are in the file, and stay there.
        assert!(whole.contains("AccountName"));
    }

    #[test]
    fn the_steam_folder_is_read_from_the_registry_answer() {
        let output = "\r\nHKEY_CURRENT_USER\\Software\\Valve\\Steam\r\n    SteamPath    REG_SZ    //games/steam files\r\n\r\n";
        assert_eq!(reg_value(output, "SteamPath").as_deref(), Some("//games/steam files"));
        assert_eq!(reg_value(output, "SteamExe"), None);
        assert_eq!(reg_value("    SteamPathOld    REG_SZ    x\r\n", "SteamPath"), None);
        assert_eq!(reg_value("    SteamPath    REG_DWORD    0x1\r\n", "SteamPath"), None);
        assert_eq!(reg_value("    SteamPath    REG_SZ    \r\n", "SteamPath"), None);
        assert_eq!(reg_value("ERROR: The system was unable to find the specified registry key or value.", "SteamPath"), None);
        assert_eq!(reg_value("", "SteamPath"), None);
    }

    #[test]
    fn the_account_comes_from_the_first_steam_folder_with_a_login_file() {
        let (empty, steam) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let dirs = [empty.path().join("missing"), empty.path().to_path_buf(), steam.path().to_path_buf()];
        assert_eq!(local_account_in(&dirs), Err(NO_STEAM.to_string()));
        assert_eq!(local_account_in(&[]), Err(NO_STEAM.to_string()));
        std::fs::create_dir_all(steam.path().join("config")).unwrap();
        let file = steam.path().join("config").join("loginusers.vdf");
        std::fs::write(&file, login_file(&[("76561197960265729", Some("0")), (ME_STEAM64, Some("1"))])).unwrap();
        assert_eq!(local_account_in(&dirs), Ok(ME));
        std::fs::write(&file, login_file(&[])).unwrap();
        assert_eq!(local_account_in(&dirs), Err(NO_STEAM_USER.to_string()));
        std::fs::write(&file, [0xFF, 0xFE, 0x00, 0x7B]).unwrap();
        assert_eq!(local_account_in(&dirs), Err(NO_STEAM_USER.to_string()));
    }

    #[cfg(not(windows))]
    #[test]
    fn other_systems_find_no_account() {
        assert!(local_account().is_err());
    }

    #[test]
    fn search_text_is_decoded_and_limited() {
        assert_eq!(search_text("shadow").as_deref(), Some("shadow"));
        assert_eq!(search_text("big%20belly+man").as_deref(), Some("big belly man"));
        assert_eq!(search_text("%20%20x%20").as_deref(), Some("x"));
        assert_eq!(search_text("caf%C3%A9").as_deref(), Some("café"));
        assert_eq!(search_text("a%26b%3Dc").as_deref(), Some("a&b=c"));
        assert_eq!(search_text(&"a".repeat(40)).map(|t| t.len()), Some(40));
        assert_eq!(search_text(&"%C3%A9".repeat(40)).map(|t| t.chars().count()), Some(40), "characters, not bytes");
        for bad in ["", "+", "%20%20", &"a".repeat(41), &"%C3%A9".repeat(41), "%", "%4", "%zz", "%+1", "%C3", "%FF", "a%00b", "a%0Ab", "a%09b"] {
            assert_eq!(search_text(bad), None, "{bad:?}");
        }
        assert_eq!(encode_query("big belly man"), "big%20belly%20man");
        assert_eq!(encode_query("a&b=c#d/e?f+g%h"), "a%26b%3Dc%23d%2Fe%3Ff%2Bg%25h");
        assert_eq!(encode_query("café_1-2.3~"), "caf%C3%A9_1-2.3~");
        assert_eq!(search_url("x y&limit=1000"), format!("{BASE}/v1/players/steam-search?search_query=x%20y%26limit%3D1000&limit=10"));
        assert_eq!(decode_query(&encode_query("ü &+%\"<>")).as_deref(), Some("ü &+%\"<>"));
    }

    /// Cut from /v1/players/{account_id}/match-history (the first two are real
    /// rows with other numbers), out of order, plus rows with missing fields.
    const HISTORY: &str = r#"[
        {"account_id":1234567,"match_id":900002,"hero_id":2,"hero_level":36,"start_time":1798151398,"game_mode":1,"match_mode":1,"player_team":0,"player_kills":10,"player_deaths":11,"player_assists":20,"denies":3,"net_worth":60488,"last_hits":203,"abandoned_time_s":0,"match_duration_s":3107,"match_result":0,"objectives_mask_team0":28357,"objectives_mask_team1":24644,"brawl_score_team0":null,"brawl_avg_round_time_s":null,"player_match_outcome":1,"ranked_display_badge":null,"ranked_delta":null,"ranked_calibration_match":0,"low_pri_pool":false},
        {"account_id":1234567,"match_id":900003,"hero_id":1,"hero_level":34,"start_time":1798154909,"game_mode":1,"match_mode":1,"player_team":1,"player_kills":6,"player_deaths":6,"player_assists":13,"denies":1,"net_worth":43477,"last_hits":171,"match_duration_s":2259,"match_result":0,"player_match_outcome":2,"low_pri_pool":false},
        {"account_id":1234567,"match_id":900001,"hero_id":21,"start_time":1798100000,"player_kills":1,"player_match_outcome":1},
        {"account_id":1234567,"match_id":900000,"hero_id":555,"start_time":1798000000,"player_match_outcome":5},
        {"account_id":1234567,"start_time":1798200000,"hero_id":1}
    ]"#;

    #[test]
    fn recent_matches_are_newest_first_with_a_record() {
        let (matches, wins, losses) = recent_matches(HISTORY, &heroes_json());
        assert_eq!(matches.iter().map(|m| m["match_id"].as_u64().unwrap()).collect::<Vec<_>>(), vec![900003, 900002, 900001, 900000]);
        assert_eq!(matches[0], json!({"match_id": 900003, "hero_id": 1, "hero": "Infernus", "win": false, "kills": 6, "deaths": 6, "assists": 13, "net_worth": 43477, "when": 1798154909, "minutes": 38}));
        assert_eq!((matches[1]["win"].as_bool(), matches[1]["minutes"].as_u64(), matches[1]["hero"].as_str()), (Some(true), Some(52), Some("Seven")));
        // Only the outcome is known; the hero is disabled today but has a name.
        assert_eq!(matches[2], json!({"match_id": 900001, "hero_id": 21, "hero": "Kali", "win": true, "kills": 1, "when": 1798100000}));
        // An unknown hero and a match that was not scored: no name, no result.
        assert_eq!(matches[3], json!({"match_id": 900000, "hero_id": 555, "when": 1798000000}));
        assert_eq!((wins, losses), (2, 1));
        // Without the hero names the matches still show.
        let (matches, wins, _) = recent_matches(HISTORY, "nope");
        assert_eq!((matches.len(), wins), (4, 2));
        assert!(matches.iter().all(|m| m.get("hero").is_none()));
        // Nothing, or not an answer.
        for empty in ["[]", "", "{\"error\":\"x\"}", "[1,2]"] {
            assert_eq!(recent_matches(empty, &heroes_json()), (vec![], 0, 0), "{empty}");
        }
    }

    #[test]
    fn only_the_twenty_newest_matches_count() {
        let rows: Vec<String> = (1..=45).map(|n| format!(r#"{{"account_id":1234567,"match_id":{n},"hero_id":1,"start_time":{},"player_team":0,"match_result":{}}}"#, 1798000000 + n * 1000, n % 2)).collect();
        let history = format!("[{}]", rows.join(","));
        let (matches, wins, losses) = recent_matches(&history, &heroes_json());
        assert_eq!(matches.iter().map(|m| m["match_id"].as_u64().unwrap()).collect::<Vec<_>>(), (26..=45).rev().collect::<Vec<u64>>());
        assert_eq!((wins, losses), (10, 10));
        // What is saved is those twenty, without the account number.
        let saved = slim_history(&history).unwrap();
        assert_eq!(saved.matches("match_id").count(), 20);
        assert!(!saved.contains("account_id") && !saved.contains("1234567"));
        assert_eq!(slim_history(&saved).unwrap(), saved);
        assert_eq!(slim_history("[]").as_deref(), Some("[]"));
        assert_eq!(slim_history("{\"status\":429,\"error\":\"busy\"}"), None);
    }

    /// Cut from /v1/assets/ranks: the plain badges are on the image host, the
    /// badges with a subrank number are made by the API.
    fn ranks_json() -> String {
        format!(
            r##"[
            {{"tier":0,"name":"Obscurus","images":{{"large":"{ICONS}/ranks/rank00_lg.png","large_webp":"{ICONS}/ranks/rank00_lg.webp","small":"{ICONS}/ranks/rank00_lg.png","small_webp":"{ICONS}/ranks/rank00_lg.webp"}},"color":"#333333"}},
            {{"tier":8,"name":"Oracle","images":{{"large":"{ICONS}/ranks/rank08_lg.png","large_webp":"{ICONS}/ranks/rank08_lg.webp","chalk":"{ICONS}/ranks/rank08_chalk.png","large_subrank1":"{BASE}/v1/assets/ranks/8/1/image","small_subrank1":"{BASE}/v1/assets/ranks/8/1/image"}},"color":"#873A65"}},
            {{"tier":9,"name":"Phantom","images":{{"small":"{BASE}/v1/assets/ranks/9/1/image","large":"{ICONS}/ranks/rank09_lg.png"}}}},
            {{"tier":10,"name":"Ascendant","images":{{"large_subrank1":"{BASE}/v1/assets/ranks/10/1/image","small":"http://example.com/rank10.png"}}}},
            {{"tier":11,"name":" ","images":{{}}}},
            {{"name":"No tier"}}
            ]"##
        )
    }

    /// Cut from /v1/players/rank?account_ids=.
    const RANK: &str = r#"[{"account_id":1234567,"badge":83,"rank":8,"subrank":3,"last_match":{"match_id":900003,"start_time":1798057879,"player_rank_initial_display_rank":82,"player_rank_final_flat_progress":28000,"player_rank_consumed_demotion_protection":false,"rank_interval":2}}]"#;
    /// What the API answers for an account without a rank.
    const NO_RANK: &str = r#"[{"account_id":1234567,"badge":0,"rank":0,"subrank":0,"last_match":null}]"#;

    #[test]
    fn ranks_have_a_name_and_a_subrank() {
        assert_eq!(player_rank(RANK), Some((8, 3)));
        assert_eq!(rank_label(&ranks_json(), 8, 3).as_deref(), Some("Oracle 3"));
        assert_eq!(rank_label(&ranks_json(), 8, 0).as_deref(), Some("Oracle"));
        assert_eq!(rank_label(&ranks_json(), 9, 6).as_deref(), Some("Phantom 6"));
        assert_eq!(rank_label(&ranks_json(), 11, 1), None, "a rank without a name");
        assert_eq!(rank_label(&ranks_json(), 7, 1), None);
        assert_eq!(rank_label("nope", 8, 3), None);
        // No rank, a protected account (no row), an impossible tier, garbage.
        for none in [NO_RANK, "[]", r#"[{"account_id":1,"rank":12,"subrank":1}]"#, r#"[{"account_id":1}]"#, r#"[{"rank":null,"subrank":null}]"#, "{}", ""] {
            assert_eq!(player_rank(none), None, "{none}");
        }
        assert_eq!(player_rank(r#"[{"rank":11}]"#), Some((11, 0)));
        // Only the tier and the subrank are saved.
        assert_eq!(slim_rank(RANK).as_deref(), Some(r#"[{"rank":8,"subrank":3}]"#));
        assert_eq!(slim_rank("[]").as_deref(), Some("[]"));
        assert_eq!(slim_rank("{\"badge\":83}"), None);
        let ranks = slim_ranks(&ranks_json()).unwrap();
        assert!(!ranks.contains("color") && !ranks.contains("chalk") && !ranks.contains("subrank") && !ranks.contains("No tier"));
        assert_eq!(slim_ranks(&ranks).unwrap(), ranks);
        assert_eq!(slim_ranks("[]"), None);
    }

    /// Cut from /v1/players/hero-stats?account_ids= (the first is a real row
    /// with another account), plus the odd rows.
    const PLAYER_HEROES: &str = r#"[
        {"account_id":1234567,"hero_id":1,"matches_played":74,"last_played":1797816113,"time_played":163956,"wins":35,"ending_level":32.24,"kills":419,"deaths":505,"assists":799,"total_player_damage":2837609,"denies_per_match":4.4,"kills_per_min":0.153,"accuracy":0.51,"mvp_rank_counts":[1,2],"matches":[900001,900002]},
        {"account_id":1234567,"hero_id":2,"matches_played":10,"wins":7,"kills":50,"deaths":0,"assists":30},
        {"account_id":1234567,"hero_id":555,"matches_played":3},
        {"account_id":1234567,"hero_id":86,"matches_played":0,"wins":0,"kills":0,"deaths":0,"assists":0},
        {"account_id":1234567,"matches_played":500,"wins":500}
    ]"#;

    #[test]
    fn player_heroes_are_the_most_played() {
        let list = player_heroes(PLAYER_HEROES, &heroes_json());
        assert_eq!(
            list,
            vec![
                json!({"id": 1, "name": "Infernus", "matches": 74, "win_rate": 47.3, "kda": 2.4}),
                // No deaths: no division by zero.
                json!({"id": 2, "name": "Seven", "matches": 10, "win_rate": 70.0, "kda": 80.0}),
                // A hero the names do not know, with nothing but a count.
                json!({"id": 555, "matches": 3, "win_rate": 0.0, "kda": 0.0}),
            ]
        );
        assert!(player_heroes("[]", &heroes_json()).is_empty());
        assert!(player_heroes("{\"error\":1}", &heroes_json()).is_empty());
        // Eight at most, most played first.
        let rows: Vec<String> = (1..=12).map(|id| format!(r#"{{"hero_id":{id},"matches_played":{},"wins":1,"kills":1,"deaths":1,"assists":1}}"#, id * 3)).collect();
        let list = player_heroes(&format!("[{}]", rows.join(",")), "[]");
        assert_eq!(list.iter().map(|h| h["id"].as_u64().unwrap()).collect::<Vec<_>>(), (5..=12).rev().collect::<Vec<u64>>());
        let saved = slim_player_heroes(PLAYER_HEROES).unwrap();
        assert!(!saved.contains("account_id") && !saved.contains("accuracy") && !saved.contains("1234567"));
    }

    /// Cut from /v1/players/{account_id}/mate-stats.
    const MATES: &str = r#"[
        {"mate_id":2000002,"wins":7,"matches_played":12,"matches":[900001,900002]},
        {"mate_id":2000001,"wins":51,"matches_played":90,"matches":[900003]},
        {"mate_id":2000003,"wins":1,"matches_played":2,"matches":[900000]},
        {"wins":3,"matches_played":99},
        {"mate_id":2000004,"wins":0,"matches_played":0}
    ]"#;

    #[test]
    fn mates_are_the_five_played_with_most() {
        assert_eq!(top_mates(MATES).iter().map(|m| (m.0, m.1, round1(m.2))).collect::<Vec<_>>(), vec![(2000001, 90, 56.7), (2000002, 12, 58.3), (2000003, 2, 50.0)]);
        let rows: Vec<String> = (1..=30).map(|id| format!(r#"{{"mate_id":{id},"wins":1,"matches_played":{},"matches":[1,2,3]}}"#, 1 + id % 7)).collect();
        let many = format!("[{}]", rows.join(","));
        // Seven matches: 6, 13, 20, 27; then six matches: 5.
        assert_eq!(top_mates(&many).iter().map(|m| m.0).collect::<Vec<_>>(), vec![6, 13, 20, 27, 5]);
        let saved = slim_mates(&many).unwrap();
        assert_eq!(saved.matches("mate_id").count(), 5);
        assert!(!saved.contains("\"matches\""), "the lists of match numbers are not kept");
        assert_eq!(slim_mates(&saved).unwrap(), saved);
        assert!(top_mates("[]").is_empty() && top_mates("busy").is_empty());
    }

    #[test]
    fn cache_file_names_do_not_show_the_account() {
        for url in [history_url(ME), mates_url(ME), rank_url(ME), player_heroes_url(ME), profiles_url(&[ME, 2000001]), search_url("1234567")] {
            let name = cache_file_name(&url);
            assert!(!name.contains("1234567") && !name.contains("2000001"), "{name}");
        }
        assert!(cache_file_name(&history_url(ME)).starts_with("players-id-match-history-"));
        assert!(cache_file_name(&mates_url(ME)).starts_with("players-id-mate-stats-"));
        assert!(cache_file_name(&rank_url(ME)).starts_with("players-rank-"));
        // Another account is another file.
        assert_ne!(cache_file_name(&history_url(ME)), cache_file_name(&history_url(ME + 1)));
        assert_ne!(cache_file_name(&rank_url(ME)), cache_file_name(&rank_url(ME + 1)));
        assert_ne!(cache_file_name(&search_url("a")), cache_file_name(&search_url("b")));
    }

    const PLAYER_PROFILES: &str = r#"[{"account_id":2000002,"personaname":" Second Mate ","friends":[{"account_id":5}]},
        {"account_id":1234567,"personaname":"Test Player","profileurl":"https://example.com/","avatar":"https://example.com/a.jpg","realname":null,"countrycode":null},
        {"account_id":2000001,"personaname":"Duo Friend"}]"#;

    /// A fake API that knows the player 1234567.
    fn player_fake() -> Fake {
        let fake = Fake::new();
        fake.set("/v1/assets/ranks", Ok(ranks_json().into_bytes()));
        fake.set("/match-history", Ok(HISTORY.as_bytes().to_vec()));
        fake.set("/v1/players/rank", Ok(RANK.as_bytes().to_vec()));
        fake.set("/v1/players/hero-stats", Ok(PLAYER_HEROES.as_bytes().to_vec()));
        fake.set("/mate-stats", Ok(MATES.as_bytes().to_vec()));
        fake.set("/v1/players/steam", Ok(PLAYER_PROFILES.as_bytes().to_vec()));
        let found: Vec<String> = (1..=12).map(|n| format!(r#"{{"account_id":{},"personaname":"Shadow {n}","profileurl":"https://example.com/{n}","friends":[],"matches_played_last_30d":9}}"#, 3000000 + n)).collect();
        fake.set("/v1/players/steam-search", Ok(format!(r#"[{{"account_id":3000000,"personaname":""}},{{"personaname":"Nobody"}},{}]"#, found.join(",")).into_bytes()));
        fake
    }

    fn me(fake: &Fake, gate: &Gate, dir: &Path, now: SystemTime, account: Result<u64, String>) -> (u16, Value) {
        let fetch = |url: &str, limit: usize| fake.get(url, limit);
        let (status, body) = me_route(account, &Ctx { cache_dir: dir, now, gate, fetch: &fetch });
        (status, serde_json::from_str(&body).expect("the body is JSON"))
    }

    #[test]
    fn player_route_puts_the_profile_together() {
        let (fake, gate, dir) = (player_fake(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/player", "id=1234567");
        assert_eq!(status, 200);
        assert_eq!(body["id"], json!(ME));
        assert_eq!(body["name"], json!("Test Player"));
        assert_eq!((body["rank"].as_str(), body["rank_tier"].as_u64()), (Some("Oracle 3"), Some(8)));
        assert_eq!(body["record"], json!({"wins": 2, "losses": 1}));
        assert_eq!(body["matches"].as_array().unwrap().len(), 4);
        assert_eq!(body["matches"][0], json!({"match_id": 900003, "hero_id": 1, "hero": "Infernus", "win": false, "kills": 6, "deaths": 6, "assists": 13, "net_worth": 43477, "when": 1798154909, "minutes": 38}));
        assert_eq!(body["heroes"].as_array().unwrap().len(), 3);
        assert_eq!(body["heroes"][0], json!({"id": 1, "name": "Infernus", "matches": 74, "win_rate": 47.3, "kda": 2.4}));
        // The third mate has no name on record and is left out.
        assert_eq!(body["mates"], json!([{"id": 2000001, "name": "Duo Friend", "matches": 90, "win_rate": 56.7}, {"id": 2000002, "name": "Second Mate", "matches": 12, "win_rate": 58.3}]));
        assert!(body.get("problem").is_none() && body.get("found").is_none());
        // One request each, and one for all the names.
        let asked = fake.asked.borrow().clone();
        assert_eq!(
            asked,
            vec![
                format!("{BASE}/v1/assets/heroes"),
                format!("{BASE}/v1/players/1234567/match-history"),
                format!("{BASE}/v1/players/rank?account_ids=1234567"),
                format!("{BASE}/v1/players/hero-stats?account_ids=1234567"),
                format!("{BASE}/v1/assets/ranks"),
                format!("{BASE}/v1/players/1234567/mate-stats"),
                format!("{BASE}/v1/players/steam?account_ids=1234567,2000001,2000002,2000003"),
            ]
        );
        // The SteamID64 is the same player, from disk; so is a later look
        // within ten minutes.
        let (_, again) = call(&fake, &gate, dir.path(), now + Duration::from_secs(599), "/api/dl/player", &format!("id={ME_STEAM64}"));
        assert_eq!(again, body);
        assert_eq!(fake.calls.get(), 7);
        // After ten minutes the player's own four answers are asked again;
        // names and pictures are good for a day.
        call(&fake, &gate, dir.path(), now + Duration::from_secs(601), "/api/dl/player", "id=1234567");
        assert_eq!(fake.calls.get(), 11);
        assert!(fake.asked.borrow()[7..].iter().all(|url| url.contains("/v1/players/") && !url.contains("/steam")));
        // No file name shows the account, and no saved answer but the names.
        for entry in std::fs::read_dir(dir.path().join("dl")).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(!name.contains("1234567"), "{name}");
            if !name.starts_with("players-steam-") {
                assert!(!std::fs::read_to_string(entry.path()).unwrap().contains("1234567"), "{name}");
            }
        }
    }

    #[test]
    fn bad_player_and_search_requests_ask_nothing() {
        let (fake, gate, dir) = (player_fake(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        for query in ["", "id=", "id=abc", "id=-5", "id=0", "id=1.5", "id=12345678901", "id=76561197960265728", "id=765611979615002950", "id=1234567%20", "id=1,2", "account=5"] {
            let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/player", query);
            assert_eq!((status, body["error"].as_str()), (400, Some("id must be a Steam account number.")), "{query}");
        }
        let long = format!("q={}", "a".repeat(41));
        for query in ["", "q=", "q=%20", "q=+", long.as_str(), "q=%zz", "q=%FF", "q=a%00", "text=shadow"] {
            let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/search", query);
            assert_eq!((status, body["error"].as_str()), (400, Some("q must be 1 to 40 characters.")), "{query}");
        }
        let fetch = |url: &str, limit: usize| fake.get(url, limit);
        let ctx = Ctx { cache_dir: dir.path(), now, gate: &gate, fetch: &fetch };
        for path in ["/api/dl/player/1234567", "/api/dl/players", "/api/dl/me/", "/api/dl/search/shadow", "/api/dl/rank"] {
            assert!(respond(path, "id=1234567&q=x", &ctx).is_none(), "{path}");
        }
        assert_eq!(fake.calls.get(), 0);
    }

    #[test]
    fn an_account_without_matches_is_an_empty_profile() {
        // What the API answers for an account it has nothing on: empty lists
        // and a rank of zeros, all with status 200.
        let (fake, gate, dir) = (player_fake(), Gate::new(), tempfile::tempdir().unwrap());
        for part in ["/match-history", "/v1/players/hero-stats", "/mate-stats", "/v1/players/steam"] {
            fake.set(part, Ok(b"[]".to_vec()));
        }
        fake.set("/v1/players/rank", Ok(NO_RANK.as_bytes().to_vec()));
        let (status, body) = call(&fake, &gate, dir.path(), SystemTime::now(), "/api/dl/player", "id=5");
        assert_eq!(status, 200);
        assert_eq!(body, json!({"id": 5, "record": {"wins": 0, "losses": 0}, "matches": [], "heroes": [], "mates": [], "problem": "No Deadlock matches were found for this account."}));
        // The rank names were not needed, and the names were asked for one.
        assert_eq!(fake.calls.get(), 6);
        assert!(!fake.asked.borrow().iter().any(|url| url.contains("/v1/assets/ranks")));
        assert!(fake.asked.borrow().last().unwrap().ends_with("/v1/players/steam?account_ids=5"));
    }

    #[test]
    fn a_player_without_a_rank_or_with_a_protected_one_has_no_rank_fields() {
        let now = SystemTime::now();
        // No rank yet, and a protected account (left out of the rank answer).
        for answer in [NO_RANK, "[]"] {
            let (fake, gate, dir) = (player_fake(), Gate::new(), tempfile::tempdir().unwrap());
            fake.set("/v1/players/rank", Ok(answer.as_bytes().to_vec()));
            let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/player", "id=1234567");
            assert_eq!(status, 200);
            assert!(body.get("rank").is_none() && body.get("rank_tier").is_none() && body.get("problem").is_none(), "{answer}");
            assert_eq!((body["name"].as_str(), body["matches"].as_array().unwrap().len()), (Some("Test Player"), 4));
        }
        // The rank is known but its name is not: the tier alone.
        let (fake, gate, dir) = (player_fake(), Gate::new(), tempfile::tempdir().unwrap());
        fake.fail("/v1/assets/ranks", None);
        let (_, body) = call(&fake, &gate, dir.path(), now, "/api/dl/player", "id=1234567");
        assert_eq!((body.get("rank"), body["rank_tier"].as_u64(), body.get("problem")), (None, Some(8), None));
    }

    #[test]
    fn a_profile_returns_the_rest_when_a_part_fails() {
        let now = SystemTime::now();
        let (fake, gate, dir) = (player_fake(), Gate::new(), tempfile::tempdir().unwrap());
        fake.fail("/match-history", None);
        fake.set("/v1/players/hero-stats", Ok(b"<html>busy</html>".to_vec()));
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/player", "id=1234567");
        assert_eq!(status, 200);
        assert_eq!(body["problem"], json!("Could not load matches, hero records."));
        assert_eq!((body["matches"].clone(), body["heroes"].clone(), body["record"].clone()), (json!([]), json!([]), json!({"wins": 0, "losses": 0})));
        assert_eq!((body["rank"].as_str(), body["name"].as_str(), body["mates"].as_array().unwrap().len()), (Some("Oracle 3"), Some("Test Player"), 2));

        // Mates or names missing: no sentence, the section is just empty.
        let (fake, dir) = (player_fake(), tempfile::tempdir().unwrap());
        fake.fail("/mate-stats", None);
        let (_, body) = call(&fake, &gate, dir.path(), now, "/api/dl/player", "id=1234567");
        assert_eq!((body["mates"].clone(), body["name"].as_str(), body.get("problem")), (json!([]), Some("Test Player"), None));
        assert!(fake.asked.borrow().last().unwrap().ends_with("account_ids=1234567"));
        let (fake, dir) = (player_fake(), tempfile::tempdir().unwrap());
        fake.fail("/v1/players/steam", None);
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/player", "id=1234567");
        assert_eq!((status, body["mates"].clone(), body.get("name"), body.get("problem")), (200, json!([]), None, None));
        assert_eq!(body["matches"].as_array().unwrap().len(), 4);

        // Nothing of the player could be loaded: 502.
        let (fake, dir) = (player_fake(), tempfile::tempdir().unwrap());
        fake.fail("/v1/players/", None);
        fake.fail("/match-history", None);
        fake.fail("/mate-stats", None);
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/player", "id=1234567");
        assert_eq!((status, body), (502, json!({"error": "Deadlock data is not available right now."})));

        // A busy answer stops the later parts, and a saved copy stands in.
        let (fake, gate, dir) = (player_fake(), Gate::new(), tempfile::tempdir().unwrap());
        let (_, first) = call(&fake, &gate, dir.path(), now, "/api/dl/player", "id=1234567");
        fake.set("/match-history", Err(status_error(429, Some("30"))));
        let later = now + Duration::from_secs(700);
        let (status, body) = call(&fake, &gate, dir.path(), later, "/api/dl/player", "id=1234567");
        assert_eq!((status, body["problem"].as_str()), (200, Some("Showing saved numbers. The latest could not be loaded.")));
        assert_eq!(body["matches"], first["matches"]);
        assert_eq!(fake.calls.get(), 8, "only the one busy request went out");
    }

    #[test]
    fn my_profile_needs_a_steam_account_on_this_computer() {
        let (fake, gate, dir) = (player_fake(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        let (status, body) = me(&fake, &gate, dir.path(), now, Err(NO_STEAM.to_string()));
        assert_eq!((status, body), (200, json!({"found": false, "reason": "Steam was not found on this computer."})));
        assert_eq!(fake.calls.get(), 0);
        let (status, body) = me(&fake, &gate, dir.path(), now, Ok(ME));
        assert_eq!(status, 200);
        assert_eq!((body["found"].as_bool(), body["id"].as_u64(), body["name"].as_str(), body["rank"].as_str()), (Some(true), Some(ME), Some("Test Player"), Some("Oracle 3")));
        assert_eq!((body["matches"].as_array().unwrap().len(), body["heroes"].as_array().unwrap().len(), body["mates"].as_array().unwrap().len()), (4, 3, 2));
        // The same profile as the player route gives.
        let (_, player) = call(&fake, &gate, dir.path(), now, "/api/dl/player", "id=1234567");
        let mut same = body.clone();
        same.as_object_mut().unwrap().remove("found");
        assert_eq!(same, player);
        // The API gone and nothing saved: still an answer, with the reason.
        let (fake, dir) = (Fake::new(), tempfile::tempdir().unwrap());
        fake.fail("/v1/", None);
        let (status, body) = me(&fake, &gate, dir.path(), now, Ok(ME));
        assert_eq!(status, 200);
        assert_eq!(body, json!({"found": true, "id": ME, "record": {"wins": 0, "losses": 0}, "matches": [], "heroes": [], "mates": [], "problem": "Deadlock data is not available right now."}));
    }

    #[test]
    fn search_route_lists_at_most_ten_players() {
        let (fake, gate, dir) = (player_fake(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/search", "q=sha%20dow");
        assert_eq!(status, 200);
        let players = body["players"].as_array().unwrap();
        // The rows without a name or a number are left out.
        assert_eq!(players.len(), 10);
        assert_eq!(players[0], json!({"id": 3000001, "name": "Shadow 1"}));
        assert_eq!(players[9], json!({"id": 3000010, "name": "Shadow 10"}));
        assert_eq!(fake.asked.borrow().as_slice(), [format!("{BASE}/v1/players/steam-search?search_query=sha%20dow&limit=10")]);
        // Good for an hour; another text is another request.
        call(&fake, &gate, dir.path(), now + Duration::from_secs(3599), "/api/dl/search", "q=sha+dow");
        assert_eq!(fake.calls.get(), 1);
        call(&fake, &gate, dir.path(), now + Duration::from_secs(3601), "/api/dl/search", "q=sha%20dow");
        call(&fake, &gate, dir.path(), now, "/api/dl/search", "q=other");
        assert_eq!(fake.calls.get(), 3);
        // Only numbers and names are saved.
        for entry in std::fs::read_dir(dir.path().join("dl")).unwrap() {
            let saved = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            assert!(!saved.contains("profileurl") && !saved.contains("friends") && !saved.contains("matches_played_last_30d"));
        }

        // Nobody found is a 404 there: an empty list here, and it is kept.
        fake.set("/v1/players/steam-search", Err(status_error(404, None)));
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/search", "q=zqxjkv");
        assert_eq!((status, body), (200, json!({"players": []})));
        call(&fake, &gate, dir.path(), now, "/api/dl/search", "q=zqxjkv");
        assert_eq!(fake.calls.get(), 4);
        // Any other failure is not an empty list.
        fake.set("/v1/players/steam-search", Err(status_error(500, None)));
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/search", "q=new");
        assert_eq!((status, body), (502, json!({"error": "Deadlock data is not available right now."})));
    }

    #[test]
    fn rank_badges_are_pictures_from_the_assets() {
        let (fake, gate, dir) = (player_fake(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        assert_eq!(picture(&fake, &gate, dir.path(), now, "rank", "8"), Some(("image/png".to_string(), PNG.to_vec())));
        assert_eq!(fake.asked.borrow().as_slice(), [format!("{BASE}/v1/assets/ranks"), format!("{ICONS}/ranks/rank08_lg.webp")]);
        assert!(dir.path().join("img").join("dl").join("rank-8").is_file());
        // Tier 0 (no rank) has a badge too; the small one is preferred.
        assert!(picture(&fake, &gate, dir.path(), now, "rank", "0").is_some());
        assert!(fake.asked.borrow().last().unwrap().ends_with("/ranks/rank00_lg.webp"));
        // A badge made by the API is skipped for the file on the image host.
        assert!(picture(&fake, &gate, dir.path(), now, "rank", "9").is_some());
        assert!(fake.asked.borrow().last().unwrap().ends_with("/ranks/rank09_lg.png"));
        // No file on the image host, no pictures at all, a tier the assets
        // do not list, a tier that does not exist.
        let before = fake.calls.get();
        for tier in ["10", "11", "7", "12", "116", "8.5", "-1", ""] {
            assert_eq!(picture(&fake, &gate, dir.path(), now, "rank", tier), None, "{tier}");
        }
        assert_eq!(fake.calls.get(), before);
        // An SVG is not served.
        fake.set("/images/", Ok(b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec()));
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(picture(&fake, &gate, dir.path(), now, "rank", "8"), None);
    }

    // --- match order, and one match ----------------------------------------

    #[test]
    fn times_written_as_text_are_read_as_utc() {
        assert_eq!(parse_utc("1970-01-01 00:00:00"), Some(0));
        assert_eq!(parse_utc("2026-12-21 01:22:49"), Some(1797816169));
        assert_eq!(parse_utc("2024-02-29 23:59:59"), Some(1709251199), "a leap day");
        assert_eq!(parse_utc("2025-03-01 00:00:00"), Some(1740787200));
        assert_eq!(parse_utc(" 2026-12-21T01:22:49.123Z "), Some(1797816169));
        for bad in ["", "2026-12-21", "2026-12-21 01:22", "2026/12/21 01:22:49", "2026-13-21 01:22:49", "2026-00-21 01:22:49", "2026-12-00 01:22:49", "2026-12-21 24:00:00", "2026-12-21 01:60:00", "1969-12-31 23:59:59", "20a6-12-21 01:22:49", "+026-12-21 01:22:49", "ééééééééééééééééééé"] {
            assert_eq!(parse_utc(bad), None, "{bad:?}");
        }
    }

    /// The shape of a real history that looked out of order: an October 2026
    /// match, a March 2026 match the player left after nine minutes (0/0/0,
    /// outcome 0), and matches from September 2025 whose outcome was never
    /// recorded. Shown without the year, March stands between October and
    /// September; by start time the order is right. Made-up numbers, mixed up.
    const LONG_HISTORY: &str = r#"[
        {"account_id":1234567,"match_id":40000002,"hero_id":2,"start_time":1757121769,"game_mode":1,"match_mode":1,"player_team":0,"player_kills":2,"player_deaths":9,"player_assists":10,"net_worth":17721,"abandoned_time_s":null,"match_duration_s":1534,"match_result":1,"player_match_outcome":0},
        {"account_id":1234567,"match_id":50000001,"hero_id":1,"hero_level":4,"start_time":1774833769,"game_mode":1,"match_mode":1,"player_team":1,"player_kills":0,"player_deaths":0,"player_assists":0,"net_worth":13035,"abandoned_time_s":552,"match_duration_s":1692,"match_result":0,"player_match_outcome":0},
        {"account_id":1234567,"match_id":40000001,"hero_id":1,"start_time":1756950000,"player_team":0,"player_kills":7,"player_deaths":11,"player_assists":10,"abandoned_time_s":null,"match_result":0,"player_match_outcome":0},
        {"account_id":1234567,"match_id":600000001,"hero_id":1,"start_time":1791163369,"game_mode":1,"match_mode":1,"player_team":1,"player_kills":8,"player_deaths":10,"player_assists":9,"net_worth":16580,"abandoned_time_s":0,"match_duration_s":1229,"match_result":0,"player_match_outcome":2},
        {"account_id":1234567,"match_id":30000001,"hero_id":1,"player_team":0,"match_result":0},
        {"account_id":1234567,"match_id":50000001,"hero_id":1,"start_time":1,"player_team":1,"match_result":1}
    ]"#;

    #[test]
    fn matches_are_in_start_time_order_across_years_and_an_abandoned_match_stays() {
        assert_eq!((parse_utc("2026-10-05 01:22:49"), parse_utc("2026-03-30 01:22:49"), parse_utc("2025-09-06 01:22:49")), (Some(1791163369), Some(1774833769), Some(1757121769)));
        let (matches, wins, losses) = recent_matches(LONG_HISTORY, &heroes_json());
        // Newest first; the match without a start time last; the second row
        // of the same match is dropped.
        assert_eq!(matches.iter().map(|m| m["match_id"].as_u64().unwrap()).collect::<Vec<_>>(), vec![600000001, 50000001, 40000002, 40000001, 30000001]);
        let times: Vec<u64> = matches.iter().filter_map(|m| m["when"].as_u64()).collect();
        assert_eq!(times, vec![1791163369, 1774833769, 1757121769, 1756950000]);
        assert!(times.windows(2).all(|pair| pair[0] > pair[1]));
        // The match the player left is a real match (28 minutes, a hero, a
        // net worth): it is shown, marked, and counts as the loss it was.
        assert_eq!(matches[1], json!({"match_id": 50000001, "hero_id": 1, "hero": "Infernus", "win": false, "kills": 0, "deaths": 0, "assists": 0, "net_worth": 13035, "when": 1774833769, "minutes": 28, "abandoned": true}));
        assert!(matches.iter().enumerate().all(|(at, m)| m.get("abandoned").is_some() == (at == 1)), "only said when true");
        // The record counts the matches shown: the result comes from the
        // teams where the outcome was never recorded.
        assert_eq!((wins, losses), (2, 3));
        assert_eq!(matches.iter().filter(|m| m["win"] == json!(true)).count() as u64, wins);
        // The saved copy gives the same list, in the same order.
        let saved = slim_history(LONG_HISTORY).unwrap();
        assert_eq!(recent_matches(&saved, &heroes_json()).0, matches);
        // Two matches in the same second: the later number first.
        let same = r#"[{"match_id":7,"start_time":50},{"match_id":9,"start_time":50},{"match_id":8,"start_time":50},{"match_id":1,"start_time":60}]"#;
        assert_eq!(recent_matches(same, "[]").0.iter().map(|m| m["match_id"].as_u64().unwrap()).collect::<Vec<_>>(), vec![1, 9, 8, 7]);
    }

    #[test]
    fn match_numbers() {
        assert_eq!(parse_match_id("1"), Some(1));
        assert_eq!(parse_match_id("600000001"), Some(600000001));
        assert_eq!(parse_match_id("999999999999"), Some(999999999999));
        assert_eq!(parse_match_id("007"), Some(7));
        for bad in ["", "0", "000", "1234567890123", "-1", "+1", "1.5", " 1", "1 ", "1%20", "abc", "0x10", "1,2", "٣"] {
            assert_eq!(parse_match_id(bad), None, "{bad:?}");
        }
        assert_eq!(match_url(900003), format!("{BASE}/v1/matches/metadata?match_ids=900003&include_info=true&include_player_info=true&match_mode=unranked,ranked,private_lobby,coop_bot,hero_labs&limit=1"));
        assert!(cache_file_name(&match_url(900003)).starts_with("matches-metadata-"));
        assert_ne!(cache_file_name(&match_url(900003)), cache_file_name(&match_url(900004)));
    }

    /// Cut from /v1/matches/metadata?match_ids=&include_info=true&include_player_info=true
    /// (the first player is a real row with other numbers), plus a bot, a
    /// row that is on no team and a row without numbers.
    const MATCH: &str = r#"[{"match_id":900003,"start_time":"2026-12-21 01:22:49","winning_team":"Team1","duration_s":2602,"match_outcome":"TeamWin","match_mode":"Unranked","game_mode":"Normal","average_badge_team0":0,"average_badge_team1":0,"average_badge":null,"not_scored":false,"banned_hero_ids":[],"players":[
        {"account_id":2000001,"hero_id":2,"player_slot":4,"team":"Team0","hero_build_id":1042625,"pregame_hero_id":0,"kills":7,"deaths":9,"assists":6,"net_worth":45312,"last_hits":189,"denies":1,"ability_points":30,"assigned_lane":1,"player_level":34,"abandon_match_time_s":0,"player_tracked_stats":{},"accolades":[],"hero_xp_rewards":[],"power_up_buffs":[],"hero_release_votes":[],"player_match_outcome":"Loss"},
        {"account_id":1234567,"hero_id":1,"player_slot":7,"team":"Team1","kills":14,"deaths":9,"assists":20,"net_worth":55484,"player_match_outcome":"Win"},
        {"account_id":2000002,"hero_id":86,"player_slot":1,"team":"Team0","kills":3,"deaths":11,"assists":12,"net_worth":51020},
        {"account_id":2000003,"hero_id":555,"player_slot":8,"team":"Team1","kills":1,"deaths":2,"assists":3,"net_worth":60100},
        {"account_id":0,"hero_id":21,"team":"Team1","kills":0,"deaths":5,"assists":1,"net_worth":20000},
        {"account_id":2000009,"hero_id":1,"team":"Spectator","net_worth":999999},
        {"team":"Team0"}
    ]}]"#;

    fn match_fake() -> Fake {
        let fake = player_fake();
        fake.set("/v1/matches/metadata", Ok(MATCH.as_bytes().to_vec()));
        fake
    }

    #[test]
    fn match_route_lists_both_teams_richest_first() {
        let (fake, gate, dir) = (match_fake(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/match", "id=900003");
        assert_eq!(status, 200);
        assert_eq!(
            body,
            json!({"match_id": 900003, "win_team": 1, "minutes": 43, "when": 1797816169, "mode": "Unranked", "teams": [
                {"team": 0, "won": false, "players": [
                    {"id": 2000002, "name": "Second Mate", "hero_id": 86, "hero": "Violet", "kills": 3, "deaths": 11, "assists": 12, "net_worth": 51020},
                    {"id": 2000001, "name": "Duo Friend", "hero_id": 2, "hero": "Seven", "kills": 7, "deaths": 9, "assists": 6, "net_worth": 45312},
                    // A row without numbers: zeros, no hero name, nobody.
                    {"hero_id": 0, "kills": 0, "deaths": 0, "assists": 0, "net_worth": 0}
                ]},
                {"team": 1, "won": true, "players": [
                    // No name on record, and a hero the names do not know.
                    {"id": 2000003, "hero_id": 555, "kills": 1, "deaths": 2, "assists": 3, "net_worth": 60100},
                    {"id": 1234567, "name": "Test Player", "hero_id": 1, "hero": "Infernus", "kills": 14, "deaths": 9, "assists": 20, "net_worth": 55484},
                    // A bot has no account.
                    {"hero_id": 21, "hero": "Kali", "kills": 0, "deaths": 5, "assists": 1, "net_worth": 20000}
                ]}
            ]})
        );
        // The match, the hero names, and one request for every name; the row
        // that is on no team is nobody to ask about.
        assert_eq!(
            fake.asked.borrow().clone(),
            vec![match_url(900003), format!("{BASE}/v1/assets/heroes"), format!("{BASE}/v1/players/steam?account_ids=1234567,2000001,2000002,2000003")]
        );
        // What is saved of the match is the rows shown, nothing more.
        let file = dir.path().join("dl").join(cache_file_name(&match_url(900003)));
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(!saved.contains("player_tracked_stats") && !saved.contains("hero_build_id") && !saved.contains("player_slot") && !saved.contains("Team1"), "{saved}");
        assert_eq!(slim_match(&saved).unwrap(), saved);

        // A finished match never changes: 29 days later only the names and
        // the hero list are asked again, and tidying the folder left the
        // match alone.
        let (_, again) = call(&fake, &gate, dir.path(), now + Duration::from_secs(29 * DAY), "/api/dl/match", "id=900003");
        assert_eq!(again, body);
        assert_eq!(fake.calls.get(), 5);
        assert!(fake.asked.borrow()[3..].iter().all(|url| !url.contains("/v1/matches/")));
        assert!(file.is_file());
        // After 30 days it is asked for again; with the API gone the saved
        // match still answers, with no note: it cannot be out of date.
        fake.fail("/v1/", None);
        let (status, old) = call(&fake, &gate, dir.path(), now + Duration::from_secs(31 * DAY), "/api/dl/match", "id=900003");
        assert_eq!(status, 200);
        assert!(fake.asked.borrow().iter().filter(|url| url.contains("/v1/matches/")).count() == 2);
        assert_eq!((old["teams"].clone(), old.get("problem")), (body["teams"].clone(), None));
    }

    #[test]
    fn bad_match_numbers_ask_nothing() {
        let (fake, gate, dir) = (match_fake(), Gate::new(), tempfile::tempdir().unwrap());
        for query in ["", "id=", "id=0", "id=abc", "id=-1", "id=1.5", "id=1234567890123", "id=900003%20", "id=1,2", "match=900003", "match_id=900003"] {
            let (status, body) = call(&fake, &gate, dir.path(), SystemTime::now(), "/api/dl/match", query);
            assert_eq!((status, body), (400, json!({"error": "id must be a match number."})), "{query}");
        }
        let fetch = |url: &str, limit: usize| fake.get(url, limit);
        let ctx = Ctx { cache_dir: dir.path(), now: SystemTime::now(), gate: &gate, fetch: &fetch };
        for path in ["/api/dl/match/900003", "/api/dl/matches", "/api/dl/match/"] {
            assert!(respond(path, "id=900003", &ctx).is_none(), "{path}");
        }
        assert_eq!(fake.calls.get(), 0);
    }

    #[test]
    fn a_match_the_api_does_not_have_is_404_and_asked_again_after_two_minutes() {
        // No rule for the match: the fake answers 404, as the API does.
        let (fake, gate, dir) = (player_fake(), Gate::new(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/match", "id=999999999999");
        assert_eq!((status, body.to_string()), (404, r#"{"error":"That match is not available."}"#.to_string()));
        assert_eq!(fake.asked.borrow().as_slice(), [match_url(999999999999)], "nothing else is asked for a match that is not there");
        // Within two minutes the saved answer stands; then it is asked again.
        assert_eq!(call(&fake, &gate, dir.path(), now + Duration::from_secs(119), "/api/dl/match", "id=999999999999").0, 404);
        assert_eq!(fake.calls.get(), 1);
        assert_eq!(call(&fake, &gate, dir.path(), now + Duration::from_secs(121), "/api/dl/match", "id=999999999999").0, 404);
        assert_eq!(fake.calls.get(), 2);
        // Asked again and the API is busy: that is not "no such match".
        fake.set("/v1/matches/metadata", Err(status_error(503, Some("30"))));
        let (status, body) = call(&fake, &gate, dir.path(), now + Duration::from_secs(300), "/api/dl/match", "id=999999999999");
        assert_eq!((status, body), (502, json!({"error": "Deadlock data is not available right now."})));
        assert_eq!(fake.calls.get(), 3);

        // A match that just ended: not there at first, there a little later,
        // and from then on kept like any finished match.
        let (fake, gate, dir) = (player_fake(), Gate::new(), tempfile::tempdir().unwrap());
        assert_eq!(call(&fake, &gate, dir.path(), now, "/api/dl/match", "id=900003").0, 404);
        fake.set("/v1/matches/metadata", Ok(MATCH.as_bytes().to_vec()));
        assert_eq!(call(&fake, &gate, dir.path(), now + Duration::from_secs(60), "/api/dl/match", "id=900003").0, 404);
        let (status, body) = call(&fake, &gate, dir.path(), now + Duration::from_secs(130), "/api/dl/match", "id=900003");
        assert_eq!((status, body["teams"][1]["players"].as_array().map(Vec::len)), (200, Some(3)));
        let before = fake.calls.get();
        assert_eq!(call(&fake, &gate, dir.path(), now + Duration::from_secs(20 * 60), "/api/dl/match", "id=900003").0, 200);
        assert_eq!(fake.calls.get(), before);

        // An answer about another match, or without player rows, is not it.
        for answer in [r#"[{"match_id":5,"players":[{"team":"Team0","hero_id":1}]}]"#, r#"[{"match_id":900003,"players":[]}]"#, r#"[{"match_id":900003,"winning_team":"Team0"}]"#, "[]"] {
            let (fake, dir) = (player_fake(), tempfile::tempdir().unwrap());
            fake.set("/v1/matches/metadata", Ok(answer.as_bytes().to_vec()));
            assert_eq!(call(&fake, &gate, dir.path(), now, "/api/dl/match", "id=900003").0, 404, "{answer}");
            assert_eq!(fake.calls.get(), 1);
        }
        // Nothing saved and no API, or an error page: 502, and nothing kept.
        let (fake, dir) = (player_fake(), tempfile::tempdir().unwrap());
        fake.fail("/v1/matches/metadata", None);
        assert_eq!(call(&fake, &gate, dir.path(), now, "/api/dl/match", "id=900003").0, 502);
        fake.set("/v1/matches/metadata", Ok(b"<html>busy</html>".to_vec()));
        assert_eq!(call(&fake, &gate, dir.path(), now, "/api/dl/match", "id=900003").0, 502);
        assert!(std::fs::read_dir(dir.path().join("dl")).map(|d| d.count()).unwrap_or(0) == 0);
    }

    #[test]
    fn a_match_shows_without_names_and_in_other_forms() {
        let now = SystemTime::now();
        // The names cannot be loaded: no word about it, the match shows.
        let (fake, gate, dir) = (match_fake(), Gate::new(), tempfile::tempdir().unwrap());
        fake.fail("/v1/players/steam", None);
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/match", "id=900003");
        assert_eq!((status, body.get("problem")), (200, None));
        let players = body["teams"][1]["players"].as_array().unwrap();
        assert!(players.iter().all(|p| p.get("name").is_none()));
        assert_eq!((players[1]["id"].as_u64(), players[1]["hero"].as_str()), (Some(ME), Some("Infernus")));
        // The hero names cannot be loaded: said, and the numbers show.
        let (fake, dir) = (match_fake(), tempfile::tempdir().unwrap());
        fake.fail("/v1/assets/heroes", None);
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/match", "id=900003");
        assert_eq!((status, body["problem"].as_str()), (200, Some("Could not load hero names.")));
        assert_eq!((body["teams"][1]["players"][1]["hero_id"].as_u64(), body["teams"][1]["players"][1].get("hero"), body["teams"][1]["players"][1]["name"].as_str()), (Some(1), None, Some("Test Player")));

        // A match against bots lists only the people; teams and times as
        // numbers are read too; no winner, length or mode known: left out.
        let (fake, dir) = (match_fake(), tempfile::tempdir().unwrap());
        fake.set("/v1/matches/metadata", Ok(br#"[{"match_id":5,"start_time":1798000000,"winning_team":0,"duration_s":600,"match_mode":"CoopBot","game_mode":"Normal","players":[{"account_id":1234567,"hero_id":1,"team":0,"kills":1,"net_worth":5}]}]"#.to_vec()));
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/match", "id=5");
        assert_eq!(status, 200);
        assert_eq!(
            body,
            json!({"match_id": 5, "win_team": 0, "minutes": 10, "when": 1798000000, "mode": "Bots", "teams": [
                {"team": 0, "won": true, "players": [{"id": ME, "name": "Test Player", "hero_id": 1, "hero": "Infernus", "kills": 1, "deaths": 0, "assists": 0, "net_worth": 5}]},
                {"team": 1, "won": false, "players": []}
            ]})
        );
        fake.set("/v1/matches/metadata", Ok(br#"[{"match_id":6,"start_time":"soon","winning_team":"Team7","duration_s":null,"match_mode":"SomethingNew","game_mode":null,"players":[{"account_id":4294967296,"hero_id":2,"team":"Team1"}]}]"#.to_vec()));
        let (status, body) = call(&fake, &gate, dir.path(), now, "/api/dl/match", "id=6");
        assert_eq!(status, 200);
        assert_eq!(body, json!({"match_id": 6, "teams": [{"team": 0, "players": []}, {"team": 1, "players": [{"hero_id": 2, "hero": "Seven", "kills": 0, "deaths": 0, "assists": 0, "net_worth": 0}]}]}));
        assert_eq!(mode_label(Some("Ranked"), Some("Normal")), Some("Ranked"));
        assert_eq!(mode_label(Some("private_lobby"), None), Some("Private lobby"));
        assert_eq!(mode_label(Some("HeroLabs"), Some("Normal")), Some("Hero Labs"));
        assert_eq!(mode_label(Some("Unranked"), Some("StreetBrawl")), Some("Street Brawl"));
        assert_eq!(mode_label(Some("unranked"), Some("street_brawl")), Some("Street Brawl"));
        assert_eq!(mode_label(None, None), None);
    }
}

#[cfg(test)]
mod live {
    use super::*;

    /// One real look at a match of the account signed in on this computer.
    /// Prints counts only. By hand:
    /// `cargo test deadlock::live::live_match -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_match_of_the_signed_in_account() {
        let dir = tempfile::tempdir().unwrap();
        let (_, me) = api("/api/dl/me", "", dir.path()).unwrap();
        let me: Value = serde_json::from_str(&me).unwrap();
        let first = me["matches"].get(0).expect("the signed-in account has a match");
        let id = first["match_id"].as_u64().unwrap();
        let (status, body) = api("/api/dl/match", &format!("id={id}"), dir.path()).unwrap();
        assert_eq!(status, 200);
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["when"], first["when"], "the start time is read as UTC");
        assert_eq!(body["minutes"], first["minutes"]);
        for team in body["teams"].as_array().unwrap() {
            let players = team["players"].as_array().unwrap();
            let named = players.iter().filter(|p| p.get("name").is_some()).count();
            let heroes = players.iter().filter(|p| p.get("hero").is_some()).count();
            let sorted = players.windows(2).all(|pair| pair[0]["net_worth"].as_u64() >= pair[1]["net_worth"].as_u64());
            println!("team {}: {} players, {named} with a name, {heroes} with a hero name, richest first: {sorted}, won: {}", team["team"], players.len(), team["won"]);
        }
        println!("mode known: {}, problem: {}, rank in profile: {}", body.get("mode").is_some(), body.get("problem").is_some(), me.get("rank_tier").is_some());
    }

    /// One real run against the API. By hand: `cargo test deadlock:: -- --ignored`.
    #[test]
    #[ignore]
    fn live_hero_list_has_sensible_numbers() {
        let dir = tempfile::tempdir().unwrap();
        let (status, body) = api("/api/dl/heroes", "rank=all", dir.path()).unwrap();
        assert_eq!(status, 200, "{body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        let heroes = body["heroes"].as_array().unwrap();
        assert!(heroes.len() >= 20, "{} heroes", heroes.len());
        for hero in heroes {
            let (win, pick) = (hero["win_rate"].as_f64().unwrap(), hero["pick_rate"].as_f64().unwrap());
            assert!((30.0..=70.0).contains(&win), "{hero}");
            assert!(pick > 0.0 && pick <= 100.0, "{hero}");
            assert!(!hero["name"].as_str().unwrap().is_empty());
        }
        let picks: f64 = heroes.iter().map(|h| h["pick_rate"].as_f64().unwrap()).sum();
        assert!((1100.0..=1300.0).contains(&picks), "pick rates add up to {picks}, expected about 1200");
        assert!(body["updated"].as_u64().unwrap() > 1_700_000_000);
    }

    /// One real search. By hand: `cargo test deadlock:: -- --ignored`.
    #[test]
    #[ignore]
    fn live_search_finds_players() {
        let dir = tempfile::tempdir().unwrap();
        let (status, body) = api("/api/dl/search", "q=shadow", dir.path()).unwrap();
        assert_eq!(status, 200, "{body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        let players = body["players"].as_array().unwrap();
        assert!(!players.is_empty() && players.len() <= 10, "{} players", players.len());
        for player in players {
            assert!(player["id"].as_u64().unwrap() > 0);
            assert!(!player["name"].as_str().unwrap().is_empty());
        }
    }}
