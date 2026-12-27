//! Saved searches and kept listings, in one JSON file in the data folder.

use crate::sites::{site_of, Search, Site};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use url::Url;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub name: String,
    pub search: Search,
    /// Unix seconds of the last time its sites were opened.
    pub opened: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub url: String,
    pub site: String,
    pub note: String,
    pub price: f64,
    pub shipping: Option<f64>,
}

impl Kept {
    pub fn total(&self) -> Option<f64> {
        self.shipping.map(|s| s + self.price)
    }
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Data {
    #[serde(default)]
    pub saved: Vec<Saved>,
    #[serde(default)]
    pub kept: Vec<Kept>,
}

/// RESALE_SEARCH_HOME, or .resale-search in the home folder.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("RESALE_SEARCH_HOME").filter(|d| !d.is_empty()) {
        return d.into();
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .unwrap_or_else(|| ".".into());
    PathBuf::from(home).join(".resale-search")
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn config(dir: &Path) -> Result<String, String> {
    match std::fs::read_to_string(dir.join("config.toml")) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("config.toml could not be read: {e}")),
    }
}

pub fn load(dir: &Path) -> Result<Data, String> {
    match std::fs::read_to_string(dir.join("data.json")) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| {
            format!("data.json is damaged and was left as it is: {e}. `resale undo` goes back to the version before the last change.")
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Data::default()),
        Err(e) => Err(format!("data.json could not be read: {e}")),
    }
}

/// Held while a change is read, made and saved, so the window and a command never save over each other.
/// It lets go when dropped, also when the program is ended.
pub fn lock(dir: &Path) -> Result<std::fs::File, String> {
    let p = dir.join("changing.lock");
    let fail = |e: std::io::Error| format!("{} could not be opened: {e}", p.display());
    std::fs::create_dir_all(dir).map_err(fail)?;
    let f = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&p)
        .map_err(fail)?;
    for _ in 0..200 {
        match f.try_lock() {
            Ok(()) => return Ok(f),
            Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(50)),
            Err(std::fs::TryLockError::Error(e)) => return Err(fail(e)),
        }
    }
    Err("resale-search is saving another change and has not finished in 10 seconds. Nothing was changed.".into())
}

/// Writes the whole file to the disk before it takes the old one's place, so a crash or power cut never leaves half a file.
fn write_through(tmp: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::File::create(tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()
}

/// Reads the file, applies one change and writes it back through a temporary file. The version before stays as data.prev.json.
pub fn change<T>(dir: &Path, f: impl FnOnce(&mut Data) -> Result<T, String>) -> Result<T, String> {
    let _held = lock(dir)?;
    let mut d = load(dir)?;
    let before = d.clone();
    let out = f(&mut d)?;
    let text = |d: &Data| serde_json::to_string_pretty(d).map_err(|e| e.to_string());
    // Opening a saved search only notes the time, so undo still takes back the change before it.
    let lists = |d: &Data| {
        let mut d = d.clone();
        d.saved.iter_mut().for_each(|s| s.opened = None);
        d
    };
    if lists(&d) != lists(&before) {
        put(dir, "data.prev.json", &text(&before)?)?;
    }
    if d != before {
        put(dir, "data.json", &text(&d)?)?;
    }
    Ok(out)
}

fn put(dir: &Path, name: &str, text: &str) -> Result<(), String> {
    let tmp = dir.join("data.tmp");
    write_through(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, dir.join(name)))
        .map_err(|e| format!("{name} could not be saved: {e}"))
}

/// Swaps in the version before the last change. A second undo swaps back. A damaged file is set aside instead.
pub fn undo(dir: &Path) -> Result<String, String> {
    let _held = lock(dir)?;
    let old = match std::fs::read_to_string(dir.join("data.prev.json")) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err("There is no earlier version to go back to.".into()),
        Err(e) => return Err(format!("data.prev.json could not be read: {e}")),
    };
    serde_json::from_str::<Data>(&old).map_err(|e| format!("The earlier version is damaged too: {e}"))?;
    if let Ok(now) = load(dir) {
        put(
            dir,
            "data.prev.json",
            &serde_json::to_string_pretty(&now).map_err(|e| e.to_string())?,
        )?;
        put(dir, "data.json", &old)?;
        return Ok("Went back to the version before the last change.".into());
    }
    let aside = dir.join(format!("data.damaged-{}.json", now()));
    std::fs::rename(dir.join("data.json"), &aside).map_err(|e| format!("data.json could not be set aside: {e}"))?;
    put(dir, "data.json", &old)?;
    Ok(format!(
        "Went back to the version before the last change. The damaged file is kept: {}",
        aside.display()
    ))
}

fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

impl Data {
    pub fn find(&self, name: &str) -> Result<&Saved, String> {
        self.saved
            .iter()
            .find(|s| same(&s.name, name))
            .ok_or_else(|| format!("There is no saved search called {name}."))
    }

    /// Saving under a name that exists replaces it.
    pub fn save(&mut self, name: &str, search: Search) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return Err("A saved search needs a name of 1 to 80 characters.".into());
        }
        self.saved.retain(|s| !same(&s.name, name));
        self.saved.push(Saved {
            name: name.into(),
            search,
            opened: None,
        });
        Ok(())
    }

    pub fn forget(&mut self, name: &str) -> Result<(), String> {
        self.find(name)?;
        self.saved.retain(|s| !same(&s.name, name));
        Ok(())
    }

    pub fn mark_opened(&mut self, name: &str) {
        if let Some(s) = self.saved.iter_mut().find(|s| same(&s.name, name)) {
            s.opened = Some(now());
        }
    }

    /// Keeps a listing. The same link again updates it. Cheapest total first; unknown shipping last.
    pub fn keep(&mut self, sites: &[Site], link: &str, price: f64, shipping: Option<f64>, note: &str) -> Result<(), String> {
        let mut u = Url::parse(link.trim()).map_err(|_| "That is not a listing link.".to_string())?;
        if u.scheme() != "https" || u.host_str().is_none() {
            return Err("A listing link starts with https://.".into());
        }
        if [Some(price), shipping]
            .into_iter()
            .flatten()
            .any(|p| !p.is_finite() || !(0.0..=1_000_000.0).contains(&p))
        {
            return Err("A price must be 0 or more.".into());
        }
        u.set_fragment(None);
        let rest: Vec<(String, String)> = u
            .query_pairs()
            .filter(|(k, _)| !k.starts_with("utm_"))
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        if rest.is_empty() {
            u.set_query(None);
        } else {
            u.query_pairs_mut().clear().extend_pairs(rest);
        }
        let url = u.to_string();
        self.kept.retain(|k| k.url != url);
        self.kept.push(Kept {
            site: site_of(sites, &u),
            url,
            note: note.trim().chars().take(200).collect(),
            price,
            shipping,
        });
        self.kept.sort_by(|a, b| {
            let key = |k: &Kept| (k.shipping.is_none(), k.total().unwrap_or(k.price));
            key(a).partial_cmp(&key(b)).unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(())
    }

    pub fn drop_kept(&mut self, url: &str) -> Result<(), String> {
        let n = self.kept.len();
        self.kept.retain(|k| k.url != url);
        if n == self.kept.len() {
            Err("That listing is not in the list.".into())
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::all;

    #[test]
    fn kept_listings_sort_by_total_in_either_order_and_dedupe() {
        let sites = all("").unwrap();
        let add = |d: &mut Data, order: &[usize]| {
            let rows = [
                ("https://www.depop.com/products/a/?utm_source=x#top", 30.0, Some(8.0)),
                ("https://www.grailed.com/listings/1", 35.0, Some(0.0)),
                ("https://poshmark.com/listing/2", 5.0, None),
            ];
            for &i in order {
                d.keep(&sites, rows[i].0, rows[i].1, rows[i].2, "").unwrap();
            }
        };
        let (mut a, mut b) = (Data::default(), Data::default());
        add(&mut a, &[0, 1, 2]);
        add(&mut b, &[2, 1, 0, 0]);
        let names = |d: &Data| d.kept.iter().map(|k| k.site.clone()).collect::<Vec<_>>();
        assert_eq!(names(&a), ["Grailed", "Depop", "Poshmark"], "unknown shipping goes last");
        assert_eq!(names(&a), names(&b));
        assert_eq!(a.kept[1].url, "https://www.depop.com/products/a/");
        assert!(a.keep(&sites, "javascript:alert(1)", 1.0, None, "").is_err());
    }

    #[test]
    fn saving_the_same_name_replaces_it_and_a_damaged_file_is_not_overwritten() {
        let d = std::env::temp_dir().join(format!("resale-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let s = |w: &str| Search {
            words: w.into(),
            ..Default::default()
        };
        change(&d, |x| x.save("Boots", s("one"))).unwrap();
        change(&d, |x| x.save("boots ", s("two"))).unwrap();
        let l = load(&d).unwrap();
        assert_eq!((l.saved.len(), l.saved[0].search.words.as_str()), (1, "two"));
        std::fs::write(d.join("data.json"), "{oops").unwrap();
        assert!(change(&d, |x| x.save("New", s("x"))).is_err());
        assert_eq!(std::fs::read_to_string(d.join("data.json")).unwrap(), "{oops");
        undo(&d).unwrap();
        assert_eq!(
            load(&d).unwrap().saved[0].search.words,
            "one",
            "undo brings back the version before the last change"
        );
        change(&d, |x| x.save("New", s("x"))).unwrap();
        undo(&d).unwrap();
        assert_eq!(load(&d).unwrap().saved.len(), 1);
        change(&d, |x| {
            x.mark_opened("Boots");
            Ok(())
        })
        .unwrap();
        undo(&d).unwrap();
        assert_eq!(load(&d).unwrap().saved.len(), 2, "a second undo swaps back");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn changes_made_at_the_same_moment_are_all_kept() {
        let d = std::env::temp_dir().join(format!("resale-both-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::thread::scope(|t| {
            for a in 0..4 {
                let d = &d;
                t.spawn(move || {
                    for b in 0..25 {
                        change(d, |x| x.save(&format!("{a} {b}"), Search::default())).unwrap();
                    }
                });
            }
        });
        assert_eq!(load(&d).unwrap().saved.len(), 100);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
