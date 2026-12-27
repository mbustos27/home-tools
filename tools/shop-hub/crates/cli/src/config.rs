//! `config.toml` in the data folder (`%APPDATA%\shop-hub`, or `SHOP_HUB_DATA_DIR`):
//!
//! ```toml
//! # Shopify asks every catalog request to name an agent profile at an https address you control.
//! ucp_agent_profile_url = "https://example.com/shop-hub-agent.json"
//! # Hours between automatic checks for new watch items (6 to 720; default 12).
//! default_check_hours = 12
//! ```
//!
//! A missing file is fine (the defaults apply). Keys never go here: they live in `keys.toml`.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use shop_core::model::MIN_CHECK_HOURS;
use shop_core::valid::MAX_CHECK_HOURS;

pub const CONFIG_FILE: &str = "config.toml";
/// Hours between checks when neither the command nor the config says.
pub const DEFAULT_CHECK_HOURS: u32 = 12;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The user's own UCP agent profile (needed for `shop find`).
    #[serde(default)]
    pub ucp_agent_profile_url: Option<String>,
    /// Hours between automatic checks for new watch items.
    #[serde(default)]
    pub default_check_hours: Option<u32>,
}

impl Config {
    /// The hours for a new watch item: the config's value, else 12.
    pub fn check_hours(&self) -> u32 {
        self.default_check_hours.unwrap_or(DEFAULT_CHECK_HOURS)
    }
}

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(CONFIG_FILE)
}

/// Reads `config.toml` from `data_dir`. A missing file gives the defaults.
pub fn load(data_dir: &Path) -> Result<Config, String> {
    let p = path(data_dir);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(e) => return Err(format!("could not read {}: {e}", p.display())),
    };
    parse(&text).map_err(|e| format!("{}: {e}", p.display()))
}

/// Parses and checks the config text.
pub fn parse(text: &str) -> Result<Config, String> {
    let c: Config = toml::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.message().to_string())?;
    if let Some(h) = c.default_check_hours {
        if !(MIN_CHECK_HOURS..=MAX_CHECK_HOURS).contains(&h) {
            return Err(format!("default_check_hours = {h} is outside {MIN_CHECK_HOURS} to {MAX_CHECK_HOURS}"));
        }
    }
    if let Some(u) = &c.ucp_agent_profile_url {
        if !u.trim().is_empty() && !u.trim().to_ascii_lowercase().starts_with("https://") {
            return Err("ucp_agent_profile_url must start with https://".into());
        }
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_values() {
        assert_eq!(parse("").unwrap(), Config::default());
        assert_eq!(Config::default().check_hours(), 12);
        let c = parse("ucp_agent_profile_url = \"https://example.com/agent.json\"\ndefault_check_hours = 24\n").unwrap();
        assert_eq!(c.check_hours(), 24);
        assert_eq!(c.ucp_agent_profile_url.as_deref(), Some("https://example.com/agent.json"));
    }

    #[test]
    fn bad_values_are_refused() {
        assert!(parse("default_check_hours = 1").unwrap_err().contains("outside"));
        assert!(parse("ucp_agent_profile_url = \"http://example.com/a.json\"").is_err());
        assert!(parse("api_key = \"x\"").is_err(), "unknown fields (keys) are refused");
    }

    #[test]
    fn missing_file_is_the_defaults() {
        let dir = crate::testdir("config");
        assert_eq!(load(&dir).unwrap(), Config::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
