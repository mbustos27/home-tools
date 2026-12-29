//! The rows: tools from the settings, folders, games from Steam and Epic, installed apps.

use crate::config::{Config, expand};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Tool,
    Game,
    App,
    Folder,
    Command,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Tool => "Tool",
            Kind::Game => "Game",
            Kind::App => "App",
            Kind::Folder => "Folder",
            Kind::Command => "launch-deck",
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Target {
    /// Position in the settings' tool list.
    Tool(usize),
    /// Anything Windows can open: a path, a page, steam://…, shell:AppsFolder\….
    Open(String),
    CloseAll,
    /// Turns starting with Windows on or off.
    Startup,
    /// The window of the package this program came in, which looks for a newer version.
    Updates,
    Reload,
    Settings,
    Quit,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    pub about: String,
    pub words: String,
    pub target: Target,
    /// The folder Ctrl+Enter opens.
    pub folder: Option<PathBuf>,
    /// A small picture as a data: address.
    pub icon: Option<String>,
    /// A tool whose program is not on the disk.
    pub missing: bool,
}

impl Item {
    pub fn new(kind: Kind, name: &str, about: &str, words: &str, target: Target) -> Item {
        let id = format!("{}:{}", kind.label().to_lowercase(), name.to_lowercase());
        Item {
            id,
            kind,
            name: name.into(),
            about: about.into(),
            words: words.into(),
            target,
            folder: None,
            icon: None,
            missing: false,
        }
    }
}

pub fn tools(cfg: &Config) -> Vec<Item> {
    cfg.tool
        .iter()
        .enumerate()
        .filter(|(_, t)| !t.run.is_empty())
        .map(|(i, t)| {
            let mut it = Item::new(Kind::Tool, &t.name, &t.about, &t.words, Target::Tool(i));
            it.folder = (!t.dir.is_empty()).then(|| t.folder());
            it.missing = t.missing();
            it
        })
        .collect()
}

pub fn commands() -> Vec<Item> {
    [
        ("Close all tools", "Closes every tool that runs", Target::CloseAll),
        (
            "Reload settings",
            "Reads config.toml and looks for apps and games again",
            Target::Reload,
        ),
        ("Open settings file", "config.toml", Target::Settings),
        (
            "Start with Windows",
            "Starts launch-deck at sign-in, so its shortcut always works",
            Target::Startup,
        ),
        (
            "Update Home Tools",
            "Looks for a new version, and turns the daily look on or off",
            Target::Updates,
        ),
        ("Quit launch-deck", "Closes it until it is started again", Target::Quit),
    ]
    .into_iter()
    // Only with the package it belongs to.
    .filter(|(_, _, t)| *t != Target::Updates || crate::update::app().is_some())
    .map(|(n, a, t)| {
        let words = if t == Target::Startup {
            "launch-deck startup autostart boot login"
        } else if t == Target::Updates {
            "launch-deck version upgrade check"
        } else {
            "launch-deck"
        };
        Item::new(Kind::Command, n, a, words, t)
    })
    .collect()
}

pub fn folders(cfg: &Config) -> Vec<Item> {
    let mut out = vec![];
    for root in &cfg.folders_in {
        let Ok(rd) = std::fs::read_dir(expand(root)) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if !name.starts_with('.') && e.path().is_dir() {
                let mut it = Item::new(
                    Kind::Folder,
                    &name,
                    &e.path().to_string_lossy(),
                    "",
                    Target::Open(e.path().to_string_lossy().into()),
                );
                it.folder = Some(e.path());
                out.push(it);
            }
        }
    }
    out.sort_by_key(|i| i.name.to_lowercase());
    out
}

/// The value of `"key"  "value"` in Steam's files.
fn vdf<'a>(text: &'a str, key: &str) -> Vec<&'a str> {
    let key = format!("\"{key}\"");
    text.lines()
        .filter_map(|l| l.trim().strip_prefix(key.as_str()))
        .filter_map(|r| r.trim().strip_prefix('"')?.strip_suffix('"'))
        .collect()
}

fn jpeg(p: &Path) -> Option<String> {
    use base64::Engine;
    let b = std::fs::read(p).ok()?;
    Some(format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(b)
    ))
}

/// Steam keeps a game's small icon as `librarycache\<id>\<40 hex digits>.jpg`.
fn steam_icon(steam: &Path, id: &str) -> Option<String> {
    let rd = std::fs::read_dir(steam.join("appcache/librarycache").join(id)).ok()?;
    rd.flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "jpg") && p.file_stem().is_some_and(|s| s.len() == 40))
        .and_then(|p| jpeg(&p))
}

pub fn steam_games(steam: &Path) -> Vec<Item> {
    let list = std::fs::read_to_string(steam.join("steamapps/libraryfolders.vdf")).unwrap_or_default();
    let mut out = vec![];
    let mut seen = HashSet::new();
    for lib in vdf(&list, "path") {
        let Ok(rd) = std::fs::read_dir(Path::new(&lib.replace("\\\\", "\\")).join("steamapps")) else {
            continue;
        };
        for p in rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "acf")) {
            let text = std::fs::read_to_string(&p).unwrap_or_default();
            let (Some(id), Some(name)) = (vdf(&text, "appid").first().copied(), vdf(&text, "name").first().copied()) else {
                continue;
            };
            let helper = name.starts_with("Steamworks") || name.starts_with("Proton ") || name.starts_with("Steam Linux");
            if !helper && seen.insert(id.to_string()) {
                let mut it = Item::new(
                    Kind::Game,
                    name,
                    "Steam",
                    "steam game",
                    Target::Open(format!("steam://rungameid/{id}")),
                );
                it.icon = steam_icon(steam, id);
                out.push(it);
            }
        }
    }
    out
}

pub fn epic_games(manifests: &Path) -> Vec<Item> {
    let Ok(rd) = std::fs::read_dir(manifests) else { return vec![] };
    rd.flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "item"))
        .filter_map(|e| serde_json::from_slice::<serde_json::Value>(&std::fs::read(e.path()).ok()?).ok())
        .filter_map(|v| {
            let (name, app) = (v["DisplayName"].as_str()?, v["AppName"].as_str()?);
            if v["MainGameAppName"].as_str().is_some_and(|m| !m.is_empty() && m != app) {
                return None; // an add-on
            }
            let url = format!("com.epicgames.launcher://apps/{app}?action=launch&silent=true");
            Some(Item::new(Kind::Game, name, "Epic Games", "epic game", Target::Open(url)))
        })
        .collect()
}

/// Start menu entries that are not programs someone opens: uninstallers, manuals, web links.
pub fn is_clutter(name: &str, id: &str) -> bool {
    let n = name.to_lowercase();
    let i = id.to_lowercase();
    const WORDS: [&str; 14] = [
        "uninstall",
        "release notes",
        "documentation",
        "website",
        "web site",
        "readme",
        "manual",
        "faqs",
        "changelog",
        "sample desktop",
        "sample uwp",
        "user guide",
        "license",
        "module docs",
    ];
    WORDS.iter().any(|w| n.contains(w))
        || n.ends_with(" help")
        || i.starts_with("http")
        || [".html", ".htm", ".txt", ".pdf", ".chm", ".url"].iter().any(|x| i.ends_with(x))
}

/// "Big Walk.exe - Shortcut.lnk" is "Big Walk". None: not a shortcut.
pub fn shortcut_name(file: &str) -> Option<&str> {
    let (stem, ext) = file.rsplit_once('.')?;
    if !["lnk", "url", "appref-ms"].contains(&ext.to_lowercase().as_str()) {
        return None;
    }
    let stem = stem.strip_suffix(" - Shortcut").unwrap_or(stem);
    Some(stem.strip_suffix(".exe").unwrap_or(stem).trim())
}

/// Everything in one list. An app that is also a tool or a store game is listed once, with the app's sharper picture.
pub fn merge(cfg: &Config, mut games: Vec<Item>, apps: Vec<Item>) -> Vec<Item> {
    let key = |s: &str| s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let hidden = |i: &Item| {
        cfg.hide
            .iter()
            .any(|h| !h.trim().is_empty() && i.name.to_lowercase().contains(&h.to_lowercase()))
    };
    let mut out = tools(cfg);
    let mut seen: HashSet<String> = out.iter().map(|i| key(&i.name)).collect();
    games.retain(|i| !hidden(i) && seen.insert(key(&i.name)));
    let mut rest = vec![];
    for a in apps {
        if hidden(&a) {
            continue;
        }
        if let Some(g) = games.iter_mut().find(|g| key(&g.name) == key(&a.name)) {
            g.icon = a.icon.or(g.icon.take());
        } else if seen.insert(key(&a.name)) {
            rest.push(a);
        }
    }
    out.append(&mut games);
    out.append(&mut rest);
    out.extend(folders(cfg));
    out.extend(commands());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_library_is_read_without_helpers() {
        let d = std::env::temp_dir().join(format!("launch-deck-steam-{}", std::process::id()));
        let apps = d.join("steamapps");
        std::fs::create_dir_all(&apps).unwrap();
        let path = d.to_string_lossy().replace('\\', "\\\\");
        std::fs::write(
            apps.join("libraryfolders.vdf"),
            format!("\"0\"\n{{\n\t\"path\"\t\t\"{path}\"\n}}\n\"1\"\n{{\n\t\"path\"\t\t\"Q:\\\\gone\"\n}}"),
        )
        .unwrap();
        for (id, n) in [("10", "Some Game"), ("228980", "Steamworks Common Redistributables")] {
            std::fs::write(
                apps.join(format!("appmanifest_{id}.acf")),
                format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n\t\"name\"\t\t\"{n}\"\n}}"),
            )
            .unwrap();
        }
        let g = steam_games(&d);
        assert_eq!(g.len(), 1);
        assert_eq!(
            (g[0].name.as_str(), &g[0].target),
            ("Some Game", &Target::Open("steam://rungameid/10".into()))
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn one_row_per_program() {
        let game = Item::new(Kind::Game, "Halo™", "Steam", "", Target::Open("steam://rungameid/1".into()));
        let mut app = Item::new(Kind::App, "Halo", "", "", Target::Open("shell:x".into()));
        app.icon = Some("sharp".into());
        let hidden = Item::new(Kind::App, "Error Reporter", "", "", Target::Open("shell:y".into()));
        let cfg = Config {
            hide: vec!["error".into()],
            ..Config::default()
        };
        let all = merge(&cfg, vec![game], vec![app, hidden]);
        let rows: Vec<_> = all.iter().filter(|i| i.kind != Kind::Command).collect();
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].kind, rows[0].icon.as_deref()), (Kind::Game, Some("sharp")));
    }

    #[test]
    fn shortcut_names() {
        assert_eq!(shortcut_name("Big Walk.exe - Shortcut.lnk"), Some("Big Walk"));
        assert_eq!(shortcut_name("Dota 2.url"), Some("Dota 2"));
        assert_eq!(shortcut_name("notes.md"), None);
        assert_eq!(shortcut_name("desktop"), None);
    }

    #[test]
    fn clutter() {
        assert!(is_clutter("Uninstall Thing", "x"));
        assert!(is_clutter("7-Zip Help", "x"));
        assert!(is_clutter("Visit", "https://example.com"));
        assert!(!is_clutter("Helper Studio", "x"));
        assert!(!is_clutter("Notepad", "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"));
    }
}
