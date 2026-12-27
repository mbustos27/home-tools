//! Local settings, kept outside the code so the tool carries nobody's drives or limits.
//! File: <space-hunter home>\config.toml, lines like `limit.C = 70` (used-space limit, percent)
//! and `skip = D:\Some\Folder` (a folder the scan never opens; one line per folder).

use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Config {
    pub limits: BTreeMap<char, u8>,
    /// `kind.X = ssd` or `kind.X = hdd`: for drives Windows cannot classify (USB docks often).
    pub ssd: BTreeMap<char, bool>,
    /// Folders the scan does not open, count or suggest anything about.
    pub skip: Vec<PathBuf>,
}

pub fn path() -> PathBuf {
    crate::filegraph::home().join("config.toml")
}

pub fn load() -> Config {
    std::fs::read_to_string(path()).map(|t| parse(&t)).unwrap_or_default()
}

pub fn parse(text: &str) -> Config {
    let mut c = Config::default();
    for line in text.lines().map(|l| l.split('#').next().unwrap_or("").trim()) {
        let Some((k, v)) = line.split_once('=') else { continue };
        if k.trim().eq_ignore_ascii_case("skip") {
            let v = v.trim().trim_matches('"').trim_matches('\'');
            let v = v.trim_end_matches(['\\', '/']);
            // A whole drive is never skipped: the scan would read nothing.
            if v.len() > 2 && !c.skip.iter().any(|p| p.as_os_str().eq_ignore_ascii_case(v)) {
                c.skip.push(PathBuf::from(v));
            }
            continue;
        }
        if let Some(letter) = k.trim().strip_prefix("kind.") {
            let mut chars = letter.trim().trim_end_matches(':').chars();
            let kind = v.trim().trim_matches('"').to_ascii_lowercase();
            if let (Some(l), None) = (chars.next(), chars.next()) {
                if l.is_ascii_alphabetic() && (kind == "ssd" || kind == "hdd") {
                    c.ssd.insert(l.to_ascii_uppercase(), kind == "ssd");
                }
            }
            continue;
        }
        let Some(letter) = k.trim().strip_prefix("limit.") else { continue };
        let mut chars = letter.trim().trim_end_matches(':').chars();
        if let (Some(l), None, Ok(pct)) = (chars.next(), chars.next(), v.trim().trim_matches('"').parse::<u8>()) {
            if l.is_ascii_alphabetic() && (1..=100).contains(&pct) {
                c.limits.insert(l.to_ascii_uppercase(), pct);
            }
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_in_any_spelling_and_bad_lines_skipped() {
        let c = parse("# mine\nlimit.C = 70\nlimit.f: = \"85\"  # games\nlimit.K = 250\nlimit.XY = 5\nnonsense\n");
        assert_eq!(c.limits.get(&'C'), Some(&70));
        assert_eq!(c.limits.get(&'F'), Some(&85));
        assert_eq!(c.limits.len(), 2);
        assert_eq!(parse(""), Config::default());
        let k = parse("kind.J = ssd\nkind.k: = \"HDD\"\nkind.X = floppy\n");
        assert_eq!(k.ssd.get(&'J'), Some(&true));
        assert_eq!(k.ssd.get(&'K'), Some(&false));
        assert_eq!(k.ssd.len(), 2);
    }

    #[test]
    fn skip_lines_keep_the_folder_and_drop_drives_and_repeats() {
        let c = parse("skip = D:\\Games\\Big\\\nSKIP = \"d:\\games\\big\"\nskip = E:\\\nskip = E:\\Work # mine\nskip =\n");
        assert_eq!(c.skip, vec![PathBuf::from(r"D:\Games\Big"), PathBuf::from(r"E:\Work")]);
    }
}
