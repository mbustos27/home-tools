//! Where the eBay developer keys come from. The secret is never printed, logged,
//! or written anywhere by this program.

use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct Keys {
    pub client_id: String,
    pub client_secret: String,
    /// Sandbox keys talk to api.sandbox.ebay.com (test data only).
    pub sandbox: bool,
    /// Where they were found, for `ebay status`.
    pub from: String,
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Keys")
            .field("client_id", &mask(&self.client_id))
            .field("client_secret", &"<hidden>")
            .field("sandbox", &self.sandbox)
            .field("from", &self.from)
            .finish()
    }
}

/// The first four characters, the rest hidden.
pub fn mask(s: &str) -> String {
    let head: String = s.chars().take(4).collect();
    format!("{head}…")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeysFile {
    client_id: String,
    client_secret: String,
    #[serde(default)]
    sandbox: bool,
}

/// `<base>/ebay-keys.toml`, shared by both editions (the keys belong to your eBay
/// developer account, not to an edition).
pub fn keys_path(base: &Path) -> PathBuf {
    base.join("ebay-keys.toml")
}

/// Environment first (`EBAY_CLIENT_ID`, `EBAY_CLIENT_SECRET`, optional
/// `EBAY_SANDBOX=1`), then the keys file. `None` when neither is set.
pub fn find(base: &Path) -> Result<Option<Keys>, String> {
    let env = |n: &str| std::env::var(n).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    match (env("EBAY_CLIENT_ID"), env("EBAY_CLIENT_SECRET")) {
        (Some(id), Some(secret)) => {
            let sandbox = env("EBAY_SANDBOX").is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            return Ok(Some(Keys { client_id: id, client_secret: secret, sandbox, from: "environment variables".into() }));
        }
        (Some(_), None) | (None, Some(_)) => {
            return Err("only one of EBAY_CLIENT_ID and EBAY_CLIENT_SECRET is set; set both or neither".into())
        }
        (None, None) => {}
    }
    let path = keys_path(base);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("can't read {}: {e}", path.display())),
    };
    // Never echo the file's content in an error: it holds the secret.
    let f: KeysFile = toml::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|_| format!("{} isn't valid: it needs client_id = \"…\" and client_secret = \"…\" (and optionally sandbox = true)", path.display()))?;
    if f.client_id.trim().is_empty() || f.client_secret.trim().is_empty() {
        return Err(format!("{} has an empty client_id or client_secret", path.display()));
    }
    Ok(Some(Keys {
        client_id: f.client_id.trim().into(),
        client_secret: f.client_secret.trim().into(),
        sandbox: f.sandbox,
        from: path.display().to_string(),
    }))
}

/// Standard base64 with padding (for the Basic auth header).
pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_known_values() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"id:secret"), "aWQ6c2VjcmV0");
    }

    #[test]
    fn debug_never_shows_the_secret() {
        let k = Keys { client_id: "MyAppId-123".into(), client_secret: "PRD-very-secret".into(), sandbox: false, from: "x".into() };
        let d = format!("{k:?}");
        assert!(!d.contains("very-secret") && !d.contains("MyAppId-123"), "{d}");
        assert!(d.contains("MyAp…"));
    }

    // File-based tests only (environment variables are process-wide, so they're left alone here).
    #[test]
    fn keys_file_is_read_and_bad_files_dont_leak_content() {
        if std::env::var_os("EBAY_CLIENT_ID").is_some() || std::env::var_os("EBAY_CLIENT_SECRET").is_some() {
            return; // the environment would win over the file
        }
        let dir = std::env::temp_dir().join(format!("buy-check-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(find(&dir).unwrap().is_none());

        std::fs::write(keys_path(&dir), "client_id = \"abc\"\nclient_secret = \"topsecret\"\nsandbox = true\n").unwrap();
        let k = find(&dir).unwrap().unwrap();
        assert_eq!((k.client_id.as_str(), k.sandbox), ("abc", true));

        std::fs::write(keys_path(&dir), "client_id = \"abc\"\nclient_secrte = \"topsecret\"\n").unwrap();
        let err = find(&dir).unwrap_err();
        assert!(!err.contains("topsecret"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
