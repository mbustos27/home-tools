//! The user's own API keys: `keys.toml` in shop-hub's data folder (`%APPDATA%\shop-hub`, or
//! `SHOP_HUB_DATA_DIR`), with environment variables taking precedence field by field.
//!
//! ```toml
//! [ship24]
//! api_key = "..."
//! monthly_shipments = 10   # optional: the plan's new shipments per month (free plan: 10)
//! [dhl]
//! api_key = "..."
//! [fedex]
//! client_id = "..."
//! client_secret = "..."
//! [ups]
//! client_id = "..."
//! client_secret = "..."
//! ```
//!
//! Keys are never printed, logged, put in a URL or an error message, or sent anywhere but their
//! own API host. [`Secret`] has no `Display`, and its `Debug` shows `<redacted>`. Missing keys are
//! not an error: those services are simply not used.

use std::fmt;
use std::path::PathBuf;

use serde::Deserialize;

use crate::Service;

pub const ENV_SHIP24_KEY: &str = "SHOP_HUB_SHIP24_KEY";
pub const ENV_DHL_KEY: &str = "SHOP_HUB_DHL_KEY";
pub const ENV_FEDEX_CLIENT_ID: &str = "SHOP_HUB_FEDEX_CLIENT_ID";
pub const ENV_FEDEX_CLIENT_SECRET: &str = "SHOP_HUB_FEDEX_CLIENT_SECRET";
pub const ENV_UPS_CLIENT_ID: &str = "SHOP_HUB_UPS_CLIENT_ID";
pub const ENV_UPS_CLIENT_SECRET: &str = "SHOP_HUB_UPS_CLIENT_SECRET";

/// A key, client id, client secret or access token.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// `None` for an empty or blank value.
    pub fn new(value: impl Into<String>) -> Option<Secret> {
        let v = value.into().trim().to_string();
        (!v.is_empty()).then_some(Secret(v))
    }

    /// The value, for building the one request that needs it. Crate-private on purpose.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// OAuth client credentials (FedEx, UPS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientCreds {
    pub client_id: Secret,
    pub client_secret: Secret,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keys {
    pub ship24: Option<Secret>,
    /// New Ship24 shipments the plan allows per month; `None` means the free plan's 10.
    pub ship24_monthly_shipments: Option<u32>,
    pub dhl: Option<Secret>,
    pub fedex: Option<ClientCreds>,
    pub ups: Option<ClientCreds>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeysError {
    /// The file exists but could not be read.
    Unreadable { path: String, reason: String },
    /// Not valid TOML. Only the line is given: the parser's own message quotes the file, and the
    /// file holds keys.
    BadToml { line: Option<usize> },
}

impl fmt::Display for KeysError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeysError::Unreadable { path, reason } => write!(f, "could not read {path}: {reason}"),
            KeysError::BadToml { line: Some(line) } => write!(f, "keys.toml is not valid TOML (near line {line}); its contents are not shown because they hold keys"),
            KeysError::BadToml { line: None } => write!(f, "keys.toml is not valid TOML; its contents are not shown because they hold keys"),
        }
    }
}

impl std::error::Error for KeysError {}

#[derive(Deserialize, Default)]
#[serde(default)]
struct FileKeys {
    ship24: FileShip24,
    dhl: FileApiKey,
    fedex: FileCreds,
    ups: FileCreds,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct FileShip24 {
    api_key: Option<String>,
    monthly_shipments: Option<u32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct FileApiKey {
    api_key: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct FileCreds {
    client_id: Option<String>,
    client_secret: Option<String>,
}

/// Where `keys.toml` lives: `SHOP_HUB_DATA_DIR`, else `%APPDATA%\shop-hub`.
pub fn keys_path() -> Option<PathBuf> {
    let dir = match std::env::var_os("SHOP_HUB_DATA_DIR").filter(|v| !v.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("APPDATA")?).join("shop-hub"),
    };
    Some(dir.join("keys.toml"))
}

impl Keys {
    /// Reads `keys.toml` (a missing file is fine) and the environment.
    pub fn load() -> Result<Keys, KeysError> {
        let text = match keys_path() {
            Some(path) => match std::fs::read_to_string(&path) {
                Ok(t) => Some(t),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(KeysError::Unreadable { path: path.display().to_string(), reason: e.kind().to_string() }),
            },
            None => None,
        };
        Keys::from_sources(text.as_deref(), |name| std::env::var(name).ok())
    }

    /// Builds the keys from a `keys.toml` text and an environment lookup; the environment wins
    /// field by field. Client credentials count only when both halves are present.
    pub fn from_sources(toml_text: Option<&str>, env: impl Fn(&str) -> Option<String>) -> Result<Keys, KeysError> {
        let file: FileKeys = match toml_text {
            Some(text) => toml::from_str(text).map_err(|e| KeysError::BadToml { line: e.span().map(|s| text[..s.start.min(text.len())].matches('\n').count() + 1) })?,
            None => FileKeys::default(),
        };
        let pick = |var: &str, from_file: Option<String>| env(var).and_then(Secret::new).or_else(|| from_file.and_then(Secret::new));
        let creds = |id: Option<Secret>, secret: Option<Secret>| match (id, secret) {
            (Some(client_id), Some(client_secret)) => Some(ClientCreds { client_id, client_secret }),
            _ => None,
        };
        Ok(Keys {
            ship24: pick(ENV_SHIP24_KEY, file.ship24.api_key),
            ship24_monthly_shipments: file.ship24.monthly_shipments,
            dhl: pick(ENV_DHL_KEY, file.dhl.api_key),
            fedex: creds(pick(ENV_FEDEX_CLIENT_ID, file.fedex.client_id), pick(ENV_FEDEX_CLIENT_SECRET, file.fedex.client_secret)),
            ups: creds(pick(ENV_UPS_CLIENT_ID, file.ups.client_id), pick(ENV_UPS_CLIENT_SECRET, file.ups.client_secret)),
        })
    }

    /// Which services have keys. Never their values.
    pub fn status(&self) -> Vec<(Service, bool)> {
        vec![(Service::Ship24, self.ship24.is_some()), (Service::Dhl, self.dhl.is_some()), (Service::Fedex, self.fedex.is_some()), (Service::Ups, self.ups.is_some())]
    }

    /// Every secret value (tests check none of them shows up anywhere).
    #[cfg(test)]
    pub(crate) fn secrets(&self) -> Vec<&str> {
        let mut v: Vec<&str> = [&self.ship24, &self.dhl].into_iter().flatten().map(Secret::expose).collect();
        for c in [&self.fedex, &self.ups].into_iter().flatten() {
            v.push(c.client_id.expose());
            v.push(c.client_secret.expose());
        }
        v
    }
}

/// Which services have keys (from `keys.toml` and the environment). A broken `keys.toml` counts
/// as no file; use [`Keys::load`] to show that error.
pub fn keys_status() -> Vec<(Service, bool)> {
    Keys::load().or_else(|_| Keys::from_sources(None, |name| std::env::var(name).ok())).unwrap_or_default().status()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
[ship24]
api_key = "s24-FILE-KEY-0001"
monthly_shipments = 50
[dhl]
api_key = "  "
[fedex]
client_id = "fx-FILE-ID-0002"
client_secret = "fx-FILE-SECRET-0003"
[ups]
client_id = "ups-FILE-ID-0004"
"#;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn reads_the_file_and_skips_blank_or_half_entries() {
        let k = Keys::from_sources(Some(FILE), no_env).unwrap();
        assert_eq!(k.ship24.as_ref().map(Secret::expose), Some("s24-FILE-KEY-0001"));
        assert_eq!(k.ship24_monthly_shipments, Some(50));
        assert!(k.dhl.is_none(), "blank key counts as missing");
        assert!(k.fedex.is_some());
        assert!(k.ups.is_none(), "client id without secret is not configured");
        assert_eq!(k.status(), vec![(Service::Ship24, true), (Service::Dhl, false), (Service::Fedex, true), (Service::Ups, false)]);
    }

    #[test]
    fn environment_wins_field_by_field() {
        let env = |name: &str| match name {
            ENV_SHIP24_KEY => Some("s24-ENV-KEY".to_string()),
            ENV_UPS_CLIENT_SECRET => Some("ups-ENV-SECRET".to_string()),
            ENV_DHL_KEY => Some(String::new()),
            _ => None,
        };
        let k = Keys::from_sources(Some(FILE), env).unwrap();
        assert_eq!(k.ship24.as_ref().map(Secret::expose), Some("s24-ENV-KEY"));
        let ups = k.ups.unwrap();
        assert_eq!((ups.client_id.expose(), ups.client_secret.expose()), ("ups-FILE-ID-0004", "ups-ENV-SECRET"));
        assert!(k.dhl.is_none());
    }

    #[test]
    fn nothing_configured_is_fine() {
        let k = Keys::from_sources(None, no_env).unwrap();
        assert_eq!(k, Keys::default());
        assert!(k.status().iter().all(|(_, on)| !on));
        assert!(Keys::from_sources(Some(""), no_env).unwrap().secrets().is_empty());
    }

    #[test]
    fn bad_toml_error_never_quotes_the_file() {
        let text = "[ship24]\napi_key = \"s24-LEAKY-KEY-9999\"\n[dhl\napi_key = \"dhl-LEAKY-KEY-8888\"\n";
        let err = Keys::from_sources(Some(text), no_env).unwrap_err();
        let shown = format!("{err} {err:?}");
        assert!(!shown.contains("LEAKY"), "{shown}");
        assert!(matches!(err, KeysError::BadToml { line: Some(3) }), "{err:?}");
    }

    #[test]
    fn debug_never_shows_values() {
        let k = Keys::from_sources(Some(FILE), no_env).unwrap();
        let shown = format!("{k:?}");
        for s in k.secrets() {
            assert!(!shown.contains(s), "{shown}");
        }
        assert!(shown.contains("<redacted>"));
        assert_eq!(k.secrets().len(), 3);
    }
}
