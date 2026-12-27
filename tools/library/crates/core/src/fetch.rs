//! The rules of `library fetch`, with the network and the disk left to `library_sys`: which items this version will fetch, how a half-finished download resumes, how a checksum file is read.
use crate::shelf::{Item, Method};
use crate::summary::human_bytes;

/// The two checksum kinds a mirror publishes. The manifest always records SHA-256; MD5 is accepted only to check a download against a file that gives nothing else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Algo {
    Sha256,
    Md5,
}

impl Algo {
    pub fn hex_len(self) -> usize {
        match self {
            Algo::Sha256 => 64,
            Algo::Md5 => 32,
        }
    }
}

/// Which checksum a `sum` address holds, from its file extension.
pub fn sum_algo(url: &str) -> Option<Algo> {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_lowercase();
    if path.ends_with(".sha256") || path.ends_with(".sha256sum") {
        Some(Algo::Sha256)
    } else if path.ends_with(".md5") || path.ends_with(".md5sum") {
        Some(Algo::Md5)
    } else {
        None
    }
}

/// The checksum for `filename` out of a checksum file: `<hex>  <name>` lines (a `*` before the name marks binary mode), or one bare hash. `None` when nothing matches or the hash is malformed.
pub fn parse_sum(text: &str, filename: &str, algo: Algo) -> Option<String> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let line = lines.iter().find(|l| l.split_whitespace().skip(1).any(|t| t.trim_start_matches('*') == filename)).or(if lines.len() == 1 {
        lines.first()
    } else {
        None
    })?;
    let hash = line.split_whitespace().next()?.to_lowercase();
    (hash.len() == algo.hex_len() && hash.bytes().all(|c| c.is_ascii_hexdigit())).then_some(hash)
}

/// A `Content-Range` header: the range sent (if any) and the whole size (if the server says it).
pub type Parsed = (Option<(u64, u64)>, Option<u64>);

pub fn parse_content_range(text: &str) -> Option<Parsed> {
    let rest = text.trim().strip_prefix("bytes ")?;
    let (range, total) = rest.split_once('/')?;
    let total = if total.trim() == "*" { None } else { Some(total.trim().parse().ok()?) };
    let range = if range.trim() == "*" {
        None
    } else {
        let (a, b) = range.split_once('-')?;
        Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
    };
    Some((range, total))
}

/// What to do with a server's answer to a request that asked to continue from `existing` bytes (0 when there is no partial file).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// 206 from exactly where the partial file ends: keep it and add the body. `total` is the whole file's size when known.
    Append { total: Option<u64> },
    /// 200: the body is the whole file (a first download, or a server that ignored the range): start the file over.
    Fresh { total: Option<u64> },
    /// 416 and the partial file already is the whole file: nothing to download.
    Complete { total: u64 },
    /// The partial file does not fit what the server has: throw it away and ask again from the start.
    Retry,
    /// Anything else (404, 429, 500, an unfollowed redirect...): the status code.
    Fail(u16),
}

pub fn resume(existing: u64, status: u16, content_range: Option<&str>, content_length: Option<u64>) -> Decision {
    let range = content_range.and_then(parse_content_range);
    match status {
        200 => Decision::Fresh { total: content_length },
        206 if existing > 0 => match range {
            Some((Some((start, _)), total)) if start == existing => Decision::Append { total: total.or(content_length.map(|n| n + existing)) },
            _ => Decision::Retry,
        },
        416 if existing > 0 => match range {
            Some((None, Some(total))) if total == existing => Decision::Complete { total },
            _ => Decision::Retry,
        },
        other => Decision::Fail(other),
    }
}

/// Why this version of `fetch` will not fetch the item, or `None` if it will. `allow_http` is the test hook; real runs are https only.
pub fn refusal(item: &Item, allow_http: bool) -> Option<String> {
    match item.method {
        Method::Manual => Some("needs a look first".into()),
        Method::Rsync => Some("rsync items are not in this version of fetch".into()),
        Method::Mirror => Some("mirror items are not in this version of fetch".into()),
        Method::Download if item.url.starts_with("http://") && !allow_http => Some("this version fetches over https only".into()),
        Method::Download if !item.sum.is_empty() && sum_algo(&item.sum).is_none() => Some("the checksum address does not end in .sha256 or .md5".into()),
        Method::Download => None,
    }
}

/// The file name a checksum file would list for this item.
pub fn file_name(dest: &str) -> &str {
    dest.rsplit('/').next().unwrap_or(dest)
}

/// A warning when the real size is far from the list's estimate (more than a quarter off): a sign the list is stale or the wrong file came down.
pub fn size_note(estimate: Option<u64>, actual: u64) -> Option<String> {
    let estimate = estimate.filter(|e| *e > 0)?;
    (actual.abs_diff(estimate) * 4 > estimate).then(|| format!("the list expected about {} but the file is {}", human_bytes(estimate), human_bytes(actual)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::basis::Basis;

    fn item(method: Method, url: &str, sum: &str) -> Item {
        Item {
            id: "x".into(),
            shelf: "core".into(),
            name: "X".into(),
            method,
            url: url.into(),
            bytes: None,
            basis: Basis::Cc0,
            note: String::new(),
            dest: "zim/x.zim".into(),
            sum: sum.into(),
        }
    }

    #[test]
    fn the_checksum_kind_comes_from_the_extension_and_ignores_a_query() {
        assert_eq!(sum_algo("https://x.org/a.zim.sha256"), Some(Algo::Sha256));
        assert_eq!(sum_algo("https://x.org/a.zim.SHA256SUM"), Some(Algo::Sha256));
        assert_eq!(sum_algo("https://x.org/a.zip.md5?x=1"), Some(Algo::Md5));
        assert_eq!(sum_algo("https://x.org/a.zip.sig"), None);
    }

    const H64: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const H32: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn a_checksum_file_is_read_by_file_name_or_as_a_single_bare_hash() {
        assert_eq!(parse_sum(&format!("{H64}  a.zim\n"), "a.zim", Algo::Sha256).as_deref(), Some(H64));
        assert_eq!(parse_sum(&format!("{H32} *a.zip\n"), "a.zip", Algo::Md5).as_deref(), Some(H32));
        assert_eq!(parse_sum(&format!("{H64}\n"), "anything", Algo::Sha256).as_deref(), Some(H64));
        assert_eq!(parse_sum(&format!("{}  a.zim\n", H64.to_uppercase()), "a.zim", Algo::Sha256).as_deref(), Some(H64));
        let two = format!("{H64}  other.zim\n{}  a.zim\n", "f".repeat(64));
        assert_eq!(parse_sum(&two, "a.zim", Algo::Sha256), Some("f".repeat(64)));
    }

    #[test]
    fn a_checksum_file_that_does_not_name_the_file_or_is_malformed_gives_nothing() {
        let two = format!("{H64}  other.zim\n{H64}  another.zim\n");
        assert_eq!(parse_sum(&two, "a.zim", Algo::Sha256), None);
        assert_eq!(parse_sum("not a hash  a.zim\n", "a.zim", Algo::Sha256), None);
        assert_eq!(parse_sum(&format!("{H32}  a.zim\n"), "a.zim", Algo::Sha256), None);
        assert_eq!(parse_sum("", "a.zim", Algo::Sha256), None);
    }

    #[test]
    fn content_range_headers_parse_in_all_three_shapes() {
        assert_eq!(parse_content_range("bytes 100-199/1000"), Some((Some((100, 199)), Some(1000))));
        assert_eq!(parse_content_range("bytes */1000"), Some((None, Some(1000))));
        assert_eq!(parse_content_range("bytes 0-9/*"), Some((Some((0, 9)), None)));
        for bad in ["", "bytes", "items 0-9/10", "bytes a-b/10", "bytes 0-9"] {
            assert_eq!(parse_content_range(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_first_download_and_a_server_that_ignores_the_range_both_start_over() {
        assert_eq!(resume(0, 200, None, Some(500)), Decision::Fresh { total: Some(500) });
        assert_eq!(resume(100, 200, None, Some(500)), Decision::Fresh { total: Some(500) });
        assert_eq!(resume(0, 200, None, None), Decision::Fresh { total: None });
    }

    #[test]
    fn a_206_from_the_right_place_appends_and_from_the_wrong_place_retries() {
        assert_eq!(resume(100, 206, Some("bytes 100-499/500"), Some(400)), Decision::Append { total: Some(500) });
        assert_eq!(resume(100, 206, Some("bytes 100-499/*"), Some(400)), Decision::Append { total: Some(500) });
        assert_eq!(resume(100, 206, Some("bytes 50-499/500"), Some(450)), Decision::Retry);
        assert_eq!(resume(100, 206, None, Some(400)), Decision::Retry);
    }

    #[test]
    fn a_206_nobody_asked_for_is_a_failure_not_a_loop() {
        assert_eq!(resume(0, 206, Some("bytes 0-9/10"), Some(10)), Decision::Fail(206));
    }

    #[test]
    fn a_416_means_complete_only_when_the_partial_file_is_the_whole_size() {
        assert_eq!(resume(500, 416, Some("bytes */500"), None), Decision::Complete { total: 500 });
        assert_eq!(resume(600, 416, Some("bytes */500"), None), Decision::Retry);
        assert_eq!(resume(100, 416, None, None), Decision::Retry);
        assert_eq!(resume(0, 416, Some("bytes */500"), None), Decision::Fail(416));
    }

    #[test]
    fn other_statuses_fail_with_their_code() {
        for code in [301, 403, 404, 429, 500, 503] {
            assert_eq!(resume(0, code, None, None), Decision::Fail(code));
        }
    }

    #[test]
    fn this_version_fetches_https_downloads_only() {
        assert_eq!(refusal(&item(Method::Download, "https://x.org/a", ""), false), None);
        assert!(refusal(&item(Method::Download, "http://x.org/a", ""), false).unwrap().contains("https only"));
        assert_eq!(refusal(&item(Method::Download, "http://x.org/a", ""), true), None);
        assert!(refusal(&item(Method::Rsync, "rsync://x.org/a", ""), false).is_some());
        assert!(refusal(&item(Method::Mirror, "https://x.org/a", ""), false).is_some());
        assert!(refusal(&item(Method::Manual, "", ""), false).is_some());
        assert!(refusal(&item(Method::Download, "https://x.org/a", "https://x.org/a.sig"), false).unwrap().contains(".sha256"));
        assert_eq!(refusal(&item(Method::Download, "https://x.org/a", "https://x.org/a.md5"), false), None);
    }

    #[test]
    fn the_file_name_is_the_last_part_of_the_destination() {
        assert_eq!(file_name("zim/x.zim"), "x.zim");
        assert_eq!(file_name("x.zim"), "x.zim");
    }

    #[test]
    fn a_size_far_from_the_estimate_is_noted_and_a_close_one_is_not() {
        assert_eq!(size_note(Some(1000), 1200), None);
        assert_eq!(size_note(Some(1000), 800), None);
        assert!(size_note(Some(1000), 1300).unwrap().contains("expected about"));
        assert!(size_note(Some(1000), 700).is_some());
        assert_eq!(size_note(None, 5), None);
        assert_eq!(size_note(Some(0), 5), None);
    }
}
