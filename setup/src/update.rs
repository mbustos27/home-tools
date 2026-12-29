//! Newer versions. Once a day the list of files in the newest release is read from GitHub: it names the version and the checksum of the
//! installer. Nothing is sent but the request itself. The switch and the last answer are in `updates.json`.
use crate::engine::{self, Places};
use crate::win;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const DAY: u64 = 24 * 3600;
const LIST: &str = "SHA256SUMS.txt";
const SETUP: &str = "home-tools-setup.exe";

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Kept {
    /// The person turned the daily check off.
    pub off: bool,
    /// When it was last asked, in seconds since 1970.
    asked: u64,
    latest: String,
    /// "Not now" in a tool's window: this version is not mentioned there until then.
    later: String,
    until: u64,
    /// The version a window was opened for by itself, once.
    told: String,
}

pub fn kept(p: &Places) -> Kept {
    std::fs::read(&p.updates)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn keep(p: &Places, change: impl FnOnce(&mut Kept)) -> Result<(), String> {
    let mut k = kept(p);
    change(&mut k);
    let wrong = |e: std::io::Error| format!("{}: {e}", p.updates.display());
    std::fs::create_dir_all(p.updates.parent().unwrap_or(Path::new("."))).map_err(wrong)?;
    std::fs::write(&p.updates, serde_json::to_vec(&k).expect("plain data")).map_err(wrong)
}

pub fn turn(p: &Places, on: bool) -> Result<(), String> {
    keep(p, |k| k.off = !on)
}

pub fn not_now(p: &Places, version: &str) -> Result<(), String> {
    let until = now() + 7 * DAY;
    keep(p, |k| (k.later, k.until) = (version.into(), until))
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn number(v: &str) -> Option<Vec<u32>> {
    let n: Option<Vec<u32>> = v.split('.').map(|n| n.parse().ok()).collect();
    n.filter(|n| n.len() == 3)
}

fn newer(a: &str, than: &str) -> bool {
    number(a).is_some_and(|a| number(than).is_some_and(|b| a > b))
}

/// The version and the installer's checksum in a release's list of files.
fn read(list: &str) -> Result<(String, String), String> {
    let files = || {
        list.lines()
            .filter_map(|l| l.split_once(char::is_whitespace))
            .map(|(sum, name)| (sum, name.trim_start().trim_start_matches('*')))
    };
    let version = files().find_map(|(_, n)| {
        n.strip_prefix("home-tools-")?
            .strip_suffix("-windows-x64.zip")
            .filter(|v| number(v).is_some())
    });
    let sum = files().find(|(_, n)| *n == SETUP).map(|(s, _)| s.to_lowercase());
    match (version, sum) {
        (Some(v), Some(s)) if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) => Ok((v.into(), s)),
        _ => Err("GitHub's answer was not a list of Home Tools files.".into()),
    }
}

/// Where the releases are. For tests, a server on this computer.
fn site() -> String {
    std::env::var("HOME_TOOLS_UPDATE_TEST")
        .ok()
        .filter(|u| crate::open::local(u).is_some())
        .unwrap_or_else(|| concat!(env!("CARGO_PKG_REPOSITORY"), "/releases").into())
}

fn list_now() -> Result<String, String> {
    let b = win::download(&format!("{}/latest/download/{LIST}", site()), 1 << 16, |_, _| {})?;
    Ok(String::from_utf8_lossy(&b).into_owned())
}

/// The oldest version among the installed tools.
fn had(p: &Places) -> Result<String, String> {
    let rec = engine::record(&p.dir).ok_or("Home Tools is not installed in this folder.")?;
    Ok(rec.oldest(&rec.choice.tools).unwrap_or(engine::VERSION).to_string())
}

/// The version and checksum to download. For a minute or two after a release, GitHub can still name the one before it.
fn wanted(p: &Places, list: &str) -> Result<(String, String), String> {
    let (version, sum) = read(list)?;
    if !newer(&version, &had(p)?) {
        return Err("GitHub does not offer the new version yet. Try again in a few minutes. Nothing was changed.".into());
    }
    Ok((version, sum))
}

/// The version to update to, if there is one. Asks at most once a day unless `fresh`; after a failure, again in an hour.
fn look(p: &Places, fresh: bool, now: u64, list: impl FnOnce() -> Result<String, String>) -> Result<Option<String>, String> {
    let had = had(p)?;
    let mut k = kept(p);
    if !fresh && k.off {
        return Ok(None);
    }
    // A clock that was set back counts as a day gone by.
    if fresh || now < k.asked || now - k.asked >= DAY {
        let answer = list().and_then(|l| read(&l));
        let asked = if answer.is_ok() { now } else { now.saturating_sub(DAY - 3600) };
        if let Ok((v, _)) = &answer {
            k.latest = v.clone();
        }
        let latest = k.latest.clone();
        keep(p, |k| (k.asked, k.latest) = (asked, latest))?;
        if fresh {
            answer?;
        }
    }
    Ok(newer(&k.latest, &had).then_some(k.latest))
}

/// The daily look. None also when it is turned off or GitHub did not answer.
pub fn daily(p: &Places) -> Option<String> {
    look(p, false, now(), list_now).ok()?
}

/// Asked for by the person: looks now, and says what went wrong.
pub fn ask(p: &Places) -> Result<Option<String>, String> {
    look(p, true, now(), list_now)
}

/// The version a tool's window mentions. Launch Deck does it when it runs.
pub fn for_window(p: &Places) -> Option<String> {
    let v = daily(p)?;
    let k = kept(p);
    let quiet = k.later == v && now() < k.until;
    (!quiet && !engine::deck_runs(&p.dir)).then_some(v)
}

/// For a tool that has its own window: opens ours beside it, once for each version.
pub fn offer(p: &Places) {
    if let Some(v) = for_window(p)
        && kept(p).told != v
        && keep(p, |k| k.told = v).is_ok()
        && let Ok(me) = std::env::current_exe()
    {
        let _ = std::process::Command::new(me).arg("update").spawn();
    }
}

/// Downloads the newest installer and compares it with the release's checksum. `step` hears the bytes so far and in all.
pub fn fetch(p: &Places, step: impl FnMut(u64, u64)) -> Result<PathBuf, String> {
    let (version, sum) = wanted(p, &list_now()?)?;
    let b = win::download(&format!("{}/download/v{version}/{SETUP}", site()), 1 << 29, step)?;
    if win::sha256(&b) != sum {
        return Err("The download is not the file GitHub lists, so it was not opened. Nothing was changed.".into());
    }
    let dir = std::env::temp_dir().join(format!("home-tools-update-{}", std::process::id()));
    let to = dir.join(SETUP);
    let wrong = |e: std::io::Error| format!("{}: {e}", to.display());
    std::fs::create_dir_all(&dir).map_err(wrong)?;
    std::fs::write(&to, b).map_err(wrong)?;
    Ok(to)
}

/// Starts the downloaded installer, which waits for this program to end.
pub fn start(setup: &Path, p: &Places) -> Result<(), String> {
    let mut c = std::process::Command::new(setup);
    c.args(["--update", "--after", &std::process::id().to_string()]);
    match &p.scratch {
        Some(root) => c.arg("--try").arg(root),
        None => c.arg("--dir").arg(&p.dir),
    };
    c.spawn().map(|_| ()).map_err(|e| format!("The new installer did not start: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::Fx;

    fn list(v: &str) -> String {
        format!(
            "{0}  budget-setup.exe\n{1} *home-tools-setup.exe\n{0}  home-tools-{v}-windows-x64.zip\n",
            "a".repeat(64),
            "B".repeat(64)
        )
    }

    #[test]
    fn the_release_list_names_the_version_and_the_checksum() {
        assert_eq!(read(&list("0.10.2")), Ok(("0.10.2".into(), "b".repeat(64))));
        for wrong in [
            "",
            "<html>Not found</html>",
            &list("0.10"),
            &list("x"),
            &list("1.2.3").replace("*home", "*x"),
        ] {
            assert!(read(wrong).is_err(), "{wrong}");
        }
        assert!(newer("0.10.0", "0.9.9") && !newer("0.9.9", "0.9.9") && !newer("0.9.8", "0.9.9") && !newer("", "0.9.9"));
    }

    #[test]
    fn it_asks_once_a_day_and_not_at_all_when_off() {
        let f = Fx::new("daily");
        f.installed();
        let asked = std::cell::Cell::new(0);
        let get = |r: Result<&str, &str>| {
            let r = r.map(list).map_err(String::from);
            || {
                asked.set(asked.get() + 1);
                r
            }
        };
        let t = 1_800_000_000;
        assert_eq!(look(&f.p, false, t, get(Ok("99.0.0"))), Ok(Some("99.0.0".into())));
        assert_eq!(look(&f.p, false, t + DAY - 1, get(Ok("99.0.1"))), Ok(Some("99.0.0".into())));
        assert_eq!(asked.get(), 1);
        assert_eq!(look(&f.p, false, t + DAY, get(Ok("99.0.1"))), Ok(Some("99.0.1".into())));
        assert_eq!(asked.get(), 2);
        // Without an answer the last one stands, and it is asked again an hour later.
        let u = t + 2 * DAY;
        assert_eq!(look(&f.p, false, u, get(Err("offline"))), Ok(Some("99.0.1".into())));
        assert_eq!(look(&f.p, false, u + 3599, get(Ok("99.0.2"))), Ok(Some("99.0.1".into())));
        assert_eq!(look(&f.p, false, u + 3600, get(Ok("99.0.2"))), Ok(Some("99.0.2".into())));
        assert_eq!(asked.get(), 4);
        turn(&f.p, false).unwrap();
        assert_eq!(look(&f.p, false, u + 9 * DAY, get(Ok("99.0.3"))), Ok(None));
        assert_eq!(asked.get(), 4, "off means no request");
        // Asked for by the person it looks, and says why it could not.
        assert_eq!(look(&f.p, true, u, get(Err("offline"))), Err("offline".into()));
        assert_eq!(look(&f.p, true, u, get(Ok(engine::VERSION))), Ok(None));
        assert!(kept(&f.p).off, "looking does not turn it on");
    }

    #[test]
    fn an_update_never_installs_the_version_before() {
        let f = Fx::new("before");
        f.installed();
        assert_eq!(wanted(&f.p, &list("99.0.0")).unwrap().0, "99.0.0");
        for old in ["0.0.1", engine::VERSION] {
            assert!(wanted(&f.p, &list(old)).unwrap_err().contains("yet"), "{old}");
        }
    }

    #[test]
    fn not_now_is_for_one_version() {
        let f = Fx::new("later");
        f.installed();
        look(&f.p, true, now(), || Ok(list("99.0.0"))).unwrap();
        assert_eq!(for_window(&f.p), Some("99.0.0".into()));
        not_now(&f.p, "99.0.0").unwrap();
        assert_eq!((for_window(&f.p), daily(&f.p)), (None, Some("99.0.0".into())));
        look(&f.p, true, now(), || Ok(list("99.0.1"))).unwrap();
        assert_eq!(for_window(&f.p), Some("99.0.1".into()));
    }

    #[test]
    fn a_copy_that_is_not_installed_never_asks() {
        let f = Fx::new("loose");
        assert!(look(&f.p, false, now(), || panic!("asked")).is_err());
    }

    #[test]
    fn checksums() {
        assert_eq!(
            win::sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
