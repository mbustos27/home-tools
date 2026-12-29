//! Home Tools' own program, when launch-deck is installed with that package: it knows whether there is a newer version, and updates.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const NO_WINDOW: u32 = 0x0800_0000;

/// The program beside this one. Without the installer's list there is nothing it could update.
pub fn app() -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    beside(me.parent()?)
}

fn beside(dir: &Path) -> Option<PathBuf> {
    let app = dir.join("home-tools-app.exe");
    (app.is_file() && dir.join("installed.json").is_file()).then_some(app)
}

/// The newer version, if there is one. It asks GitHub once a day at most, and not at all when that is turned off.
pub fn newer(app: &Path) -> Option<String> {
    let out = Command::new(app)
        .args(["update", "--check", "--quiet"])
        .stdin(Stdio::null())
        .creation_flags(NO_WINDOW)
        .output()
        .ok()?;
    version(&String::from_utf8_lossy(&out.stdout))
}

fn version(said: &str) -> Option<String> {
    let v = said.trim();
    let ok = v.split('.').count() == 3 && v.split('.').all(|n| n.parse::<u32>().is_ok());
    ok.then(|| v.into())
}

/// Opens its window. `now`: the download starts at once.
pub fn open(app: &Path, now: bool) -> Result<(), String> {
    let mut c = Command::new(app);
    c.arg("update");
    if now {
        c.arg("--now");
    }
    c.spawn().map(|_| ()).map_err(|e| format!("The update did not open: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_installed_package_is_asked() {
        let d = std::env::temp_dir().join(format!("launch-deck-update-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(beside(&d), None);
        std::fs::write(d.join("home-tools-app.exe"), "").unwrap();
        assert_eq!(beside(&d), None);
        std::fs::write(d.join("installed.json"), "").unwrap();
        assert_eq!(beside(&d), Some(d.join("home-tools-app.exe")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn only_a_version_is_shown() {
        assert_eq!(version("0.10.2\r\n"), Some("0.10.2".into()));
        for no in ["", "error: x", "1.2", "1.2.x"] {
            assert_eq!(version(no), None);
        }
    }
}
