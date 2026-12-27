//! The settings file: `config.toml` in `~/.launch-deck` (or the folder LAUNCH_DECK_HOME names). A missing file is written from the example.

use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const EXAMPLE: &str = include_str!("../config.example.toml");

#[derive(Deserialize, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The shortcut that opens and closes the window.
    pub hotkey: String,
    /// The last row searches the web; `{}` is replaced by the words. Empty: no such row.
    pub web_search: String,
    /// Each folder inside these becomes a "Folder" row.
    pub folders_in: Vec<String>,
    /// Folders of shortcuts, added to the games and to the apps.
    pub games_in: Vec<String>,
    pub apps_in: Vec<String>,
    /// Apps and games whose name contains one of these are left out.
    pub hide: Vec<String>,
    /// The program and options that show a tool's page in a window; the address and the name are added. Empty: the browser.
    pub show_with: Vec<String>,
    /// Stay closed while a full-screen game or video is in front.
    pub quiet_in_full_screen: bool,
    /// With nothing typed, the first rows are what the tools say is due.
    pub today: bool,
    /// The program and options that send an alert to a phone; the title and the words are added. Empty: no alerts.
    pub alert_with: Vec<String>,
    /// What is due on a day, with no time, is only told between these hours.
    pub alert_from: u8,
    pub alert_until: u8,
    pub tool: Vec<Tool>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            hotkey: "Alt+Space".into(),
            web_search: "https://duckduckgo.com/?q={}".into(),
            folders_in: vec![],
            games_in: vec![],
            apps_in: vec![],
            hide: vec![],
            show_with: vec![],
            quiet_in_full_screen: true,
            today: false,
            alert_with: vec![],
            alert_from: 8,
            alert_until: 21,
            tool: vec![],
        }
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Tool {
    pub name: String,
    pub about: String,
    /// Extra words that find it.
    pub words: String,
    /// The folder it runs in.
    pub dir: String,
    /// The program and its options. A relative program is looked up in `dir`.
    pub run: Vec<String>,
    /// The program and options that print what is due (see today.rs). With no `run`, the tool has no row of its own.
    pub today: Vec<String>,
    /// The words of this tool's alert, when a row of its `today` is due. Empty: no alert. The row itself is never sent.
    pub alert: String,
    /// The port of its page on 127.0.0.1. 0: it has its own window.
    pub port: u16,
    /// It opens the browser by itself when it starts.
    pub opens_itself: bool,
    /// How long its page may take to answer. 0: 20 seconds.
    pub wait_seconds: u64,
    /// "Close all tools" leaves it running.
    pub keep_running: bool,
    /// The settings' `show_with`, put in every tool when they are read.
    #[serde(skip)]
    pub show_with: Vec<String>,
}

impl Tool {
    pub fn folder(&self) -> PathBuf {
        expand(&self.dir)
    }
    /// A bare name such as "python" is left for Windows to find; anything else is a file, looked up in `dir`.
    pub fn program(&self) -> PathBuf {
        self.file(&self.run)
    }
    pub fn file(&self, line: &[String]) -> PathBuf {
        let first = line.first().map(String::as_str).unwrap_or("");
        if first.contains(['/', '\\', '.']) {
            self.folder().join(expand(first))
        } else {
            PathBuf::from(first)
        }
    }
    pub fn missing(&self) -> bool {
        let p = self.program();
        p.components().count() > 1 && !p.exists()
    }
    pub fn wait(&self) -> u64 {
        if self.wait_seconds == 0 { 20 } else { self.wait_seconds }
    }
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default()
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("LAUNCH_DECK_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".launch-deck"))
}

/// `~/x` is a path in the user's folder; slashes either way.
pub fn expand(p: &str) -> PathBuf {
    let p = p.replace('/', "\\");
    match p.strip_prefix("~\\") {
        Some(rest) => home().join(rest),
        None => PathBuf::from(p),
    }
}

pub fn parse(text: &str) -> Result<Config, String> {
    let mut c: Config = toml::from_str(text).map_err(|e| e.to_string())?;
    for t in &mut c.tool {
        t.show_with = c.show_with.clone();
    }
    parse_hotkey(&c.hotkey)?;
    if c.alert_from >= c.alert_until || c.alert_until > 24 {
        return Err("alert_from has to be before alert_until, both from 0 to 24".into());
    }
    for t in &c.tool {
        if t.name.trim().is_empty() || (t.run.is_empty() && t.today.is_empty()) {
            return Err(format!("the tool \"{}\" needs a name and a run line", t.name));
        }
    }
    Ok(c)
}

/// The settings, and what is wrong with the file if it cannot be read (the defaults then apply).
pub fn load(dir: &Path) -> (Config, Option<String>) {
    let file = dir.join("config.toml");
    if !file.exists() {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(&file, EXAMPLE);
    }
    match std::fs::read_to_string(&file)
        .map_err(|e| e.to_string())
        .and_then(|t| parse(t.trim_start_matches('\u{feff}')))
    {
        Ok(c) => (c, None),
        Err(e) => (
            Config::default(),
            Some(format!("config.toml was not read: {}", e.lines().next().unwrap_or(""))),
        ),
    }
}

/// "Alt+Space" as Windows' modifier bits (Alt 1, Ctrl 2, Shift 4, Win 8) and key code.
pub fn parse_hotkey(s: &str) -> Result<(u32, u32), String> {
    let (mut mods, mut key) = (0, None);
    for part in s.split('+').map(str::trim) {
        match part.to_ascii_lowercase().as_str() {
            "alt" => mods |= 1,
            "ctrl" | "control" => mods |= 2,
            "shift" => mods |= 4,
            "win" => mods |= 8,
            "space" => key = Some(0x20),
            k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => key = Some(k.as_bytes()[0].to_ascii_uppercase() as u32),
            k => match k.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
                Some(n @ 1..=24) => key = Some(0x6F + n),
                _ => return Err(format!("hotkey \"{s}\": \"{part}\" is not a key it knows")),
            },
        }
    }
    match key {
        Some(k) if mods != 0 => Ok((mods, k)),
        _ => Err(format!("hotkey \"{s}\" needs Alt, Ctrl, Shift or Win plus one key")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkeys() {
        assert_eq!(parse_hotkey("Alt+Space"), Ok((1, 0x20)));
        assert_eq!(parse_hotkey("ctrl + shift + k"), Ok((6, 0x4B)));
        assert_eq!(parse_hotkey("Win+F2"), Ok((8, 0x71)));
        assert!(parse_hotkey("Space").is_err());
        assert!(parse_hotkey("Alt").is_err());
        assert!(parse_hotkey("Alt+Banana").is_err());
    }

    #[test]
    fn a_program_is_a_file_in_its_folder_or_a_bare_name() {
        let t = |run: &str| Tool {
            dir: "C:/nowhere".into(),
            run: vec![run.into()],
            ..Tool::default()
        };
        assert_eq!(t("bin/x.exe").program(), PathBuf::from("C:\\nowhere\\bin\\x.exe"));
        assert_eq!(t("D:/y.exe").program(), PathBuf::from("D:\\y.exe"));
        assert!(t("bin/x.exe").missing());
        assert!(!t("python").missing());
    }

    #[test]
    fn the_example_file_is_valid_and_names_nobody() {
        let c = parse(EXAMPLE).unwrap();
        assert!(c.tool.is_empty() && !c.today);
        assert_eq!(c.hotkey, "Alt+Space");
    }

    #[test]
    fn a_broken_file_falls_back_and_says_so() {
        let d = std::env::temp_dir().join(format!("launch-deck-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("config.toml"), "hotkey = 5").unwrap();
        let (c, err) = load(&d);
        assert_eq!(c.hotkey, "Alt+Space");
        assert!(err.unwrap().contains("config.toml"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
