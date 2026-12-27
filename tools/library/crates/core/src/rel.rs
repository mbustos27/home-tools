//! Manifest paths: relative to the library root, written with `/`, never able to point outside it. A manifest that is copied to another drive letter must still mean the same files.

/// Normalises a path to the manifest's one spelling, or says why it cannot be a manifest path.
pub fn normalize(text: &str) -> Result<String, &'static str> {
    let path = text.replace('\\', "/");
    if path.is_empty() {
        return Err("the path is empty");
    }
    if path.contains('\0') {
        return Err("the path has a NUL character");
    }
    let b = path.as_bytes();
    if path.starts_with('/') || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') {
        return Err("the path is absolute; it must be relative to the library root");
    }
    for part in path.split('/') {
        match part {
            "" => return Err("the path has an empty part (a doubled or trailing slash)"),
            "." | ".." => return Err("the path has a . or .. part"),
            // Windows reads `name:stream` as a hidden stream inside an existing file, and the others cannot be in a name at all
            p if p.contains([':', '*', '?', '"', '<', '>', '|']) => return Err("the path has a character Windows does not allow in a name (: * ? \" < > |)"),
            _ => {}
        }
    }
    Ok(path)
}

/// Suffixes of the files this tool makes while it works. They are never content: `verify` does not report them as unlisted, and `add` never records them.
/// A finished-but-failed-the-checksum download ends in `.library-bad` and is deliberately not on this list, so `verify` keeps pointing at it.
pub const PART: &str = ".library-part";
pub const BAD: &str = ".library-bad";
pub const TMP: &str = ".library-tmp";
pub const LOCK: &str = ".library-lock";
/// Beside a partial download: which file its bytes came from (the server's ETag or Last-Modified), so a resume can be refused when the file has changed.
pub const META: &str = ".library-meta";

pub fn is_own_artifact(path: &str) -> bool {
    let lower = path.to_lowercase();
    [PART, TMP, LOCK, META].iter().any(|suffix| lower.ends_with(suffix))
}

/// Case-folded key: Windows treats `Books/A.epub` and `books/a.epub` as one file, so the manifest must too.
pub fn key(path: &str) -> String {
    path.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backslashes_become_slashes() {
        assert_eq!(normalize(r"Books\Verne\island.epub").unwrap(), "Books/Verne/island.epub");
    }

    #[test]
    fn paths_that_could_escape_the_root_are_refused() {
        for bad in ["", "/etc/x", r"C:\x", "c:x", "../x", "a/../x", "./x", "a//b", "a/b/", "a\0b"] {
            assert!(normalize(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn characters_windows_reads_as_streams_or_forbids_in_names_are_refused() {
        for bad in ["held.zim:x", "a/b:c.zim", "a*b", "a?b", "a\"b", "a<b", "a>b", "a|b", "zim/held.zim:stream:$DATA"] {
            assert!(normalize(bad).is_err(), "{bad:?}");
        }
        assert_eq!(normalize("zim/wikipedia_en_all_nopic_2026-06.zim").unwrap(), "zim/wikipedia_en_all_nopic_2026-06.zim");
    }

    #[test]
    fn a_partial_downloads_validator_note_is_one_of_the_tools_working_files() {
        assert!(is_own_artifact("zim/a.zim.library-meta"));
        assert!(is_own_artifact("zim/A.ZIM.LIBRARY-META"));
    }

    #[test]
    fn the_tools_working_files_are_recognised_but_a_bad_download_is_not() {
        assert!(is_own_artifact("zim/a.zim.library-part"));
        assert!(is_own_artifact("manifest.csv.library-tmp"));
        assert!(is_own_artifact("Manifest.csv.LIBRARY-LOCK"));
        assert!(!is_own_artifact("zim/a.zim.library-bad"));
        assert!(!is_own_artifact("zim/a.zim"));
    }

    #[test]
    fn keys_ignore_case() {
        assert_eq!(key("Books/A.epub"), key("books/a.EPUB"));
    }
}
