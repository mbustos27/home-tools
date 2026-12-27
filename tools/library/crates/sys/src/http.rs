//! The only code in the suite that uses the network. One file at a time, over https, with an honest User-Agent, and a partial file is resumed instead of started over. Nothing here decides what to
//! fetch or records anything: the caller passes an address and a partial-file path, and gets back the finished bytes' SHA-256, or the reason it stopped.
//! `LIBRARY_ALLOW_HTTP` (any value) lifts the https-only rule so tests can talk to a server on this machine; real runs never set it.
use library_core::fetch::{self, Decision};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

const USER_AGENT: &str = concat!("library-rs/", env!("CARGO_PKG_VERSION"), " (personal offline library; one file at a time)");
const CHUNK: usize = 1024 * 1024;
/// With no size announced, the free space is looked at again after every this many bytes.
const RECHECK_EVERY: u64 = 64 * 1024 * 1024;

#[derive(Debug)]
pub enum DownloadError {
    /// The server answered with a status this download cannot use; `retry_after` is its header as written.
    Status {
        code: u16,
        retry_after: Option<String>,
    },
    /// The connection failed or dropped. A partial file stays for the next run to resume.
    Network(String),
    Io(io::Error),
    /// The body ended before the size the server promised; the partial file stays.
    Incomplete {
        have: u64,
        expected: u64,
    },
    /// The caller's check refused to start (not enough free space).
    Refused(String),
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DownloadError::Status { code, retry_after: Some(after) } => write!(f, "the server answered {code} (Retry-After: {after})"),
            DownloadError::Status { code, retry_after: None } => write!(f, "the server answered {code}"),
            DownloadError::Network(why) => write!(f, "network problem: {why}"),
            DownloadError::Io(e) => write!(f, "disk problem: {e}"),
            DownloadError::Incomplete { have, expected } => write!(f, "the connection ended at {have} of {expected} bytes"),
            DownloadError::Refused(why) => f.write_str(why),
        }
    }
}

impl From<io::Error> for DownloadError {
    fn from(e: io::Error) -> Self {
        DownloadError::Io(e)
    }
}

#[derive(Debug)]
pub struct Downloaded {
    /// The size of the finished file.
    pub bytes: u64,
    pub sha256: String,
    /// Bytes that were already on disk and kept (0 for a fresh download).
    pub resumed_from: u64,
}

fn allow_http() -> bool {
    std::env::var_os("LIBRARY_ALLOW_HTTP").is_some()
}

fn agent(allow_http: bool) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).build();
    let config = ureq::Agent::config_builder()
        .https_only(!allow_http)
        .http_status_as_error(false)
        .user_agent(USER_AGENT)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .tls_config(tls)
        .build();
    ureq::Agent::new_with_config(config)
}

fn header(response: &ureq::http::Response<ureq::Body>, name: &str) -> Option<String> {
    response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string)
}

/// What a server uses to say "this is still the same file": a strong ETag, or failing that Last-Modified (a weak ETag cannot be sent back in `If-Range`).
fn validator(response: &ureq::http::Response<ureq::Body>) -> Option<String> {
    header(response, "etag")
        .filter(|t| !t.trim_start().starts_with("W/"))
        .or_else(|| header(response, "last-modified"))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// The file beside a partial download that remembers which file the bytes came from (`x.zim.library-part` -> `x.zim.library-meta`).
pub fn meta_path(part: &Path) -> std::path::PathBuf {
    let name = part.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = name.strip_suffix(library_core::rel::PART).unwrap_or(&name);
    part.with_file_name(format!("{stem}{}", library_core::rel::META))
}

/// Whether a count that grew from `before` to `after` passed a multiple of `every`.
pub fn crossed(before: u64, after: u64, every: u64) -> bool {
    every > 0 && after / every > before / every
}

/// A small text file (a checksum). Larger than a megabyte is refused: a checksum file never is.
pub fn fetch_text(url: &str) -> Result<String, DownloadError> {
    let mut response = agent(allow_http()).get(url).call().map_err(|e| DownloadError::Network(e.to_string()))?;
    let code = response.status().as_u16();
    if code != 200 {
        return Err(DownloadError::Status { code, retry_after: header(&response, "retry-after") });
    }
    let mut text = String::new();
    response.body_mut().as_reader().take(1024 * 1024).read_to_string(&mut text).map_err(|e| DownloadError::Network(e.to_string()))?;
    Ok(text)
}

/// Downloads `url` into `part`, continuing a partial file already there. `check_space` is told how many bytes are still to come, before anything is written, and can refuse; when the server
/// announces no size, `estimate` (the shelf list's figure) stands in, and the space is looked at again as the bytes arrive. `progress` is told (bytes so far, whole size if known) after every chunk.
/// A partial file is continued only if the server is still serving the file the bytes came from: the validator it sent (ETag or Last-Modified) is kept beside the partial file and sent back in
/// `If-Range`; a partial file with no validator on record, or one the server no longer vouches for, is started over, so two editions are never joined into one file.
pub fn download(
    url: &str,
    part: &Path,
    estimate: Option<u64>,
    check_space: &dyn Fn(u64) -> Result<(), String>,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<Downloaded, DownloadError> {
    download_with(url, part, estimate, Settings { recheck_every: RECHECK_EVERY, allow_http: allow_http() }, check_space, progress)
}

/// What `download` takes from the environment, so tests can set it without touching the process.
struct Settings {
    recheck_every: u64,
    allow_http: bool,
}

fn download_with(
    url: &str,
    part: &Path,
    estimate: Option<u64>,
    settings: Settings,
    check_space: &dyn Fn(u64) -> Result<(), String>,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<Downloaded, DownloadError> {
    let agent = agent(settings.allow_http);
    let meta = meta_path(part);
    let mut existing = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    let saved = fs::read_to_string(&meta).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    if existing > 0 && saved.is_none() {
        // nothing says which file these bytes came from
        fs::remove_file(part)?;
        existing = 0;
    }
    let mut retried = false;
    loop {
        let mut request = agent.get(url);
        if existing > 0 {
            request = request.header("Range", format!("bytes={existing}-"));
            if let Some(v) = &saved {
                request = request.header("If-Range", v.clone());
            }
        }
        let mut response = request.call().map_err(|e| DownloadError::Network(e.to_string()))?;
        let code = response.status().as_u16();
        let range = header(&response, "content-range");
        let length = header(&response, "content-length").and_then(|v| v.trim().parse::<u64>().ok());
        let (total, append) = match fetch::resume(existing, code, range.as_deref(), length) {
            Decision::Complete { .. } => {
                let (sha256, bytes) = crate::hash_file(part, |_| {})?;
                return Ok(Downloaded { bytes, sha256, resumed_from: bytes });
            }
            Decision::Retry if !retried => {
                retried = true;
                existing = 0;
                fs::remove_file(part)?;
                let _ = fs::remove_file(&meta);
                continue;
            }
            Decision::Retry => return Err(DownloadError::Status { code, retry_after: None }),
            Decision::Fail(code) => return Err(DownloadError::Status { code, retry_after: header(&response, "retry-after") }),
            Decision::Append { total } => (total, true),
            Decision::Fresh { total } => (total, false),
        };
        let remaining = match total {
            Some(t) if append => t.saturating_sub(existing),
            Some(t) => t,
            None => length.or(estimate.map(|e| if append { e.saturating_sub(existing) } else { e })).unwrap_or(0),
        };
        check_space(remaining).map_err(DownloadError::Refused)?;
        match validator(&response) {
            Some(v) => fs::write(&meta, v)?,
            None => {
                let _ = fs::remove_file(&meta);
            }
        }
        let mut hasher = Sha256::new();
        let resumed_from = if append { existing } else { 0 };
        if append {
            let mut old = File::open(part)?;
            let mut buf = vec![0u8; CHUNK];
            loop {
                let n = old.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
        }
        let mut file = if append { OpenOptions::new().append(true).open(part)? } else { File::create(part)? };
        let mut reader = response.body_mut().as_reader();
        let mut buf = vec![0u8; CHUNK];
        let mut have = resumed_from;
        loop {
            let n = match reader.read(&mut buf) {
                Ok(n) => n,
                Err(e) => {
                    file.flush()?;
                    return Err(DownloadError::Network(e.to_string()));
                }
            };
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            let before = have;
            have += n as u64;
            progress(have, total);
            // no size was announced: keep looking at the free space as the file grows
            if total.is_none() && crossed(before - resumed_from, have - resumed_from, settings.recheck_every) {
                file.flush()?;
                check_space(RECHECK_EVERY).map_err(DownloadError::Refused)?;
            }
        }
        file.flush()?;
        file.sync_all()?;
        if let Some(expected) = total.filter(|t| *t != have) {
            return Err(DownloadError::Incomplete { have, expected });
        }
        return Ok(Downloaded { bytes: have, sha256: format!("{:x}", hasher.finalize()), resumed_from });
    }
}

/// Moves a finished download into place. Refuses to replace anything: if the destination appeared meanwhile, the download stays as the partial file. A hard link either creates the destination or
/// fails because it exists, with no gap between the check and the move (a rename would replace a file that appeared in that gap). A drive without hard links (exFAT) gets the check and the rename.
pub fn finish(part: &Path, dest: &Path) -> io::Result<()> {
    let exists = || io::Error::new(io::ErrorKind::AlreadyExists, format!("{} already exists and was not replaced", dest.display()));
    match fs::hard_link(part, dest) {
        Ok(()) => {
            // the destination now holds the bytes; the partial file's name is only a second name for them
            let _ = fs::remove_file(part);
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(exists()),
        Err(_) => {
            if dest.exists() {
                return Err(exists());
            }
            fs::rename(part, dest)?;
        }
    }
    let _ = fs::remove_file(meta_path(part));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_validator_file_sits_beside_the_partial_file_under_its_own_name() {
        assert_eq!(meta_path(Path::new(r"C:\library\zim\a.zim.library-part")), Path::new(r"C:\library\zim\a.zim.library-meta"));
        assert_eq!(meta_path(Path::new("odd-name")), Path::new("odd-name.library-meta"));
    }

    #[test]
    fn crossed_says_when_a_growing_count_passes_a_multiple() {
        assert!(!crossed(0, 63, 64));
        assert!(crossed(63, 64, 64));
        assert!(crossed(10, 200, 64), "passing several at once counts once");
        assert!(!crossed(64, 100, 64));
        assert!(!crossed(0, 1_000, 0), "an interval of zero never fires");
    }

    /// Serves `body` once on this machine, with no Content-Length (the body ends when the connection closes).
    fn serve_without_length(body: Vec<u8>) -> String {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/f", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                }
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
                let _ = stream.write_all(&body);
            }
        });
        url
    }

    fn settings(recheck_every: u64) -> Settings {
        Settings { recheck_every, allow_http: true }
    }

    #[test]
    fn with_no_length_announced_the_lists_estimate_is_what_the_space_check_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("a.zim.library-part");
        let asked = std::cell::RefCell::new(Vec::new());
        let check = |remaining: u64| {
            asked.borrow_mut().push(remaining);
            Ok(())
        };
        let url = serve_without_length(vec![7u8; 5000]);
        let done = download_with(&url, &part, Some(5000), settings(u64::MAX), &check, &mut |_, _| {}).unwrap();
        assert_eq!(done.bytes, 5000);
        assert_eq!(asked.borrow()[0], 5000, "before a byte is written the check is told what the list expects, not 0");
    }

    #[test]
    fn with_no_length_announced_the_space_is_looked_at_again_as_the_file_grows_and_a_refusal_keeps_what_came() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("a.zim.library-part");
        let calls = std::cell::Cell::new(0);
        // the first call is before the download; the second is the look while it grows, and it says no
        let check = |_: u64| {
            calls.set(calls.get() + 1);
            if calls.get() >= 2 { Err("not enough free space".to_string()) } else { Ok(()) }
        };
        let url = serve_without_length(vec![7u8; 3000]);
        let err = download_with(&url, &part, None, settings(1000), &check, &mut |_, _| {}).unwrap_err();
        assert!(matches!(err, DownloadError::Refused(_)), "{err}");
        assert_eq!(std::fs::metadata(&part).unwrap().len(), 3000, "what arrived stays as the partial file");
    }

    #[test]
    fn finish_moves_the_file_and_the_validator_note_goes_with_it_and_a_destination_that_exists_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("a.zim.library-part");
        let dest = dir.path().join("a.zim");
        std::fs::write(&part, b"new").unwrap();
        std::fs::write(meta_path(&part), b"v1").unwrap();
        finish(&part, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"new");
        assert!(!part.exists() && !meta_path(&part).exists());

        std::fs::write(&part, b"newer").unwrap();
        let err = finish(&part, &dest).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&dest).unwrap(), b"new", "the file that was there is untouched");
        assert_eq!(std::fs::read(&part).unwrap(), b"newer", "and the download stays as the partial file");
    }
}
