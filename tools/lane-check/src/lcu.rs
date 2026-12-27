//! The League client's local API (LCU): find it, talk to it.
//!
//! The lockfile token is read at run time, kept in memory only, and never
//! logged, printed or written anywhere.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// Buffer sizes for every connection this program makes. The HTTP library
/// would otherwise set aside 128 KB each way, twice per encrypted
/// connection, and keep that for as long as the connection is kept: half a
/// megabyte for each of up to three connections to the client. Answers of
/// any length still work; they just pass through in smaller pieces. The
/// input size is also the most a response's headers may take.
pub const INPUT_BUFFER: usize = 16 * 1024;
pub const OUTPUT_BUFFER: usize = 8 * 1024;

/// Port and token from the client's lockfile. No `Debug` on purpose.
pub struct Lock {
    pub port: u16,
    pub token: String,
}

/// Lockfile format: `name:pid:port:password:protocol`.
pub fn parse_lockfile(text: &str) -> Option<Lock> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() != 5 {
        return None;
    }
    let port: u16 = parts[2].parse().ok()?;
    if port == 0 || parts[3].is_empty() {
        return None;
    }
    Some(Lock { port, token: parts[3].to_string() })
}

/// Reads `product_install_full_path` from Riot's product settings file.
pub fn install_dir_from_settings(yaml: &str) -> Option<PathBuf> {
    for line in yaml.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("product_install_full_path:") {
            let value = rest.trim().trim_matches('"').trim_matches('\'');
            if !value.is_empty() {
                return Some(PathBuf::from(value));
            }
        }
    }
    None
}

/// Where the client is installed: the configured folder, else Riot's own record.
pub fn install_dir(configured: Option<&str>) -> Option<PathBuf> {
    if let Some(dir) = configured {
        if !dir.trim().is_empty() {
            return Some(PathBuf::from(dir));
        }
    }
    let program_data = std::env::var_os("ProgramData")?;
    let settings = Path::new(&program_data)
        .join("Riot Games")
        .join("Metadata")
        .join("league_of_legends.live")
        .join("league_of_legends.live.product_settings.yaml");
    install_dir_from_settings(&std::fs::read_to_string(settings).ok()?)
}

/// The lockfile exists only while the client runs.
pub fn find_lock(configured_dir: Option<&str>) -> Option<Lock> {
    let dir = install_dir(configured_dir)?;
    parse_lockfile(&std::fs::read_to_string(dir.join("lockfile")).ok()?)
}

/// What the rest of the tool needs from the client. Tests use a fake.
pub trait Lcu {
    fn get(&self, path: &str) -> Result<(u16, String), String>;
    fn post(&self, path: &str, body: &str) -> Result<(u16, String), String>;
    fn put(&self, path: &str, body: &str) -> Result<(u16, String), String>;
    fn patch(&self, path: &str, body: &str) -> Result<(u16, String), String>;
}

pub struct HttpLcu {
    agent: ureq::Agent,
    base: String,
    auth: String,
}

impl HttpLcu {
    pub fn new(lock: &Lock) -> HttpLcu {
        // The client serves a self-signed certificate on loopback. Checking
        // is off for this agent only, and this agent only ever calls 127.0.0.1.
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .disable_verification(true)
            .build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(Duration::from_secs(6)))
            .http_status_as_error(false)
            .input_buffer_size(INPUT_BUFFER)
            .output_buffer_size(OUTPUT_BUFFER)
            .build()
            .into();
        HttpLcu {
            agent,
            base: format!("https://127.0.0.1:{}", lock.port),
            auth: format!("Basic {}", base64(format!("riot:{}", lock.token).as_bytes())),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }
}

const NO_ANSWER: &str = "the League client did not answer";

fn finish(result: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<(u16, String), String> {
    let mut response = result.map_err(|_| NO_ANSWER.to_string())?;
    let status = response.status().as_u16();
    let body = response.body_mut().read_to_string().map_err(|_| NO_ANSWER.to_string())?;
    Ok((status, body))
}

impl Lcu for HttpLcu {
    fn get(&self, path: &str) -> Result<(u16, String), String> {
        finish(self.agent.get(&self.url(path)).header("Authorization", &self.auth).call())
    }
    fn post(&self, path: &str, body: &str) -> Result<(u16, String), String> {
        finish(
            self.agent
                .post(&self.url(path))
                .header("Authorization", &self.auth)
                .header("Content-Type", "application/json")
                .send(body),
        )
    }
    fn put(&self, path: &str, body: &str) -> Result<(u16, String), String> {
        finish(self.agent.put(&self.url(path)).header("Authorization", &self.auth).header("Content-Type", "application/json").send(body))
    }
    fn patch(&self, path: &str, body: &str) -> Result<(u16, String), String> {
        finish(self.agent.patch(&self.url(path)).header("Authorization", &self.auth).header("Content-Type", "application/json").send(body))
    }
}

pub fn base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { TABLE[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lockfile_parses() {
        let lock = parse_lockfile("LeagueClient:1234:50123:secretToken:https\n").unwrap();
        assert_eq!(lock.port, 50123);
        assert_eq!(lock.token, "secretToken");
    }

    #[test]
    fn bad_lockfiles_are_refused() {
        for text in ["", "LeagueClient:1:notaport:pw:https", "a:b:c", "LeagueClient:1:0:pw:https", "LeagueClient:1:5:pw:https:extra", "LeagueClient:1:5::https"] {
            assert!(parse_lockfile(text).is_none(), "{text:?}");
        }
    }

    #[test]
    fn install_dir_is_read_from_settings() {
        let yaml = "locale_data:\n    default_locale: \"en_US\"\nproduct_install_full_path: \"X:/Games/League of Legends\"\nproduct_install_root: \"X:/Games\"\n";
        assert_eq!(install_dir_from_settings(yaml).unwrap(), PathBuf::from("X:/Games/League of Legends"));
        assert!(install_dir_from_settings("nothing: here\n").is_none());
    }

    #[test]
    fn configured_dir_wins() {
        assert_eq!(install_dir(Some("some/dir")).unwrap(), PathBuf::from("some/dir"));
    }

    #[test]
    fn lock_is_found_in_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        assert!(find_lock(dir.path().to_str()).is_none());
        std::fs::write(dir.path().join("lockfile"), "LeagueClient:9:4000:pw:https").unwrap();
        assert_eq!(find_lock(dir.path().to_str()).unwrap().port, 4000);
    }

    #[test]
    fn base64_matches_known_values() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"riot:abc"), "cmlvdDphYmM=");
    }
}
