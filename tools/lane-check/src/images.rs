//! Icons for the page, served by this window only: the page never loads a
//! picture from another site. League icons come from CommunityDragon, are
//! fetched once and then kept on disk.
//!
//! Everything a request path can say is checked against fixed lists here,
//! before any file or network is touched.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// The only host League icons are ever fetched from.
pub const HOST: &str = "raw.communitydragon.org";
const GAME_DATA: &str = "https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default/";
/// Small crests, 80 by 80. There is no PNG for emerald in this folder.
const MINI_CRESTS: &str = "https://raw.communitydragon.org/latest/plugins/rcp-fe-lol-static-assets/global/default/images/ranked-mini-crests/";
/// Full crests, 500 by 500: used for the one tier the small set lacks.
const FULL_CRESTS: &str = "https://raw.communitydragon.org/latest/plugins/rcp-fe-lol-shared-components/global/default/";
/// What an `iconPath` in the game data must start with.
const ASSETS: &str = "/lol-game-data/assets/";
/// A picture this size or larger is not served or kept.
pub const MAX_BYTES: usize = 1024 * 1024;
const MAX_ID_DIGITS: usize = 9;
const MAX_ICON_PATH: usize = 300;

/// Solo queue tiers, lowest first.
pub const TIERS: [&str; 10] = ["iron", "bronze", "silver", "gold", "platinum", "emerald", "diamond", "master", "grandmaster", "challenger"];
const UNRANKED: &str = "unranked";

/// A League icon the page may ask for.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Icon {
    Champion(u32),
    Perk(u32),
    Style(u32),
    Spell(u32),
    /// One of [`TIERS`], or "unranked".
    Rank(&'static str),
}

/// What an `/img/...` path asks for.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Target<'a> {
    Lol(Icon),
    /// `/img/dl/{kind}/{id}`: answered by the Deadlock side.
    Deadlock { kind: &'a str, id: &'a str },
}

/// The tier as the page gets it: lowercase and one of [`TIERS`], or ""
/// for unranked and for anything else the client might say.
pub fn tier(text: &str) -> &'static str {
    TIERS.iter().copied().find(|t| t.eq_ignore_ascii_case(text)).unwrap_or("")
}

fn number(text: &str) -> Option<u32> {
    if text.is_empty() || text.len() > MAX_ID_DIGITS || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// A plain word for the Deadlock side: it goes into no path or address
/// here, and still only letters, digits, `_` and `-` get through.
fn word(text: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `/img/{game}/{kind}/{id}` and nothing else: exactly three parts, a
/// known game and kind, digits for an id, a known tier for a rank.
pub fn parse(path: &str) -> Option<Target<'_>> {
    let mut parts = path.strip_prefix("/img/")?.split('/');
    let (game, kind, id) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    match game {
        "lol" => Some(Target::Lol(match kind {
            "champion" => Icon::Champion(number(id)?),
            "perk" => Icon::Perk(number(id)?),
            "style" => Icon::Style(number(id)?),
            "spell" => Icon::Spell(number(id)?),
            "rank" => Icon::Rank(TIERS.iter().copied().chain([UNRANKED]).find(|t| *t == id)?),
            _ => return None,
        })),
        "dl" if word(kind, 32) && word(id, 64) => Some(Target::Deadlock { kind, id }),
        _ => None,
    }
}

impl Icon {
    /// Where the icon is kept, below the image cache folder. Built from
    /// fixed words and a number only, so it cannot leave that folder.
    pub fn file(&self) -> String {
        match self {
            Icon::Champion(id) => format!("lol/champion/{id}.img"),
            Icon::Perk(id) => format!("lol/perk/{id}.img"),
            Icon::Style(id) => format!("lol/style/{id}.img"),
            Icon::Spell(id) => format!("lol/spell/{id}.img"),
            Icon::Rank(tier) => format!("lol/rank/{tier}.img"),
        }
    }

    /// The address of a champion or rank icon, known without any game
    /// data. None for the kinds whose address is in the game data.
    pub fn fixed_url(&self) -> Option<String> {
        match self {
            Icon::Champion(id) => Some(format!("{GAME_DATA}v1/champion-icons/{id}.png")),
            Icon::Rank("emerald") => Some(format!("{FULL_CRESTS}emerald.png")),
            Icon::Rank(tier) => Some(format!("{MINI_CRESTS}{tier}.png")),
            Icon::Perk(_) | Icon::Style(_) | Icon::Spell(_) => None,
        }
    }
}

/// The address for an `iconPath` from the game data. CommunityDragon's
/// rule: `/lol-game-data/assets/<path>` is `<path>` in lowercase under the
/// game data folder. Anything but a plain path below that prefix is refused.
pub fn asset_url(icon_path: &str) -> Option<String> {
    let rest = icon_path.strip_prefix(ASSETS)?;
    let plain = rest.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b'-'));
    if rest.is_empty() || icon_path.len() > MAX_ICON_PATH || !plain || rest.contains("..") || rest.starts_with('/') {
        return None;
    }
    Some(format!("{GAME_DATA}{}", rest.to_ascii_lowercase()))
}

/// The content type, from the first bytes alone: PNG, JPEG or WebP.
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Whether an answer is a picture worth keeping: status 200, under
/// [`MAX_BYTES`], and it starts like a PNG, JPEG or WebP. An error page
/// never passes.
pub fn accept(status: u16, body: &[u8]) -> Option<&'static str> {
    if status != 200 || body.len() >= MAX_BYTES {
        return None;
    }
    sniff(body)
}

fn cache_file(dir: &Path, icon: &Icon) -> PathBuf {
    dir.join(icon.file())
}

/// The icon from disk, with its content type. A file that is not a
/// picture (or is too large) counts as missing.
pub fn read_cached(dir: &Path, icon: &Icon) -> Option<(&'static str, Vec<u8>)> {
    let path = cache_file(dir, icon);
    if std::fs::metadata(&path).ok()?.len() >= MAX_BYTES as u64 {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    Some((accept(200, &bytes)?, bytes))
}

static TEMP_NUMBER: AtomicU64 = AtomicU64::new(0);

/// Writes to a temporary file of its own in the same folder, then renames
/// it into place, so a half-written picture is never served and two
/// requests for the same icon do not write into each other.
fn write_cached(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut temp = path.as_os_str().to_owned();
    temp.push(format!(".{}-{}.tmp", std::process::id(), TEMP_NUMBER.fetch_add(1, Ordering::Relaxed)));
    let temp = PathBuf::from(temp);
    let written = (|| {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

/// What a fetch gives: the status and the body, or why there was no answer.
pub type Answer = Result<(u16, Vec<u8>), String>;

/// Why there is no picture.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Miss {
    /// The host answered, and not with a picture: asking again soon is pointless.
    NotAPicture,
    /// No answer (offline, timeout), or an address that is never asked for.
    NoAnswer,
}

/// Fetches the icon from `url` and keeps it on disk. Only a real picture
/// is kept or returned; any other answer leaves no file. An address on
/// any host but [`HOST`] is never asked for.
pub fn fetch_and_cache(dir: &Path, icon: &Icon, url: &str, fetch: &dyn Fn(&str) -> Answer) -> Result<(&'static str, Vec<u8>), Miss> {
    if !url.strip_prefix("https://").and_then(|rest| rest.strip_prefix(HOST)).is_some_and(|rest| rest.starts_with('/')) {
        return Err(Miss::NoAnswer);
    }
    let (status, bytes) = fetch(url).map_err(|_| Miss::NoAnswer)?;
    let content_type = accept(status, &bytes).ok_or(Miss::NotAPicture)?;
    // A picture that cannot be saved is still shown; the next ask fetches again.
    let _ = write_cached(&cache_file(dir, icon), &bytes);
    Ok((content_type, bytes))
}

/// One real fetch: status and body. No key, no account, no user data.
/// Redirects are not followed, so the answer always comes from the host
/// in `url`, and a body of [`MAX_BYTES`] or more is an error.
pub fn fetch(url: &str) -> Answer {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(15)))
        .input_buffer_size(crate::lcu::INPUT_BUFFER)
        .output_buffer_size(crate::lcu::OUTPUT_BUFFER)
        .user_agent(concat!("lane-check/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let mut response = agent.get(url).call().map_err(|e| e.to_string())?;
    let status = response.status().as_u16();
    let bytes = response.body_mut().with_config().limit(MAX_BYTES as u64).read_to_vec().map_err(|e| e.to_string())?;
    Ok((status, bytes))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::RefCell;

    pub const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR and so on";
    const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF";
    const WEBP: &[u8] = b"RIFF\x24\0\0\0WEBPVP8 ";
    const CHAMPION_URL: &str = "https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default/v1/champion-icons/266.png";

    #[test]
    fn every_kind_of_league_icon_parses() {
        assert_eq!(parse("/img/lol/champion/266"), Some(Target::Lol(Icon::Champion(266))));
        assert_eq!(parse("/img/lol/perk/8010"), Some(Target::Lol(Icon::Perk(8010))));
        assert_eq!(parse("/img/lol/style/8000"), Some(Target::Lol(Icon::Style(8000))));
        assert_eq!(parse("/img/lol/spell/4"), Some(Target::Lol(Icon::Spell(4))));
        assert_eq!(parse("/img/lol/champion/0"), Some(Target::Lol(Icon::Champion(0))));
        assert_eq!(parse("/img/lol/champion/999999999"), Some(Target::Lol(Icon::Champion(999_999_999))));
        for tier in TIERS {
            assert_eq!(parse(&format!("/img/lol/rank/{tier}")), Some(Target::Lol(Icon::Rank(tier))));
        }
        assert_eq!(parse("/img/lol/rank/unranked"), Some(Target::Lol(Icon::Rank("unranked"))));
    }

    #[test]
    fn deadlock_images_parse_as_plain_words() {
        assert_eq!(parse("/img/dl/hero/13"), Some(Target::Deadlock { kind: "hero", id: "13" }));
        assert_eq!(parse("/img/dl/item/upgrade_magic-carpet"), Some(Target::Deadlock { kind: "item", id: "upgrade_magic-carpet" }));
        let long = "a".repeat(65);
        for bad in ["/img/dl/hero/", "/img/dl//13", "/img/dl/hero/1.png", "/img/dl/hero/..", "/img/dl/he.ro/1", "/img/dl/hero/1/2", "/img/dl/hero/a b", "/img/dl/hero/a%2Fb", "/img/dl/hero"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert_eq!(parse(&format!("/img/dl/hero/{long}")), None);
        assert_eq!(parse(&format!("/img/dl/{}/1", "k".repeat(33))), None);
    }

    #[test]
    fn anything_else_is_refused() {
        for bad in [
            "/img/lol/champion/../../x",
            "/img/lol/champion/abc",
            "/img/lol/champion/",
            "/img/lol/champion",
            "/img/lol/champion/266/",
            "/img/lol/champion/266/x",
            "/img/lol/champion/266.png",
            "/img/lol/champion/-1",
            "/img/lol/champion/+1",
            "/img/lol/champion/1e3",
            "/img/lol/champion/ 1",
            "/img/lol/champion/1234567890",
            "/img/lol/champion/%32",
            "/img/lol/champion/\u{0661}",
            "/img/lol/Champion/266",
            "/img/lol/item/1001",
            "/img/lol/rank/Gold",
            "/img/lol/rank/gold.png",
            "/img/lol/rank/wood",
            "/img/lol/rank/..",
            "/img/lol/rank/",
            "/img/tft/champion/1",
            "/img/LOL/champion/1",
            "/img//champion/1",
            "/img/",
            "/img",
            "/imglol/champion/1",
            "img/lol/champion/1",
            "/img/lol\\champion\\1",
            "",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn tiers_are_lowercase_and_from_the_list() {
        assert_eq!(tier("GOLD"), "gold");
        assert_eq!(tier("Grandmaster"), "grandmaster");
        assert_eq!(tier("emerald"), "emerald");
        for none in ["", "NONE", "NA", "UNRANKED", "wood", "gold ", "../gold"] {
            assert_eq!(tier(none), "", "{none}");
        }
    }

    #[test]
    fn cache_files_stay_below_the_image_folder() {
        assert_eq!(Icon::Champion(266).file(), "lol/champion/266.img");
        assert_eq!(Icon::Perk(8010).file(), "lol/perk/8010.img");
        assert_eq!(Icon::Style(8000).file(), "lol/style/8000.img");
        assert_eq!(Icon::Spell(4).file(), "lol/spell/4.img");
        assert_eq!(Icon::Rank("gold").file(), "lol/rank/gold.img");
        // The same number as a perk and as a spell are different files.
        assert_ne!(Icon::Perk(4).file(), Icon::Spell(4).file());
    }

    #[test]
    fn champion_and_rank_addresses_need_no_game_data() {
        assert_eq!(Icon::Champion(266).fixed_url().as_deref(), Some(CHAMPION_URL));
        assert_eq!(
            Icon::Rank("gold").fixed_url().as_deref(),
            Some("https://raw.communitydragon.org/latest/plugins/rcp-fe-lol-static-assets/global/default/images/ranked-mini-crests/gold.png")
        );
        assert_eq!(
            Icon::Rank("emerald").fixed_url().as_deref(),
            Some("https://raw.communitydragon.org/latest/plugins/rcp-fe-lol-shared-components/global/default/emerald.png")
        );
        for icon in [Icon::Perk(8010), Icon::Style(8000), Icon::Spell(4)] {
            assert_eq!(icon.fixed_url(), None);
        }
        // Every address there is starts at the one host.
        for tier in TIERS.iter().copied().chain(["unranked"]) {
            assert!(Icon::Rank(tier).fixed_url().unwrap().starts_with("https://raw.communitydragon.org/"), "{tier}");
        }
    }

    #[test]
    fn icon_paths_from_the_game_data_become_lowercase_addresses() {
        assert_eq!(
            asset_url("/lol-game-data/assets/v1/perk-images/Styles/Precision/Conqueror/Conqueror.png").as_deref(),
            Some("https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default/v1/perk-images/styles/precision/conqueror/conqueror.png")
        );
        assert_eq!(
            asset_url("/lol-game-data/assets/DATA/Spells/Icons2D/Summoner_flash.png").as_deref(),
            Some("https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default/data/spells/icons2d/summoner_flash.png")
        );
        assert_eq!(
            asset_url("/lol-game-data/assets/v1/perk-images/Styles/7201_Precision.png").as_deref(),
            Some("https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default/v1/perk-images/styles/7201_precision.png")
        );
    }

    #[test]
    fn odd_icon_paths_are_refused() {
        let long = format!("/lol-game-data/assets/{}.png", "a".repeat(300));
        for bad in [
            "",
            "/lol-game-data/assets/",
            "/lol-game-data/assets",
            "lol-game-data/assets/v1/x.png",
            "/LOL-GAME-DATA/ASSETS/v1/x.png",
            "/other/assets/v1/x.png",
            "https://evil.example/x.png",
            "//evil.example/x.png",
            "/lol-game-data/assets/../../../x.png",
            "/lol-game-data/assets/v1/../x.png",
            "/lol-game-data/assets/v1/x..png",
            "/lol-game-data/assets//evil.example/x.png",
            "/lol-game-data/assets/v1/x.png?y=1",
            "/lol-game-data/assets/v1/x.png#y",
            "/lol-game-data/assets/v1/a b.png",
            "/lol-game-data/assets/v1/a%2e%2e/x.png",
            "/lol-game-data/assets/v1\\x.png",
            "/lol-game-data/assets/v1/@evil.example/x.png",
            "/lol-game-data/assets/v1/x:y.png",
            "/lol-game-data/assets/v1/\u{00e9}.png",
            long.as_str(),
        ] {
            assert_eq!(asset_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_content_type_comes_from_the_first_bytes() {
        assert_eq!(sniff(PNG), Some("image/png"));
        assert_eq!(sniff(JPEG), Some("image/jpeg"));
        assert_eq!(sniff(WEBP), Some("image/webp"));
        let not_pictures: [&[u8]; 9] = [b"", b"\x89PNG", b"<html>404</html>", b"<svg xmlns='http://www.w3.org/2000/svg'/>", b"GIF89a", b"RIFF\x24\0\0\0WAVEfmt ", b"RIFF\x24\0\0\0WEB", b"\xff\xd8", b"{\"error\":1}"];
        for bytes in not_pictures {
            assert_eq!(sniff(bytes), None, "{bytes:?}");
        }
    }

    #[test]
    fn only_a_200_with_a_picture_under_the_limit_is_accepted() {
        assert_eq!(accept(200, PNG), Some("image/png"));
        for status in [201, 204, 206, 301, 304, 403, 404, 500, 503] {
            assert_eq!(accept(status, PNG), None, "{status}");
        }
        assert_eq!(accept(200, b"<html>busy</html>"), None);
        assert_eq!(accept(200, b""), None);
        let mut big = PNG.to_vec();
        big.resize(MAX_BYTES - 1, 0);
        assert_eq!(accept(200, &big), Some("image/png"));
        big.push(0);
        assert_eq!(accept(200, &big), None);
    }

    fn files_in(dir: &Path) -> Vec<String> {
        let mut found = Vec::new();
        let mut folders = vec![dir.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                if entry.path().is_dir() {
                    folders.push(entry.path());
                } else {
                    found.push(entry.path().strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        found.sort();
        found
    }

    #[test]
    fn an_icon_is_fetched_once_and_then_read_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let icon = Icon::Champion(266);
        assert_eq!(read_cached(dir.path(), &icon), None);
        let asked = RefCell::new(Vec::new());
        let fetch = |url: &str| -> Result<(u16, Vec<u8>), String> {
            asked.borrow_mut().push(url.to_string());
            Ok((200, PNG.to_vec()))
        };
        let url = icon.fixed_url().unwrap();
        assert_eq!(fetch_and_cache(dir.path(), &icon, &url, &fetch), Ok(("image/png", PNG.to_vec())));
        assert_eq!(*asked.borrow(), vec![CHAMPION_URL.to_string()]);
        assert_eq!(read_cached(dir.path(), &icon), Some(("image/png", PNG.to_vec())));
        // Exactly the one file, and no temporary file left behind.
        assert_eq!(files_in(dir.path()), vec!["lol/champion/266.img".to_string()]);
        // Another icon is another file.
        assert_eq!(read_cached(dir.path(), &Icon::Champion(1)), None);
        assert_eq!(read_cached(dir.path(), &Icon::Perk(266)), None);
    }

    #[test]
    fn the_content_type_follows_the_bytes_not_the_address() {
        let dir = tempfile::tempdir().unwrap();
        let icon = Icon::Rank("gold");
        let fetch = |_: &str| -> Result<(u16, Vec<u8>), String> { Ok((200, WEBP.to_vec())) };
        assert_eq!(fetch_and_cache(dir.path(), &icon, &icon.fixed_url().unwrap(), &fetch).map(|(t, _)| t), Ok("image/webp"));
        assert_eq!(read_cached(dir.path(), &icon).map(|(t, _)| t), Some("image/webp"));
    }

    #[test]
    fn an_error_page_or_a_failed_fetch_is_never_kept() {
        let mut big = PNG.to_vec();
        big.resize(MAX_BYTES, 0);
        let answers: Vec<Result<(u16, Vec<u8>), String>> = vec![
            Ok((404, b"<html>not found</html>".to_vec())),
            Ok((404, PNG.to_vec())),
            Ok((200, b"<html>busy</html>".to_vec())),
            Ok((200, b"<svg/>".to_vec())),
            Ok((200, Vec::new())),
            Ok((200, big)),
            Ok((503, Vec::new())),
            Err("offline".to_string()),
        ];
        for answer in answers {
            let dir = tempfile::tempdir().unwrap();
            let icon = Icon::Champion(266);
            let fetch = |_: &str| answer.clone();
            // Only a fetch with no answer at all is worth trying again soon.
            let miss = if answer.is_ok() { Miss::NotAPicture } else { Miss::NoAnswer };
            assert_eq!(fetch_and_cache(dir.path(), &icon, CHAMPION_URL, &fetch), Err(miss), "{:?}", answer.as_ref().map(|(s, b)| (*s, b.len())));
            assert!(files_in(dir.path()).is_empty());
            assert_eq!(read_cached(dir.path(), &icon), None);
        }
    }

    #[test]
    fn no_other_host_is_ever_asked() {
        let dir = tempfile::tempdir().unwrap();
        let fetch = |url: &str| -> Result<(u16, Vec<u8>), String> { panic!("asked for {url}") };
        for bad in [
            "http://raw.communitydragon.org/x.png",
            "https://evil.example/x.png",
            "https://raw.communitydragon.org.evil.example/x.png",
            "https://raw.communitydragon.org@evil.example/x.png",
            "https://raw.communitydragon.org:8443/x.png",
            "https://raw.communitydragon.org",
            "//raw.communitydragon.org/x.png",
            "",
        ] {
            assert_eq!(fetch_and_cache(dir.path(), &Icon::Champion(1), bad, &fetch), Err(Miss::NoAnswer), "{bad}");
        }
    }

    #[test]
    fn a_broken_or_oversized_cache_file_counts_as_missing_and_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let icon = Icon::Spell(4);
        let path = cache_file(dir.path(), &icon);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"<html>saved by mistake</html>").unwrap();
        assert_eq!(read_cached(dir.path(), &icon), None);
        let mut big = PNG.to_vec();
        big.resize(MAX_BYTES, 0);
        std::fs::write(&path, &big).unwrap();
        assert_eq!(read_cached(dir.path(), &icon), None);
        let fetch = |_: &str| -> Result<(u16, Vec<u8>), String> { Ok((200, JPEG.to_vec())) };
        let url = asset_url("/lol-game-data/assets/DATA/Spells/Icons2D/Summoner_flash.png").unwrap();
        assert_eq!(fetch_and_cache(dir.path(), &icon, &url, &fetch), Ok(("image/jpeg", JPEG.to_vec())));
        assert_eq!(read_cached(dir.path(), &icon), Some(("image/jpeg", JPEG.to_vec())));
    }
}

#[cfg(test)]
mod live {
    use super::*;

    /// Two real fetches: one champion icon and one rank crest. Run by
    /// hand: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn live_champion_icon_and_rank_crest_are_pictures() {
        let dir = tempfile::tempdir().unwrap();
        for icon in [Icon::Champion(266), Icon::Rank("gold")] {
            let url = icon.fixed_url().unwrap();
            assert_eq!(fetch_and_cache(dir.path(), &icon, &url, &fetch).map(|(t, _)| t), Ok("image/png"), "{url}");
            assert!(read_cached(dir.path(), &icon).is_some(), "{url}");
        }
    }
}
