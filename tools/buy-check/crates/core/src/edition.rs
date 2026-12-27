use std::path::PathBuf;

/// Which program is running. Each edition keeps its own setup, ledger and reports,
/// and the two never read each other's files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edition {
    Personal,
    Business,
}

impl Edition {
    pub fn slug(self) -> &'static str {
        match self {
            Edition::Personal => "personal",
            Edition::Business => "business",
        }
    }

    pub fn program(self) -> &'static str {
        match self {
            Edition::Personal => "buy-personal",
            Edition::Business => "buy-business",
        }
    }

    /// `BUY_CHECK_HOME` overrides the base folder (tests use it). Otherwise
    /// `%APPDATA%\buy-check` on Windows, `$XDG_DATA_HOME/buy-check` or
    /// `~/.local/share/buy-check` elsewhere. The edition's folder sits under it.
    pub fn data_dir(self) -> Result<PathBuf, String> {
        Ok(self.dir_in(&base_dir()?))
    }

    fn dir_in(self, base: &std::path::Path) -> PathBuf {
        base.join(self.slug())
    }
}

/// The folder both editions sit under. Shared settings (such as the eBay keys file)
/// live here; each edition's own data lives in its subfolder.
pub fn base_dir() -> Result<PathBuf, String> {
    if let Some(home) = env_path("BUY_CHECK_HOME") {
        return Ok(home);
    }
    if cfg!(windows) {
        if let Some(appdata) = env_path("APPDATA") {
            return Ok(appdata.join("buy-check"));
        }
    }
    if let Some(xdg) = env_path("XDG_DATA_HOME") {
        return Ok(xdg.join("buy-check"));
    }
    if let Some(home) = env_path("HOME").or_else(|| env_path("USERPROFILE")) {
        return Ok(home.join(".local").join("share").join("buy-check"));
    }
    Err("can't find a data folder: set BUY_CHECK_HOME".into())
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editions_never_share_a_folder() {
        let base = std::path::Path::new("base");
        let (p, b) = (Edition::Personal.dir_in(base), Edition::Business.dir_in(base));
        assert_ne!(p, b);
        assert!(!p.starts_with(&b) && !b.starts_with(&p));
    }
}
