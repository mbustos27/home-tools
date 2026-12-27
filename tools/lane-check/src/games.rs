//! Which of the two games is here: whether Deadlock is installed and
//! whether it is running. (League of Legends is followed through its
//! client's lockfile, in `lcu`.)
//!
//! Nothing of the game itself is touched. "Running" is the list of process
//! names Windows gives any program; the game's process is never opened and
//! no memory is read. "Installed" is one small text file of Steam's
//! (`steamapps/libraryfolders.vdf`) and whether Steam's record for the game
//! (`steamapps/appmanifest_1422450.acf`) exists in one of the libraries it
//! lists. The record itself is not opened.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Deadlock's number on Steam.
pub const DEADLOCK_APP: u32 = 1_422_450;
/// The game's program file, `game/bin/win64/deadlock.exe` in its install
/// folder. Process names are compared without regard to case.
pub const DEADLOCK_EXE: &str = "deadlock.exe";
/// "Installed" is looked up again once the answer is this old.
pub const INSTALLED_KEEP: Duration = Duration::from_secs(10 * 60);
/// Steam's list of libraries is a few hundred bytes per library. More than
/// this is not read.
const MAX_LIBRARY_FILE: u64 = 1024 * 1024;

/// What is known about Deadlock on this computer right now.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Deadlock {
    pub running: bool,
    pub installed: bool,
}

impl Deadlock {
    /// A game that runs is installed, whatever Steam's files say.
    pub fn new(running: bool, installed: bool) -> Deadlock {
        Deadlock { running, installed: installed || running }
    }

    /// The line `lane-check status` prints.
    pub fn status_line(self) -> &'static str {
        match (self.running, self.installed) {
            (true, _) => "Deadlock: running",
            (false, true) => "Deadlock: installed, not running",
            (false, false) => "Deadlock: not installed",
        }
    }
}

/// The `games` part of the window's state: both games, side by side.
pub fn games_json(lol_running: bool, deadlock: Deadlock) -> Value {
    json!({
        "lol": {"running": lol_running},
        "deadlock": {"running": deadlock.running, "installed": deadlock.installed},
    })
}

/// The quoted pieces of one line of a Steam text file, with `\\` and `\"`
/// read as Steam writes them.
fn quoted(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut chars = line.chars();
    while chars.by_ref().any(|c| c == '"') {
        let mut piece = String::new();
        let mut closed = false;
        while let Some(c) = chars.next() {
            match c {
                '"' => {
                    closed = true;
                    break;
                }
                '\\' => piece.extend(chars.next()),
                other => piece.push(other),
            }
        }
        if closed {
            found.push(piece);
        }
    }
    found
}

/// The library folders named in Steam's `libraryfolders.vdf`: the value of
/// every `"path"` entry, in the file's order.
pub fn library_paths(vdf: &str) -> Vec<PathBuf> {
    vdf.lines()
        .filter_map(|line| match quoted(line).as_slice() {
            [key, value] if key.eq_ignore_ascii_case("path") && !value.is_empty() => Some(PathBuf::from(value)),
            _ => None,
        })
        .collect()
}

/// Steam's own folder and the libraries its list names. Only
/// `steamapps/libraryfolders.vdf` is opened.
pub fn libraries(steam_dir: &Path) -> Vec<PathBuf> {
    use std::io::Read;
    let mut found = vec![steam_dir.to_path_buf()];
    let mut bytes = Vec::new();
    if let Ok(file) = std::fs::File::open(steam_dir.join("steamapps").join("libraryfolders.vdf")) {
        if file.take(MAX_LIBRARY_FILE).read_to_end(&mut bytes).is_ok() {
            found.extend(library_paths(&String::from_utf8_lossy(&bytes)));
        }
    }
    found
}

/// Whether Steam's record for `app` exists in one of these libraries.
pub fn installed_in(libraries: &[PathBuf], app: u32) -> bool {
    libraries.iter().any(|library| library.join("steamapps").join(format!("appmanifest_{app}.acf")).is_file())
}

/// Whether Steam in `steam_dir` has `app` installed, in any library.
pub fn installed_under(steam_dir: &Path, app: u32) -> bool {
    installed_in(&libraries(steam_dir), app)
}

/// Whether a process name as Windows gives it (UTF-16, ending at the first
/// zero) is `name`, without regard to case.
pub fn wide_name_is(wide: &[u16], name: &str) -> bool {
    let end = wide.iter().position(|unit| *unit == 0).unwrap_or(wide.len());
    let wide = &wide[..end];
    wide.len() == name.len() && wide.iter().zip(name.bytes()).all(|(unit, byte)| u8::try_from(*unit).is_ok_and(|unit| unit.eq_ignore_ascii_case(&byte)))
}

/// The answer kept from an earlier look, while it is fresh.
fn kept(entry: Option<(Instant, bool)>, now: Instant) -> Option<bool> {
    entry.filter(|(at, _)| now.saturating_duration_since(*at) < INSTALLED_KEEP).map(|(_, installed)| installed)
}

/// Whether a process with this program file name is running. Only the
/// list of names is read: no process is opened.
#[cfg(windows)]
pub fn process_running(name: &str) -> bool {
    /// `PROCESSENTRY32W`, as Windows defines it.
    #[repr(C)]
    struct Entry {
        size: u32,
        usage: u32,
        process_id: u32,
        default_heap_id: usize,
        module_id: u32,
        threads: u32,
        parent_process_id: u32,
        priority: i32,
        flags: u32,
        exe_file: [u16; 260],
    }
    extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, process_id: u32) -> isize;
        fn Process32FirstW(snapshot: isize, entry: *mut Entry) -> i32;
        fn Process32NextW(snapshot: isize, entry: *mut Entry) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }
    /// `TH32CS_SNAPPROCESS`: the processes only, no modules or heaps.
    const PROCESSES: u32 = 0x0000_0002;
    const INVALID: isize = -1;

    // SAFETY: the snapshot is a copy of the process list made by Windows;
    // it is read through the two documented calls with an entry of the
    // size Windows asks for (set before the first call), and closed once.
    // The entry is plain numbers, so all zeros is a valid start.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(PROCESSES, 0);
        if snapshot == INVALID {
            return false;
        }
        let mut entry: Entry = std::mem::zeroed();
        entry.size = std::mem::size_of::<Entry>() as u32;
        let mut found = false;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more && !found {
            found = wide_name_is(&entry.exe_file, name);
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        found
    }
}

#[cfg(not(windows))]
pub fn process_running(_name: &str) -> bool {
    false
}

/// Where Steam says it is installed: the `SteamPath` value of its registry
/// key, read with Windows' own `reg.exe`, without showing a window.
#[cfg(windows)]
fn steam_dir() -> Option<PathBuf> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let reg = PathBuf::from(std::env::var_os("SystemRoot")?).join("System32").join("reg.exe");
    let output = Command::new(reg)
        .args(["query", r"HKCU\Software\Valve\Steam", "/v", "SteamPath"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(crate::NO_WINDOW)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    crate::deadlock::reg_value(&String::from_utf8_lossy(&output.stdout), "SteamPath").map(PathBuf::from)
}

#[cfg(not(windows))]
fn steam_dir() -> Option<PathBuf> {
    None
}

/// Whether Deadlock is running, from the list of process names.
pub fn deadlock_running() -> bool {
    process_running(DEADLOCK_EXE)
}

/// Whether Steam has Deadlock installed. Looked up at most once in
/// [`INSTALLED_KEEP`]; in between the last answer is given from memory.
pub fn deadlock_installed() -> bool {
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let now = Instant::now();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(installed) = kept(*last, now) {
        return installed;
    }
    let installed = steam_dir().is_some_and(|dir| installed_under(&dir, DEADLOCK_APP));
    *last = Some((now, installed));
    installed
}

/// One look at Deadlock: the process names now, and "installed" from
/// memory unless that answer is ten minutes old.
pub fn deadlock() -> Deadlock {
    Deadlock::new(deadlock_running(), deadlock_installed())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of Steam's libraryfolders.vdf, with made-up folders.
    const LIBRARIES: &str = "\"libraryfolders\"\r\n{\r\n\t\"0\"\r\n\t{\r\n\t\t\"path\"\t\t\"X:\\\\Steam\"\r\n\t\t\"label\"\t\t\"\"\r\n\t\t\"contentid\"\t\t\"123\"\r\n\t\t\"apps\"\r\n\t\t{\r\n\t\t\t\"228980\"\t\t\"1\"\r\n\t\t}\r\n\t}\r\n\t\"1\"\r\n\t{\r\n\t\t\"path\"\t\t\"Y:\\\\Games\\\\Steam Library\"\r\n\t\t\"apps\"\r\n\t\t{\r\n\t\t\t\"1422450\"\t\t\"39368005050\"\r\n\t\t}\r\n\t}\r\n}\r\n";

    #[test]
    fn library_folders_are_read_from_steams_list() {
        assert_eq!(library_paths(LIBRARIES), vec![PathBuf::from(r"X:\Steam"), PathBuf::from(r"Y:\Games\Steam Library")]);
        // Other platforms write plain paths; the key's case does not matter.
        assert_eq!(library_paths("\t\"Path\"  \"/home/someone/.steam/steam\"\n"), vec![PathBuf::from("/home/someone/.steam/steam")]);
        // A quote inside a value is escaped.
        assert_eq!(library_paths(r#""path" "a\"b""#), vec![PathBuf::from("a\"b")]);
    }

    #[test]
    fn lines_that_are_not_a_path_entry_are_skipped() {
        for text in [
            "",
            "\"path\"",
            "\"path\" \"\"",
            "\"path\" \"unclosed",
            "\"label\" \"path\"",
            "\"pathx\" \"a\"",
            "\"path\" \"a\" \"b\"",
            "path a",
            "\"1422450\"\t\t\"39368005050\"",
            "{\n}\n",
        ] {
            assert!(library_paths(text).is_empty(), "{text:?}");
        }
    }

    #[test]
    fn quoted_pieces_of_a_line() {
        assert_eq!(quoted("\t\"a\"\t\t\"b c\""), ["a", "b c"]);
        assert_eq!(quoted(r#""a\\b" "c\"d""#), [r"a\b", "c\"d"]);
        assert!(quoted("no quotes").is_empty());
        assert_eq!(quoted("\"a\" \"open"), ["a"]);
        assert_eq!(quoted(r#""ends with \"#), Vec::<String>::new());
    }

    fn steam_with(list: Option<&str>) -> tempfile::TempDir {
        let steam = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(steam.path().join("steamapps")).unwrap();
        if let Some(list) = list {
            std::fs::write(steam.path().join("steamapps").join("libraryfolders.vdf"), list).unwrap();
        }
        steam
    }

    fn install(library: &Path, app: u32) {
        std::fs::create_dir_all(library.join("steamapps")).unwrap();
        std::fs::write(library.join("steamapps").join(format!("appmanifest_{app}.acf")), "\"AppState\"\n{\n}\n").unwrap();
    }

    fn list_naming(library: &Path) -> String {
        format!("\"libraryfolders\"\n{{\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n", library.to_string_lossy().replace('\\', "\\\\"))
    }

    #[test]
    fn installed_means_steams_record_exists_in_any_library() {
        // In Steam's own folder, with or without a list of libraries.
        for list in [None, Some("")] {
            let steam = steam_with(list);
            assert!(!installed_under(steam.path(), DEADLOCK_APP));
            install(steam.path(), DEADLOCK_APP);
            assert!(installed_under(steam.path(), DEADLOCK_APP));
        }
        // In a second library the list names.
        let other = tempfile::tempdir().unwrap();
        let steam = steam_with(Some(&list_naming(other.path())));
        assert_eq!(libraries(steam.path()), vec![steam.path().to_path_buf(), other.path().to_path_buf()]);
        assert!(!installed_under(steam.path(), DEADLOCK_APP));
        // Another game there does not count, nor does a folder of that name.
        install(other.path(), 570);
        std::fs::create_dir_all(steam.path().join("steamapps").join(format!("appmanifest_{DEADLOCK_APP}.acf"))).unwrap();
        assert!(!installed_under(steam.path(), DEADLOCK_APP));
        install(other.path(), DEADLOCK_APP);
        assert!(installed_under(steam.path(), DEADLOCK_APP));
    }

    #[test]
    fn no_steam_folder_or_a_library_that_is_gone_is_not_installed() {
        let gone = tempfile::tempdir().unwrap().path().join("nothing here");
        assert!(!installed_under(&gone, DEADLOCK_APP));
        assert!(!installed_in(&[], DEADLOCK_APP));
        // The list names a library on a drive that is not plugged in.
        let steam = steam_with(Some(&list_naming(&gone)));
        assert!(!installed_under(steam.path(), DEADLOCK_APP));
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn process_names_are_compared_whole_and_without_case() {
        let mut padded = wide("Deadlock.EXE");
        padded.extend([0, u16::from(b'x'), 0, 0]);
        for name in [wide("deadlock.exe"), wide("DEADLOCK.EXE"), padded] {
            assert!(wide_name_is(&name, DEADLOCK_EXE), "{name:?}");
        }
        for other in ["deadlock", "deadlock.exe2", "xdeadlock.exe", "deadlock_exe", "", "dead\u{142}ock.exe", "\u{ff44}eadlock.exe"] {
            assert!(!wide_name_is(&wide(other), DEADLOCK_EXE), "{other:?}");
        }
        assert!(wide_name_is(&[0, 5, 6], ""));
    }

    #[test]
    fn the_installed_answer_is_kept_for_ten_minutes() {
        let now = Instant::now();
        assert_eq!(kept(None, now), None);
        for answer in [true, false] {
            assert_eq!(kept(Some((now, answer)), now), Some(answer));
            assert_eq!(kept(Some((now, answer)), now + INSTALLED_KEEP - Duration::from_secs(1)), Some(answer));
            assert_eq!(kept(Some((now, answer)), now + INSTALLED_KEEP), None);
        }
        assert_eq!(INSTALLED_KEEP, Duration::from_secs(600));
    }

    #[test]
    fn a_running_game_counts_as_installed() {
        assert_eq!(Deadlock::new(true, false), Deadlock { running: true, installed: true });
        assert_eq!(Deadlock::new(false, true), Deadlock { running: false, installed: true });
        assert_eq!(Deadlock::new(false, false), Deadlock::default());
    }

    #[test]
    fn status_line_says_installed_and_running() {
        assert_eq!(Deadlock::new(true, true).status_line(), "Deadlock: running");
        assert_eq!(Deadlock::new(false, true).status_line(), "Deadlock: installed, not running");
        assert_eq!(Deadlock::new(false, false).status_line(), "Deadlock: not installed");
    }

    #[test]
    fn both_games_are_in_the_state_side_by_side() {
        assert_eq!(
            games_json(true, Deadlock::new(false, true)),
            json!({"lol": {"running": true}, "deadlock": {"running": false, "installed": true}})
        );
        assert_eq!(games_json(false, Deadlock::default()), json!({"lol": {"running": false}, "deadlock": {"running": false, "installed": false}}));
    }

    #[test]
    fn the_process_list_is_read_by_name() {
        // A name no program has.
        assert!(!process_running("lane-check-no-such-program-7f3a.exe"));
        assert!(!process_running(""));
        // This test's own program is in the list, under any case.
        #[cfg(windows)]
        {
            let me = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned();
            assert!(process_running(&me), "{me}");
            assert!(process_running(&me.to_ascii_uppercase()));
        }
        // Whatever the answers are here, asking is harmless and quick.
        let start = Instant::now();
        let seen = deadlock();
        assert!(seen.installed || !seen.running);
        assert_eq!(deadlock_installed(), deadlock_installed());
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
