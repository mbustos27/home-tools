//! Play button. A game starts only from the PC's own ES-DE setup, the way ES-DE would
//! start it, and only after these checks:
//!
//! * the launch file really sits inside the system's folder (after following links);
//! * Switch: ES-DE has exactly one Switch command, its program is an existing `.exe`;
//! * PC / Steam shortcuts: a `.url` must be a `steam://` or Epic launcher link. A `.lnk` is
//!   read, never opened: its target must be an existing `.exe` that is not a shell or script
//!   host, the shortcut must carry no arguments or environment variables, and the museum
//!   then runs that checked `.exe` itself (so what Windows would have followed instead
//!   does not matter). The target is shown on the card before the second press.
//!
//! Nothing here runs until the visitor presses A twice on the game card.

use crate::catalog::Game;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Run a program with arguments.
    Run { argv: Vec<String> },
    /// Open a shortcut with Windows (as a double-click would). `target` is what it starts.
    Open { path: PathBuf, target: String },
    /// Cannot start from this PC; the reason is shown on the card.
    No(String),
}

impl Plan {
    /// What the card shows on the confirm step.
    pub fn describe(&self) -> String {
        match self {
            Plan::Run { argv } => argv.first().map(|e| format!("Runs {}", file_name(e))).unwrap_or_default(),
            Plan::Open { target, .. } => format!("Opens {target}"),
            Plan::No(why) => why.clone(),
        }
    }
}

fn file_name(p: &str) -> String {
    Path::new(p).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.to_string())
}

/// What the planner may look at on disk. Tests use a fake.
pub trait Disk {
    fn exists(&self, p: &Path) -> bool;
    /// The real path after following links, or None if it can't be read.
    fn canonical(&self, p: &Path) -> Option<PathBuf>;
    fn read(&self, p: &Path) -> Option<Vec<u8>>;
}

pub struct RealDisk;

impl Disk for RealDisk {
    fn exists(&self, p: &Path) -> bool {
        p.is_file()
    }
    fn canonical(&self, p: &Path) -> Option<PathBuf> {
        std::fs::canonicalize(p).ok()
    }
    fn read(&self, p: &Path) -> Option<Vec<u8>> {
        let meta = std::fs::metadata(p).ok()?;
        if meta.len() > 1 << 20 {
            return None;
        }
        std::fs::read(p).ok()
    }
}

/// Splits an ES-DE command into arguments, honouring double quotes.
pub fn split_command(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in cmd.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

fn inside(path: &Path, root: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase();
    let (p, r) = (norm(path), norm(root));
    p.starts_with(&(r + "\\"))
}

fn is_exe(p: &str) -> bool {
    p.to_ascii_lowercase().ends_with(".exe")
}

/// Programs a game shortcut must never point at: shells and script hosts.
const NOT_GAMES: &[&str] = &[
    "cmd.exe", "powershell.exe", "pwsh.exe", "powershell_ise.exe", "wscript.exe", "cscript.exe", "mshta.exe", "rundll32.exe", "regsvr32.exe",
    "conhost.exe", "explorer.exe", "bash.exe", "wsl.exe", "msiexec.exe", "schtasks.exe", "reg.exe", "forfiles.exe", "certutil.exe", "hh.exe",
    "msbuild.exe", "installutil.exe", "regasm.exe", "regsvcs.exe", "bitsadmin.exe", "curl.exe", "wmic.exe", "cmstp.exe", "pcalua.exe", "scriptrunner.exe",
];

/// Shell link flags (MS-SHLLINK 2.1.1) that mean the shortcut adds something to its target.
const HAS_ARGUMENTS: usize = 0x20;
const HAS_EXP_STRING: usize = 0x200;

pub const URL_SCHEMES: &[&str] = &["steam://", "com.epicgames.launcher://"];

/// The `URL=` line of an Internet shortcut.
pub fn url_target(text: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let l = l.trim();
        (l.len() > 4 && l[..4].eq_ignore_ascii_case("url=")).then(|| l[4..].trim().to_string())
    })
}

fn u16_at(b: &[u8], o: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?) as usize)
}

fn u32_at(b: &[u8], o: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?) as usize)
}

fn cstr(b: &[u8], o: usize) -> Option<String> {
    let s = b.get(o..)?;
    let end = s.iter().position(|&c| c == 0)?;
    Some(s[..end].iter().map(|&c| c as char).collect())
}

fn wstr(b: &[u8], o: usize) -> Option<String> {
    let mut units = Vec::new();
    let mut i = o;
    loop {
        let u = u16_at(b, i)? as u16;
        if u == 0 {
            break;
        }
        units.push(u);
        i += 2;
        if units.len() > 4096 {
            return None;
        }
    }
    Some(String::from_utf16_lossy(&units))
}

/// True when a `.lnk` passes arguments or environment-variable paths to its target.
pub fn lnk_has_extras(b: &[u8]) -> bool {
    u32_at(b, 0x14).is_none_or(|f| f & (HAS_ARGUMENTS | HAS_EXP_STRING) != 0)
}

/// The program a Windows `.lnk` shortcut points at, read from its LinkInfo block
/// (MS-SHLLINK). None for shortcuts with no file target (store apps, folders by ID only).
pub fn lnk_target(b: &[u8]) -> Option<String> {
    if u32_at(b, 0)? != 0x4C {
        return None;
    }
    let flags = u32_at(b, 0x14)?;
    let mut off = 0x4C;
    if flags & 0x1 != 0 {
        off += 2 + u16_at(b, off)?;
    }
    if flags & 0x2 == 0 {
        return None;
    }
    let li = off;
    let header = u32_at(b, li + 4)?;
    let li_flags = u32_at(b, li + 8)?;
    if li_flags & 0x1 == 0 {
        return None;
    }
    let base = if header >= 0x24 { wstr(b, li + u32_at(b, li + 0x1C)?)? } else { cstr(b, li + u32_at(b, li + 0x10)?)? };
    let suffix = if header >= 0x24 { wstr(b, li + u32_at(b, li + 0x20)?).unwrap_or_default() } else { cstr(b, li + u32_at(b, li + 0x18)?).unwrap_or_default() };
    let full = if suffix.is_empty() { base } else { format!("{}\\{}", base.trim_end_matches('\\'), suffix) };
    (!full.is_empty()).then_some(full)
}

/// Decides how a game would start. `switch_cmds` are all of ES-DE's Switch commands.
pub fn plan(game: &Game, switch_cmds: &[String], system_dir: Option<&Path>, disk: &dyn Disk) -> Plan {
    if !game.on_pc {
        return Plan::No("Plays on the handheld.".into());
    }
    let Some(rom) = &game.rom else {
        return Plan::No("No launch file on this PC.".into());
    };
    let Some(dir) = system_dir else {
        return Plan::No("ES-DE's folder for this system is unknown.".into());
    };
    if !disk.exists(rom) {
        let drive = rom.to_string_lossy().chars().take(2).collect::<String>();
        return Plan::No(format!("Launch file not found. Is {drive} connected?"));
    }
    let (Some(real_rom), Some(real_dir)) = (disk.canonical(rom), disk.canonical(dir)) else {
        return Plan::No("Launch file could not be checked.".into());
    };
    if !inside(&real_rom, &real_dir) {
        return Plan::No("Launch file is outside the ES-DE folder.".into());
    }
    match game.system.as_str() {
        "switch" => {
            let cmd = match switch_cmds {
                [] => return Plan::No("ES-DE has no Switch command set.".into()),
                [one] => one,
                _ => return Plan::No("ES-DE has more than one Switch emulator. Start it from ES-DE.".into()),
            };
            let argv = split_command(cmd);
            let Some(exe) = argv.first() else {
                return Plan::No("ES-DE's Switch command is empty.".into());
            };
            if !Path::new(exe).is_absolute() || !is_exe(exe) || !disk.exists(Path::new(exe)) {
                return Plan::No("The Switch emulator was not found.".into());
            }
            if !argv.iter().any(|a| a.contains("%ROM%")) {
                return Plan::No("ES-DE's Switch command has no %ROM%.".into());
            }
            let rom_s = rom.to_string_lossy().to_string();
            Plan::Run { argv: argv.into_iter().map(|a| a.replace("%ROM%", &rom_s)).collect() }
        }
        "windows" | "steam" | "pc" => {
            let ext = rom.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            let Some(bytes) = disk.read(rom) else {
                return Plan::No("The shortcut could not be read.".into());
            };
            match ext.as_str() {
                "url" => {
                    let Some(url) = url_target(&String::from_utf8_lossy(&bytes)) else {
                        return Plan::No("This shortcut has no link in it.".into());
                    };
                    if URL_SCHEMES.iter().any(|s| url.to_ascii_lowercase().starts_with(s)) {
                        Plan::Open { path: rom.clone(), target: url }
                    } else {
                        Plan::No("Only Steam and Epic links start from the museum.".into())
                    }
                }
                "lnk" => {
                    if lnk_has_extras(&bytes) {
                        return Plan::No("This shortcut adds options to its program. Use ES-DE.".into());
                    }
                    let Some(target) = lnk_target(&bytes) else {
                        return Plan::No("This shortcut does not point at a program. Use ES-DE.".into());
                    };
                    let name = file_name(&target).to_ascii_lowercase();
                    if !is_exe(&target) || NOT_GAMES.contains(&name.as_str()) {
                        return Plan::No(format!("This shortcut opens {}, not a game. Use ES-DE.", file_name(&target)));
                    }
                    if !disk.exists(Path::new(&target)) {
                        return Plan::No(format!("{} was not found.", file_name(&target)));
                    }
                    // Run the checked program itself, from its own folder; the shortcut
                    // file is only read.
                    Plan::Run { argv: vec![target] }
                }
                _ => Plan::No("Only shortcuts start from the museum. Use ES-DE.".into()),
            }
        }
        _ => Plan::No("Start this one from ES-DE.".into()),
    }
}

/// The game card's A button: first press asks, second press starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// Nothing can start; show the reason.
    Explain,
    /// Show "A again to start".
    Ask,
    /// Confirmed: start the game now.
    Start,
}

pub fn press_a(plan: &Plan, confirming: bool) -> Press {
    match (plan, confirming) {
        (Plan::No(_), _) => Press::Explain,
        (_, false) => Press::Ask,
        (_, true) => Press::Start,
    }
}

/// Carries out a plan. Only ever called after `press_a` said Start.
#[cfg(windows)]
pub fn run(plan: &Plan) -> Result<(), String> {
    match plan {
        Plan::Run { argv } => {
            use std::os::windows::process::CommandExt;
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            let exe = Path::new(&argv[0]);
            std::process::Command::new(exe)
                .args(&argv[1..])
                .current_dir(exe.parent().unwrap_or(Path::new(".")))
                .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("Could not start: {e}"))
        }
        Plan::Open { path, .. } => {
            use windows_sys::Win32::UI::Shell::ShellExecuteW;
            use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
            let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
            let verb = wide("open");
            let file = wide(&path.to_string_lossy());
            // SAFETY: all strings are NUL-terminated and live for the call.
            let r = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
            if (r as isize) > 32 { Ok(()) } else { Err(format!("Windows could not open the shortcut (code {}).", r as isize)) }
        }
        Plan::No(why) => Err(why.clone()),
    }
}

#[cfg(not(windows))]
pub fn run(plan: &Plan) -> Result<(), String> {
    Err(match plan {
        Plan::No(w) => w.clone(),
        _ => "Starting games is only supported on Windows.".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Paths that exist, optional link redirections, and file contents.
    #[derive(Default)]
    struct Fake {
        files: HashMap<String, Vec<u8>>,
        links: HashMap<String, String>,
    }

    impl Fake {
        fn with(mut self, p: &str, body: &[u8]) -> Fake {
            self.files.insert(p.to_ascii_lowercase(), body.to_vec());
            self
        }
        fn link(mut self, from: &str, to: &str) -> Fake {
            self.links.insert(from.to_ascii_lowercase(), to.to_string());
            self
        }
    }

    impl Disk for Fake {
        fn exists(&self, p: &Path) -> bool {
            self.files.contains_key(&p.to_string_lossy().to_ascii_lowercase())
        }
        fn canonical(&self, p: &Path) -> Option<PathBuf> {
            let s = p.to_string_lossy().to_string();
            for (from, to) in &self.links {
                if s.to_ascii_lowercase().starts_with(from) {
                    return Some(PathBuf::from(format!("{to}{}", &s[from.len()..])));
                }
            }
            Some(PathBuf::from(s))
        }
        fn read(&self, p: &Path) -> Option<Vec<u8>> {
            self.files.get(&p.to_string_lossy().to_ascii_lowercase()).cloned()
        }
    }

    fn game(system: &str, rom: Option<&str>, on_pc: bool) -> Game {
        Game {
            name: "G".into(),
            desc: String::new(),
            year: None,
            developer: String::new(),
            publisher: String::new(),
            genre: String::new(),
            players: String::new(),
            system: system.into(),
            rom: rom.map(PathBuf::from),
            art: None,
            on_pc,
            on_handheld: !on_pc,
            ..Default::default()
        }
    }

    const EDEN: &str = r"C:\Emulators\eden\eden.exe -f -g %ROM%";
    const SW: &str = r"D:\ROMs\switch";

    fn eden() -> Vec<String> {
        vec![EDEN.to_string()]
    }

    /// A minimal real-format .lnk with a LinkInfo block pointing at `target` (ANSI path).
    fn make_lnk(target: &str) -> Vec<u8> {
        let mut b = vec![0u8; 0x4C];
        b[0..4].copy_from_slice(&0x4Cu32.to_le_bytes());
        b[0x14..0x18].copy_from_slice(&0x2u32.to_le_bytes()); // HasLinkInfo
        let header = 0x1Cu32;
        let base_off = header;
        let suffix_off = base_off + target.len() as u32 + 1;
        let size = suffix_off + 1;
        let mut li = Vec::new();
        for v in [size, header, 1, 0, base_off, 0, suffix_off] {
            li.extend_from_slice(&v.to_le_bytes());
        }
        li.extend_from_slice(target.as_bytes());
        li.push(0);
        li.push(0);
        b.extend(li);
        b
    }

    #[test]
    fn split_honours_quotes() {
        assert_eq!(split_command(r#""C:\Program Files\x.exe" -a "%ROM%""#), vec![r"C:\Program Files\x.exe", "-a", "%ROM%"]);
        assert_eq!(split_command("a  b"), vec!["a", "b"]);
        assert_eq!(split_command(r#"a """#), vec!["a", ""]);
        assert!(split_command("   ").is_empty());
    }

    #[test]
    fn switch_runs_the_es_de_command() {
        let rom = r"D:\ROMs\switch\Celeste.nsp";
        let disk = Fake::default().with(rom, b"").with(r"C:\Emulators\eden\eden.exe", b"");
        let p = plan(&game("switch", Some(rom), true), &eden(), Some(Path::new(SW)), &disk);
        assert_eq!(p, Plan::Run { argv: vec![r"C:\Emulators\eden\eden.exe".into(), "-f".into(), "-g".into(), rom.into()] });
    }

    #[test]
    fn switch_refusals() {
        let rom = r"D:\ROMs\switch\C.nsp";
        let ok = Fake::default().with(rom, b"").with(r"C:\Emulators\eden\eden.exe", b"").with(r"C:\Emulators\eden\eden.bat", b"");
        let g = game("switch", Some(rom), true);
        let no = |p: Plan| matches!(p, Plan::No(_));
        assert!(matches!(plan(&game("gba", None, false), &[], None, &ok), Plan::No(r) if r.contains("handheld")));
        assert!(matches!(plan(&g, &eden(), Some(Path::new(SW)), &Fake::default()), Plan::No(r) if r.contains("D:")), "offline drive");
        assert!(no(plan(&g, &[], Some(Path::new(SW)), &ok)), "no command");
        assert!(no(plan(&g, &eden(), None, &ok)), "unknown system folder must refuse, not skip the check");
        assert!(no(plan(&g, &["eden.exe %ROM%".into()], Some(Path::new(SW)), &ok)), "relative emulator path");
        assert!(no(plan(&g, &[r"C:\Emulators\eden\eden.exe -f".into()], Some(Path::new(SW)), &ok)), "no %ROM%");
        assert!(no(plan(&g, &[r"C:\Emulators\eden\eden.bat %ROM%".into()], Some(Path::new(SW)), &ok)), "batch emulator");
        assert!(no(plan(&g, &[EDEN.into(), EDEN.into()], Some(Path::new(SW)), &ok)), "two emulators: ES-DE's choice unknown");
        let evil = r"D:\ROMs\switch_evil\C.nsp";
        let d = Fake::default().with(evil, b"").with(r"C:\Emulators\eden\eden.exe", b"");
        assert!(matches!(plan(&game("switch", Some(evil), true), &eden(), Some(Path::new(SW)), &d), Plan::No(r) if r.contains("outside")), "prefix trick");
    }

    #[test]
    fn junction_out_of_the_folder_is_caught() {
        let rom = r"D:\ROMs\switch\x\evil.nsp";
        let d = Fake::default().with(rom, b"").with(r"C:\Emulators\eden\eden.exe", b"").link(r"d:\roms\switch\x", r"C:\Users\you");
        assert!(matches!(plan(&game("switch", Some(rom), true), &eden(), Some(Path::new(SW)), &d), Plan::No(r) if r.contains("outside")));
    }

    #[test]
    fn url_shortcuts_must_be_steam_or_epic() {
        let dir = r"C:\ES\ROMs\steam";
        let good = format!(r"{dir}\Celeste.url");
        let d = Fake::default().with(&good, b"[InternetShortcut]\r\nURL=steam://rungameid/504230\r\n");
        assert_eq!(plan(&game("steam", Some(&good), true), &[], Some(Path::new(dir)), &d), Plan::Open { path: PathBuf::from(&good), target: "steam://rungameid/504230".into() });
        for body in ["[InternetShortcut]\nURL=file:///C:/x.bat\n", "URL=https://example.com\n", "[InternetShortcut]\n"] {
            let d = Fake::default().with(&good, body.as_bytes());
            assert!(matches!(plan(&game("steam", Some(&good), true), &[], Some(Path::new(dir)), &d), Plan::No(_)), "{body}");
        }
    }

    #[test]
    fn lnk_shortcuts_must_point_at_a_game_exe() {
        let dir = r"C:\D\Games";
        let lnk = format!(r"{dir}\Hades.lnk");
        let exe = r"D:\Games\Hades\Hades.exe";
        let d = Fake::default().with(&lnk, &make_lnk(exe)).with(exe, b"");
        assert_eq!(plan(&game("windows", Some(&lnk), true), &[], Some(Path::new(dir)), &d), Plan::Run { argv: vec![exe.to_string()] }, "the checked exe runs, not the shortcut");
        let mut with_args = make_lnk(exe);
        with_args[0x14] |= 0x20;
        let d = Fake::default().with(&lnk, &with_args).with(exe, b"");
        assert!(matches!(plan(&game("windows", Some(&lnk), true), &[], Some(Path::new(dir)), &d), Plan::No(r) if r.contains("options")), "arguments refused");
        let mut with_env = make_lnk(exe);
        with_env[0x15] |= 0x02;
        let d = Fake::default().with(&lnk, &with_env).with(exe, b"");
        assert!(matches!(plan(&game("windows", Some(&lnk), true), &[], Some(Path::new(dir)), &d), Plan::No(_)), "environment paths refused");
        for bad in [r"C:\Windows\System32\cmd.exe", r"C:\x\run.bat", r"C:\Windows\explorer.exe", r"C:\Windows\System32\certutil.exe", r"C:\Windows\System32\forfiles.exe"] {
            let d = Fake::default().with(&lnk, &make_lnk(bad)).with(bad, b"");
            assert!(matches!(plan(&game("windows", Some(&lnk), true), &[], Some(Path::new(dir)), &d), Plan::No(_)), "{bad}");
        }
        let d = Fake::default().with(&lnk, &make_lnk(exe));
        assert!(matches!(plan(&game("windows", Some(&lnk), true), &[], Some(Path::new(dir)), &d), Plan::No(r) if r.contains("not found")), "target missing");
        let d = Fake::default().with(&lnk, b"garbage");
        assert!(matches!(plan(&game("windows", Some(&lnk), true), &[], Some(Path::new(dir)), &d), Plan::No(_)));
        let bat = format!(r"{dir}\x.bat");
        let d = Fake::default().with(&bat, b"");
        assert!(matches!(plan(&game("windows", Some(&bat), true), &[], Some(Path::new(dir)), &d), Plan::No(_)));
    }

    #[test]
    fn lnk_parser_reads_real_layout_and_survives_junk() {
        assert_eq!(lnk_target(&make_lnk(r"C:\Games\A.exe")).as_deref(), Some(r"C:\Games\A.exe"));
        assert_eq!(lnk_target(&[]), None);
        assert_eq!(lnk_target(&[0x4C, 0, 0, 0]), None);
        let mut cut = make_lnk(r"C:\Games\A.exe");
        cut.truncate(0x50);
        assert_eq!(lnk_target(&cut), None);
    }

    #[test]
    fn the_first_a_never_starts_anything() {
        let run = Plan::Run { argv: vec!["x.exe".into()] };
        assert_eq!(press_a(&run, false), Press::Ask);
        assert_eq!(press_a(&run, true), Press::Start);
        assert_eq!(press_a(&Plan::No("x".into()), true), Press::Explain);
        let open = Plan::Open { path: PathBuf::from("a.url"), target: "steam://x".into() };
        assert_eq!(press_a(&open, false), Press::Ask);
    }
}
