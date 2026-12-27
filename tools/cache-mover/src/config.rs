//! Local settings, kept outside the code so the tool carries nobody's drives or limits.
//! File: <home>\config.toml. Lines:
//!   to = D:            where moves go when --to is not given (a drive, or a folder on one)
//!   limit.D = 85       used-space limit for a drive, in percent (same syntax as space-hunter)
//! A drive with no limit here uses space-hunter's `limit.X` line when there is one, so a limit set
//! for both tools lives in one place. Folders space-hunter's `skip` lines name are never listed or moved.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// Used-space limit for drives without a `limit.X` line.
pub const DEFAULT_LIMIT: u8 = 90;

/// Where a drive's limit came from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LimitFrom {
    /// cache-mover's own config.toml.
    Own,
    /// space-hunter's config.toml.
    SpaceHunter,
    Default,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Config {
    pub to: Option<String>,
    pub limits: BTreeMap<char, u8>,
    /// space-hunter's limits, used for drives this file does not name.
    pub shared: BTreeMap<char, u8>,
    /// space-hunter's `skip` folders: never listed, never moved.
    pub skip: Vec<PathBuf>,
}

impl Config {
    pub fn limit(&self, letter: char) -> (u8, LimitFrom) {
        let l = letter.to_ascii_uppercase();
        if let Some(v) = self.limits.get(&l) {
            (*v, LimitFrom::Own)
        } else if let Some(v) = self.shared.get(&l) {
            (*v, LimitFrom::SpaceHunter)
        } else {
            (DEFAULT_LIMIT, LimitFrom::Default)
        }
    }
}

pub fn path() -> PathBuf {
    crate::home().join("config.toml")
}

pub fn load() -> Config {
    let mut c = std::fs::read_to_string(path()).map(|t| parse(&t)).unwrap_or_default();
    let sh = space_hunter::config::load();
    c.shared = sh.limits;
    c.skip = sh.skip;
    c
}

pub fn parse(text: &str) -> Config {
    let to = text.lines().find_map(|l| {
        let l = l.split('#').next().unwrap_or("").trim();
        let (k, v) = l.split_once('=')?;
        let v = v.trim().trim_matches('"').trim();
        (k.trim() == "to" && !v.is_empty()).then(|| v.to_string())
    });
    Config {
        to,
        limits: space_hunter::config::parse(text).limits,
        shared: BTreeMap::new(),
        skip: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destination_and_limits() {
        let c = parse("# mine\nto = \"D:\"\nlimit.D = 85\nlimit.E = 300\n");
        assert_eq!(c.to.as_deref(), Some("D:"));
        assert_eq!(c.limit('d'), (85, LimitFrom::Own));
        assert_eq!(c.limit('E'), (DEFAULT_LIMIT, LimitFrom::Default));
        // space-hunter's limit fills in only where this file names none.
        let mut c = c;
        c.shared.insert('D', 70);
        c.shared.insert('E', 80);
        assert_eq!(c.limit('D'), (85, LimitFrom::Own));
        assert_eq!(c.limit('e'), (80, LimitFrom::SpaceHunter));
        assert_eq!(parse("to =\n"), Config::default());
    }
}
