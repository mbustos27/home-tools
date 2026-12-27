//! La Biblioteca: the offline library. Reads the library suite's own files,
//! read-only: `manifest.csv` (what is on the drive) and the suite's `starter.csv` (friendly
//! names). Its drive may be locked or unplugged, so the last good listing is copied to
//! `%APPDATA%\museum-wing\library.csv`; without it the shelves still show, and reading
//! waits until it can be read.

use library_core::{manifest, shelf};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Book {
    pub name: String,
    /// Path inside the library, `/`-separated (from the manifest).
    pub rel: String,
    pub bytes: u64,
    pub source: String,
    /// Rights basis, as a sentence ("CC BY-SA", "Public domain (US)").
    pub rights: String,
    pub note: String,
    pub shelf: String,
}

impl Book {
    pub fn is_zim(&self) -> bool {
        self.rel.to_ascii_lowercase().ends_with(".zim")
    }

    /// Two or three letters for a small cover: WP, WT, WS, SE-style codes from the file
    /// name, because many books share their first words ("Wikipedia English",
    /// "Wiktionary English").
    pub fn short(&self) -> String {
        let file = self.rel.rsplit('/').next().unwrap_or(&self.rel).to_ascii_lowercase();
        let first = file.split('_').next().unwrap_or(&file);
        let two = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric()).take(2).collect::<String>().to_ascii_uppercase();
        let code = match first {
            "wikipedia" if file.contains("en-simple") => "SW".to_string(),
            "wikipedia" if file.contains("_top_") => "WP+".to_string(),
            "wikipedia" => "WP".to_string(),
            "wiktionary" => "WT".to_string(),
            "wikisource" => "WS".to_string(),
            "wikibooks" => "WB".to_string(),
            "wikiversity" => "WV".to_string(),
            "wikivoyage" => "WY".to_string(),
            "wikiquote" => "WQ".to_string(),
            f if f.starts_with("zimgit-") => two(&f["zimgit-".len()..]),
            f if f.contains("stackexchange") => two(f),
            f => two(f),
        };
        if code.is_empty() { "?".into() } else { code }
    }

    pub fn file(&self, root: &Path) -> PathBuf {
        root.join(self.rel.replace('/', "\\"))
    }

    /// The edition in the file name, e.g. "2026-06".
    pub fn edition(&self) -> Option<String> {
        let stem = self.rel.rsplit('/').next()?.trim_end_matches(".zim").trim_end_matches(".zip");
        let tail = stem.rsplit('_').next()?;
        (tail.len() == 7 && tail.as_bytes()[4] == b'-' && tail[..4].bytes().all(|b| b.is_ascii_digit())).then(|| tail.to_string())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Access {
    /// The drive is readable; books can be opened.
    Open,
    /// Showing the saved listing; the library folder cannot be read.
    Locked,
    /// Never seen the library: nothing to show yet.
    Unknown,
}

#[derive(Clone, Debug)]
pub struct Library {
    pub root: PathBuf,
    pub access: Access,
    pub books: Vec<Book>,
}

/// Human size: 49.1 GB, 812 MB.
pub fn human_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.0} MB", b / 1e6)
    } else {
        format!("{:.0} KB", (b / 1e3).max(1.0))
    }
}

/// Friendly names from the shelves file, keyed by destination path.
fn names_from_shelves(text: &str) -> BTreeMap<String, (String, String)> {
    let mut out = BTreeMap::new();
    if let Ok(s) = shelf::parse(text) {
        for item in s.items {
            if !item.dest.is_empty() {
                out.insert(item.dest.to_ascii_lowercase(), (item.name, item.shelf));
            }
        }
    }
    out
}

/// A readable name from a file name when the shelves file has none.
pub fn name_from_file(rel: &str) -> String {
    let file = rel.rsplit('/').next().unwrap_or(rel);
    let stem = file.trim_end_matches(".zim").trim_end_matches(".zip");
    let parts: Vec<&str> = stem.split('_').collect();
    // kiwix names: <project>_<lang>_<selection>[_<flavour>]_<date>
    let project = parts.first().copied().unwrap_or(stem);
    let project = project.trim_end_matches(".com").trim_end_matches(".org").replace(['.', '-'], " ");
    let mut words: Vec<String> = project
        .split_whitespace()
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect();
    if parts.contains(&"top") {
        words.push("(top articles)".into());
    }
    if parts.contains(&"en-simple") {
        words.insert(0, "Simple".into());
    }
    words.join(" ")
}

/// Builds the book list from manifest text and (optional) shelves text.
pub fn books_from(manifest_text: &str, shelves_text: Option<&str>) -> Result<Vec<Book>, String> {
    let m = manifest::parse(manifest_text).map_err(|p| format!("manifest problem on line {}: {}", p[0].line, p[0].why))?;
    let names = shelves_text.map(names_from_shelves).unwrap_or_default();
    let mut books: Vec<Book> = m
        .entries
        .into_iter()
        .map(|e| {
            let (name, shelf) = names.get(&e.path.to_ascii_lowercase()).cloned().unwrap_or_else(|| (name_from_file(&e.path), String::new()));
            Book {
                name: crate::catalog::fold_ascii(&name),
                rel: e.path,
                bytes: e.bytes,
                source: e.source,
                rights: e.basis.label().to_string(),
                note: crate::catalog::fold_ascii(&e.note),
                shelf,
            }
        })
        .collect();
    // Readable books first, biggest (most useful) first, then the rest.
    books.sort_by(|a, b| b.is_zim().cmp(&a.is_zim()).then(b.bytes.cmp(&a.bytes)));
    Ok(books)
}

/// The saved copy: the manifest text as last read, so the same parser reads it back.
pub fn cache_path() -> PathBuf {
    crate::plaques::cache_path().with_file_name("library.csv")
}

/// Reads the library at `root`, falling back to the saved listing. Never writes to `root`.
pub fn load(root: &Path, shelves_file: Option<&Path>, cache: &Path) -> Library {
    let shelves_text = shelves_file.and_then(|p| fs::read_to_string(p).ok());
    if let Ok(text) = fs::read_to_string(root.join("manifest.csv"))
        && let Ok(books) = books_from(&text, shelves_text.as_deref()) {
            if let Some(dir) = cache.parent() {
                let _ = fs::create_dir_all(dir);
            }
            let _ = fs::write(cache, &text);
            return Library { root: root.to_path_buf(), access: Access::Open, books };
        }
    match fs::read_to_string(cache).ok().and_then(|t| books_from(&t, shelves_text.as_deref()).ok()) {
        Some(books) => Library { root: root.to_path_buf(), access: Access::Locked, books },
        None => Library { root: root.to_path_buf(), access: Access::Unknown, books: Vec::new() },
    }
}

/// The biggest English Wikipedia in the library, for "Read about it".
pub fn wikipedia(lib: &Library) -> Option<PathBuf> {
    if lib.access != Access::Open {
        return None;
    }
    lib.books
        .iter()
        .filter(|b| b.is_zim() && b.rel.to_ascii_lowercase().contains("wikipedia_en_"))
        .max_by_key(|b| b.bytes)
        .map(|b| b.file(&lib.root))
        .filter(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "fcd01ed2b93e9a68632c7863c83b9f66bf64406a66357be1df7b8b75596f3e45";

    fn manifest() -> String {
        format!(
            "path,sha256,bytes,source,basis,note,checked,added\n\
             tools/kiwix-tools_win-x86_64-3.8.1.zip,{SHA},18301924,https://x/k.zip,software,\"GPL, v3\",2026-10-30,2026-10-30\n\
             zim/wikipedia_en_all_nopic_2026-06.zim,{SHA},52690706555,https://x/w.zim,cc-by-sa,text only,2026-10-30,2026-10-30\n\
             zim/zimgit-water_en_2024-08.zim,{SHA},20924451,https://x/z.zim,unknown,,2026-10-30,2026-10-30\n"
        )
    }

    #[test]
    fn reads_the_manifest_with_zims_first() {
        let books = books_from(&manifest(), None).unwrap();
        assert_eq!(books.len(), 3);
        assert!(books[0].rel.contains("wikipedia"), "biggest readable book first");
        assert!(!books[2].is_zim(), "the tools zip goes last");
        assert_eq!(books[0].edition().as_deref(), Some("2026-06"));
        assert_eq!(books[0].name, "Wikipedia");
    }

    #[test]
    fn shelf_names_win_over_file_names() {
        let shelves = "id,shelf,name,method,url,bytes,basis,note,dest,sum\nw,core,\"Wikipedia English (all, no pictures)\",download,https://x/w.zim,1,cc-by-sa,n,zim/wikipedia_en_all_nopic_2026-06.zim,\n";
        let books = books_from(&manifest(), Some(shelves)).unwrap();
        assert_eq!(books[0].name, "Wikipedia English (all, no pictures)");
        assert_eq!(books[0].shelf, "core");
    }

    #[test]
    fn a_bad_manifest_is_refused_whole() {
        assert!(books_from("path,nope\nx", None).is_err());
        assert_eq!(books_from("", None).unwrap(), Vec::<Book>::new());
    }

    #[test]
    fn names_from_kiwix_file_names() {
        assert_eq!(name_from_file("zim/wikipedia_en_top_nopic_2026-09.zim"), "Wikipedia (top articles)");
        assert_eq!(name_from_file("zim/boardgames.stackexchange.com_en_all_2026-10.zim"), "Boardgames Stackexchange");
        assert_eq!(name_from_file("zim/wikipedia_en-simple_all_nopic_2026-09.zim"), "Simple Wikipedia");
    }

    #[test]
    fn locked_drive_falls_back_to_the_saved_listing() {
        let tmp = std::env::temp_dir().join(format!("museum-lib-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let root = tmp.join("K");
        fs::create_dir_all(root.join("zim")).unwrap();
        fs::write(root.join("manifest.csv"), manifest()).unwrap();
        fs::write(root.join("zim").join("wikipedia_en_all_nopic_2026-06.zim"), b"zim").unwrap();
        let cache = tmp.join("app").join("library.csv");
        let open = load(&root, None, &cache);
        assert_eq!(open.access, Access::Open);
        assert!(wikipedia(&open).is_some(), "readable while open");
        // Same files, but the access says locked: no reading even though the file is there.
        let pretend_locked = Library { access: Access::Locked, ..open.clone() };
        assert_eq!(wikipedia(&pretend_locked), None, "the access check itself refuses");
        assert!(cache.is_file(), "listing saved for later");
        fs::remove_dir_all(&root).unwrap();
        let locked = load(&root, None, &cache);
        assert_eq!(locked.access, Access::Locked);
        assert_eq!(locked.books.len(), 3);
        assert_eq!(wikipedia(&locked), None, "no reading while locked");
        let unknown = load(&root, None, &tmp.join("none.csv"));
        assert_eq!(unknown.access, Access::Unknown);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn short_codes_keep_look_alikes_apart() {
        let b = |rel: &str| Book { name: String::new(), rel: rel.into(), bytes: 0, source: String::new(), rights: String::new(), note: String::new(), shelf: String::new() };
        assert_eq!(b("zim/wikipedia_en_all_nopic_2026-06.zim").short(), "WP");
        assert_eq!(b("zim/wiktionary_en_all_nopic_2026-08.zim").short(), "WT");
        assert_eq!(b("zim/wikipedia_en-simple_all_nopic_2026-09.zim").short(), "SW");
        assert_eq!(b("zim/wikipedia_en_top_nopic_2026-09.zim").short(), "WP+");
        assert_eq!(b("zim/zimgit-water_en_2024-08.zim").short(), "WA");
        assert_eq!(b("zim/law.stackexchange.com_en_all_2026-10.zim").short(), "LA");
        assert_eq!(b("tools/kiwix-tools_win-x86_64-3.8.1.zip").short(), "KI");
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(52_690_706_555), "52.7 GB");
        assert_eq!(human_size(20_924_451), "21 MB");
        assert_eq!(human_size(10), "1 KB");
    }
}
