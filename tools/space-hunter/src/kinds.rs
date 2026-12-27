//! Recognizers: what a big folder is, and whether it can be reclaimed.
//! Every rule works from the environment (USERPROFILE, LOCALAPPDATA, TEMP, WINDIR) or from
//! markers the folder carries, never from one person's folder names or drive letters.

use crate::scan::Node;
use std::path::{Path, PathBuf};

const DAY: u64 = 86_400;
/// A git worktree unchanged this long is listed as old.
pub const OLD_WORKTREE_DAYS: u64 = 30;
/// Installers in Downloads older than this are listed.
pub const OLD_INSTALLER_DAYS: u64 = 14;

/// The places recognizers compare against, read from the environment (or given by tests).
#[derive(Debug, Clone)]
pub struct Ctx {
    pub home: PathBuf,
    pub local: PathBuf,
    pub temp: PathBuf,
    pub windows_temp: PathBuf,
    pub now: u64,
}

impl Ctx {
    pub fn from_env() -> Ctx {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty()).map(PathBuf::from);
        let home = var("USERPROFILE").unwrap_or_else(|| PathBuf::from(r"C:\Users\Default"));
        let local = var("LOCALAPPDATA").unwrap_or_else(|| home.join(r"AppData\Local"));
        let temp = var("TEMP").unwrap_or_else(|| local.join("Temp"));
        let windows_temp = var("WINDIR").unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Temp");
        Ctx {
            home,
            local,
            temp,
            windows_temp,
            now: crate::fmt::now(),
        }
    }

    /// A context rooted at `home`, for tests.
    pub fn at(home: &Path, now: u64) -> Ctx {
        let local = home.join(r"AppData\Local");
        Ctx {
            home: home.to_path_buf(),
            temp: local.join("Temp"),
            local,
            windows_temp: home.join(r"Windows\Temp"),
            now,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// A cargo target folder (it holds `.rustc_info.json`), whatever it is called.
    RustTarget,
    /// Any other folder marked with a CACHEDIR.TAG by the program that made it.
    TaggedCache,
    Worktree {
        orphan: bool,
        old: bool,
        main: Option<PathBuf>,
    },
    Temp,
    CargoCache,
    NpmCache,
    GradleCache,
    MavenRepo,
    NugetCache,
    PipCache,
    Models,
    ShaderCache,
    WallpaperEngine,
    SteamGame,
    /// One game's folder under steamapps\downloading (the folder name is its app id).
    SteamDownload,
    RecycleBin,
    /// Windows Sandbox / container base layers: mostly hard links to C:\Windows\WinSxS.
    ContainerLayer,
    /// Mod archives kept by a mod manager after install (Mod Organizer 2, Wabbajack, Vortex).
    ModArchives,
    Installer,
}

impl Kind {
    pub fn label(&self) -> &'static str {
        match self {
            Kind::RustTarget => "Rust build output",
            Kind::TaggedCache => "cache folder",
            Kind::Worktree { orphan: true, .. } => "orphaned git worktree",
            Kind::Worktree { old: true, .. } => "old git worktree",
            Kind::Worktree { .. } => "git worktree",
            Kind::Temp => "temp files",
            Kind::CargoCache => "cargo download cache",
            Kind::NpmCache => "npm cache",
            Kind::GradleCache => "Gradle cache",
            Kind::MavenRepo => "Maven cache",
            Kind::NugetCache => "NuGet cache",
            Kind::PipCache => "pip cache",
            Kind::Models => "AI models",
            Kind::ShaderCache => "GPU shader cache",
            Kind::WallpaperEngine => "Wallpaper Engine wallpapers",
            Kind::SteamGame => "Steam game",
            Kind::SteamDownload => "unfinished Steam download",
            Kind::RecycleBin => "Recycle Bin",
            Kind::ContainerLayer => "Windows container layer",
            Kind::ModArchives => "mod download archives",
            Kind::Installer => "old installer",
        }
    }

    /// Whether the plan lists it. Games, active worktrees and Windows' own layers are only named in the scan.
    pub fn in_plan(&self) -> bool {
        match self {
            Kind::SteamGame | Kind::ContainerLayer => false,
            Kind::Worktree { orphan, old, .. } => *orphan || *old,
            _ => true,
        }
    }
}

fn low(p: &Path) -> String {
    p.to_string_lossy().trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase()
}

fn same(a: &Path, b: &Path) -> bool {
    low(a) == low(b)
}

pub fn classify(n: &Node, ctx: &Ctx) -> Option<Kind> {
    if n.markers.rustc_info {
        return Some(Kind::RustTarget);
    }
    if is_mod_archives(n) {
        return Some(Kind::ModArchives);
    }
    if let Some(k) = n.markers.git_file.as_deref().and_then(|g| worktree(&n.path, g, n.newest, ctx.now)) {
        return Some(k);
    }
    if same(&n.path, &ctx.temp) || same(&n.path, &ctx.windows_temp) {
        return Some(Kind::Temp);
    }
    let (h, l) = (&ctx.home, &ctx.local);
    let table: [(PathBuf, Kind); 17] = [
        (h.join(r".cargo\registry"), Kind::CargoCache),
        (h.join(r".cargo\git"), Kind::CargoCache),
        (l.join("npm-cache"), Kind::NpmCache),
        (h.join(r".gradle\caches"), Kind::GradleCache),
        (h.join(r".m2\repository"), Kind::MavenRepo),
        (h.join(r".nuget\packages"), Kind::NugetCache),
        (l.join(r"pip\cache"), Kind::PipCache),
        (h.join(r".ollama\models"), Kind::Models),
        (h.join(r".cache\huggingface"), Kind::Models),
        (h.join(r".cache\lm-studio"), Kind::Models),
        (h.join(r".lmstudio\models"), Kind::Models),
        (l.join(r"AMD\DxCache"), Kind::ShaderCache),
        (l.join(r"AMD\DxcCache"), Kind::ShaderCache),
        (l.join(r"AMD\VkCache"), Kind::ShaderCache),
        (l.join("D3DSCache"), Kind::ShaderCache),
        (l.join(r"NVIDIA\DXCache"), Kind::ShaderCache),
        (l.join(r"NVIDIA\GLCache"), Kind::ShaderCache),
    ];
    if let Some((_, k)) = table.into_iter().find(|(p, _)| same(&n.path, p)) {
        return Some(k);
    }
    if n.markers.cachedir_tag {
        return Some(Kind::TaggedCache);
    }
    let p = low(&n.path);
    let parent = n.path.parent().map(low).unwrap_or_default();
    // Wallpaper Engine's Steam app id is 431960.
    if p.ends_with(r"\steamapps\workshop\content\431960") {
        return Some(Kind::WallpaperEngine);
    }
    if parent.ends_with(r"\steamapps\downloading") && n.name.chars().all(|c| c.is_ascii_digit()) {
        return Some(Kind::SteamDownload);
    }
    if parent.ends_with(r"\steamapps\common") {
        return Some(Kind::SteamGame);
    }
    if parent.ends_with(r"\programdata\microsoft\windows\containers\layers") {
        return Some(Kind::ContainerLayer);
    }
    // X:\$Recycle.Bin
    if p.len() == 15 && p.ends_with(r":\$recycle.bin") {
        return Some(Kind::RecycleBin);
    }
    None
}

/// Archives a mod manager downloaded and keeps after installing them: a folder of .zip/.7z/.rar
/// files with Mod Organizer 2 / Wabbajack `.meta` files beside them, or a Vortex downloads folder.
fn is_mod_archives(n: &Node) -> bool {
    let archive_bytes: u64 = n
        .exts
        .iter()
        .filter(|(e, _)| matches!(e.as_str(), "zip" | "7z" | "rar"))
        .map(|(_, b)| b)
        .sum();
    let mostly_archives = n.own_bytes > 0 && archive_bytes * 2 >= n.own_bytes;
    let vortex = n.path.parent().is_some_and(|p| low(p).ends_with(r"\vortex\downloads"));
    mostly_archives && (n.markers.mod_meta || vortex)
}

fn worktree(dir: &Path, git_file: &str, newest: u64, now: u64) -> Option<Kind> {
    let target = git_file.lines().next()?.trim().strip_prefix("gitdir:")?.trim();
    let norm = target.replace('/', "\\").to_lowercase();
    if !norm.contains(r"\worktrees\") {
        return None; // a submodule, not a worktree
    }
    let mut gitdir = PathBuf::from(target.replace('/', "\\"));
    if gitdir.is_relative() {
        gitdir = dir.join(gitdir);
    }
    let orphan = !gitdir.exists();
    let old = newest > 0 && now.saturating_sub(newest) > OLD_WORKTREE_DAYS * DAY;
    // <repo>\.git\worktrees\<name>
    let main = if orphan {
        None
    } else {
        gitdir.parent().and_then(Path::parent).and_then(Path::parent).map(Path::to_path_buf)
    };
    Some(Kind::Worktree { orphan, old, main })
}

/// Installer files directly in the user's Downloads folder, older than 14 days.
pub fn old_installer(file: &crate::scan::FileRec, ctx: &Ctx) -> bool {
    let in_downloads = file.path.parent().is_some_and(|p| same(p, &ctx.home.join("Downloads")));
    let ext = file
        .path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    in_downloads
        && crate::scan::INSTALLER_EXTS.contains(&ext.as_str())
        && file.mtime > 0
        && ctx.now.saturating_sub(file.mtime) > OLD_INSTALLER_DAYS * DAY
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{FileRec, Markers};

    fn node(path: &str) -> Node {
        let path = PathBuf::from(path);
        Node {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            path,
            depth: 3,
            own_bytes: 0,
            own_files: 0,
            total_bytes: 0,
            total_files: 0,
            newest: 0,
            unreadable: false,
            markers: Markers::default(),
            files: vec![],
            exts: vec![],
            children: vec![],
        }
    }

    const NOW: u64 = 1_797_379_200;

    fn ctx() -> Ctx {
        Ctx::at(Path::new(r"C:\Users\pat"), NOW)
    }

    #[test]
    fn home_caches_any_case() {
        let c = ctx();
        assert_eq!(classify(&node(r"C:\Users\pat\.cargo\registry"), &c), Some(Kind::CargoCache));
        assert_eq!(classify(&node(r"c:\users\PAT\.gradle\caches"), &c), Some(Kind::GradleCache));
        assert_eq!(classify(&node(r"C:\Users\pat\AppData\Local\npm-cache"), &c), Some(Kind::NpmCache));
        assert_eq!(
            classify(&node(r"C:\Users\pat\AppData\Local\AMD\DxCache"), &c),
            Some(Kind::ShaderCache)
        );
        assert_eq!(classify(&node(r"C:\Users\pat\AppData\Local\Temp"), &c), Some(Kind::Temp));
        assert_eq!(classify(&node(r"C:\Users\pat\.gradle"), &c), None);
    }

    #[test]
    fn rust_output_by_marker_not_by_name() {
        let c = ctx();
        let mut n = node(r"D:\work\app\target");
        assert_eq!(classify(&n, &c), None, "a folder called target alone is not build output");
        n.markers.cachedir_tag = true;
        assert_eq!(classify(&n, &c), Some(Kind::TaggedCache));
        n.markers.rustc_info = true;
        assert_eq!(classify(&n, &c), Some(Kind::RustTarget));
        let mut shared = node(r"E:\builds\anything");
        shared.markers.rustc_info = true;
        assert_eq!(classify(&shared, &c), Some(Kind::RustTarget));
    }

    #[test]
    fn steam_wallpaper_engine_and_downloads() {
        let c = ctx();
        assert_eq!(
            classify(&node(r"F:\Steam\steamapps\workshop\content\431960"), &c),
            Some(Kind::WallpaperEngine)
        );
        assert_eq!(
            classify(&node(r"G:\SteamLibrary\steamapps\common\Some Game"), &c),
            Some(Kind::SteamGame)
        );
        assert!(!Kind::SteamGame.in_plan());
        assert_eq!(
            classify(&node(r"F:\Steam\steamapps\downloading\381210"), &c),
            Some(Kind::SteamDownload)
        );
        assert_eq!(classify(&node(r"F:\Steam\steamapps\downloading\state"), &c), None);
    }

    #[test]
    fn mod_archives_by_meta_files_or_vortex() {
        let c = ctx();
        let mut mo2 = node(r"D:\Modlists\Big\downloads");
        mo2.own_bytes = 100;
        mo2.exts = vec![("7z".into(), 60), ("zip".into(), 39), ("meta".into(), 1)];
        assert_eq!(classify(&mo2, &c), None, "archives alone are not enough");
        mo2.markers.mod_meta = true;
        assert_eq!(classify(&mo2, &c), Some(Kind::ModArchives));
        let mut vortex = node(r"C:\Users\pat\AppData\Roaming\Vortex\downloads\somegame");
        vortex.own_bytes = 100;
        vortex.exts = vec![("zip".into(), 100)];
        assert_eq!(classify(&vortex, &c), Some(Kind::ModArchives));
        let mut photos = node(r"C:\Users\pat\Pictures");
        photos.own_bytes = 100;
        photos.exts = vec![("jpg".into(), 99), ("zip".into(), 1)];
        photos.markers.mod_meta = true;
        assert_eq!(classify(&photos, &c), None);
    }

    #[test]
    fn recycle_bin_only_at_the_drive_root() {
        let c = ctx();
        assert_eq!(classify(&node(r"C:\$Recycle.Bin"), &c), Some(Kind::RecycleBin));
        assert_eq!(classify(&node(r"C:\backup\$Recycle.Bin"), &c), None);
    }

    #[test]
    fn container_layers_named_not_planned() {
        let k = classify(&node(r"C:\ProgramData\Microsoft\Windows\Containers\Layers\6c07f4e0"), &ctx()).unwrap();
        assert_eq!(k, Kind::ContainerLayer);
        assert!(!k.in_plan());
    }

    #[test]
    fn worktrees_orphan_old_and_active() {
        let mut n = node(r"C:\Users\pat\Dev\app-wt");
        n.markers.git_file = Some("gitdir: C:/nowhere/xyz/.git/worktrees/app-wt\n".into());
        n.newest = NOW;
        let k = classify(&n, &ctx()).unwrap();
        assert_eq!(
            k,
            Kind::Worktree {
                orphan: true,
                old: false,
                main: None
            }
        );
        assert!(k.in_plan());

        n.markers.git_file = Some("gitdir: ../.git/modules/sub".into());
        assert_eq!(classify(&n, &ctx()), None, "submodules are not worktrees");

        let active = Kind::Worktree {
            orphan: false,
            old: false,
            main: None,
        };
        assert!(!active.in_plan());
    }

    #[test]
    fn installers_by_age_and_place() {
        let c = ctx();
        let f = |p: &str, days: u64| FileRec {
            path: PathBuf::from(p),
            size: 1,
            mtime: NOW - days * DAY,
        };
        assert!(old_installer(&f(r"C:\Users\pat\Downloads\setup.exe", 30), &c));
        assert!(!old_installer(&f(r"C:\Users\pat\Downloads\setup.exe", 3), &c));
        assert!(!old_installer(&f(r"C:\Users\pat\Downloads\notes.pdf", 30), &c));
        assert!(!old_installer(&f(r"C:\Users\pat\Downloads\keep\setup.exe", 30), &c));
    }
}
