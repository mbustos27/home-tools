//! The reclaim plan: one item per reclaimable folder or file, with the command the person can run.
//! Nothing here runs a command.

use crate::fmt::{date, gb, ps_quote};
use crate::kinds::{classify, old_installer, Ctx, Kind};
use crate::scan::Node;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub drive: String,
    pub kind: Kind,
    pub path: PathBuf,
    pub bytes: u64,
    /// Newest change inside (Unix seconds).
    pub newest: u64,
    pub command: String,
    pub note: String,
}

/// Every reclaimable item under `root`. A recognized folder is one item; its insides are not listed again.
pub fn items(drive: &str, root: &Node, ctx: &Ctx) -> Vec<Item> {
    let mut out = Vec::new();
    collect(drive, root, ctx, &mut out);
    out
}

fn collect(drive: &str, n: &Node, ctx: &Ctx, out: &mut Vec<Item>) {
    if let Some(kind) = classify(n, ctx) {
        if kind.in_plan() && n.total_bytes > 0 {
            let (command, note) = action(&kind, n, ctx);
            out.push(Item {
                drive: drive.into(),
                kind,
                path: n.path.clone(),
                bytes: n.total_bytes,
                newest: n.newest,
                command,
                note,
            });
        }
        return;
    }
    for f in n.files.iter().filter(|f| old_installer(f, ctx)) {
        out.push(Item {
            drive: drive.into(),
            kind: Kind::Installer,
            path: f.path.clone(),
            bytes: f.size,
            newest: f.mtime,
            command: format!("Remove-Item -LiteralPath {}", q(&f.path)),
            note: "deleted for good, not sent to the Recycle Bin".into(),
        });
    }
    // A shared build folder (one cargo target per branch or task) is one item. Its command removes
    // only the subfolders cargo marked, so test data, backups or releases beside them stay.
    let targets: Vec<&Node> = n.children.iter().filter(|c| c.markers.rustc_info && c.total_bytes > 0).collect();
    let grouped = targets.len() >= GROUP_TARGETS;
    if grouped {
        out.push(Item {
            drive: drive.into(),
            kind: Kind::RustTarget,
            path: n.path.clone(),
            bytes: targets.iter().map(|t| t.total_bytes).sum(),
            newest: targets.iter().map(|t| t.newest).max().unwrap_or(0),
            command: format!(
                "Get-ChildItem -LiteralPath {} -Directory | Where-Object {{ Test-Path -LiteralPath (Join-Path $_.FullName '.rustc_info.json') }} | Remove-Item -Recurse -Force",
                q(&n.path)
            ),
            note: format!(
                "{} build folders in here (only those are removed); rebuilt by the next cargo build",
                targets.len()
            ),
        });
    }
    for c in &n.children {
        if !(grouped && c.markers.rustc_info) {
            collect(drive, c, ctx, out);
        }
    }
}

/// This many cargo target folders side by side are listed as one item.
pub const GROUP_TARGETS: usize = 3;

fn q(p: &Path) -> String {
    ps_quote(&p.display().to_string())
}

/// "today", "1 day ago", "12 days ago".
pub fn age(newest: u64, now: u64) -> String {
    if newest == 0 {
        return "no files".into();
    }
    match now.saturating_sub(newest) / 86_400 {
        0 => "today".into(),
        1 => "1 day ago".into(),
        d => format!("{d} days ago"),
    }
}

/// The biggest parts of a folder, for notes: "a 19.7 GB (changed 2026-12-13), b 6.2 GB (changed today)".
fn parts(n: &Node, ctx: &Ctx, count: usize) -> String {
    // Direct subfolders (already biggest first): names a person recognizes, such as "claude" or "AndroidEmulator".
    n.children
        .iter()
        .filter(|d| d.total_bytes > 0)
        .take(count)
        .map(|d| {
            let rel = d.name.clone();
            let when = if ctx.now.saturating_sub(d.newest) < 86_400 {
                "today".to_string()
            } else {
                date(d.newest)
            };
            format!("{rel} {} GB (changed {when})", gb(d.total_bytes))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn action(kind: &Kind, n: &Node, ctx: &Ctx) -> (String, String) {
    let p = &n.path;
    let remove = format!("Remove-Item -LiteralPath {} -Recurse -Force", q(p));
    let empty = format!(
        "Get-ChildItem -LiteralPath {} -Force | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue",
        q(p)
    );
    let s = |a: &str, b: String| (a.to_string(), b);
    match kind {
        Kind::RustTarget => (remove, "rebuilt by the next cargo build".into()),
        Kind::ModArchives => (
            remove,
            format!(
                "{} files; installed mods keep working, and reinstalling or updating the mod list downloads them again",
                crate::fmt::count(n.own_files)
            ),
        ),
        Kind::TaggedCache => (remove, "marked as a cache by the program that made it".into()),
        Kind::Worktree { orphan: true, .. } => (remove, "its repository no longer lists it".into()),
        Kind::Worktree { main: Some(main), .. } => (
            format!("git -C {} worktree remove {}", q(main), q(p)),
            "git refuses if it has uncommitted changes".into(),
        ),
        Kind::Worktree { .. } => (remove, String::new()),
        Kind::Temp => (empty, format!("files in use are skipped. Biggest parts: {}", parts(n, ctx, 3))),
        Kind::CargoCache => (remove, "crates download again on the next build".into()),
        Kind::NpmCache => s("npm cache clean --force", "packages download again when needed".into()),
        Kind::GradleCache | Kind::MavenRepo => (remove, "downloads again on the next build".into()),
        Kind::NugetCache => s(
            "dotnet nuget locals global-packages --clear",
            "packages download again on the next restore".into(),
        ),
        Kind::PipCache => s("pip cache purge", "packages download again when needed".into()),
        Kind::Models => (
            format!("explorer.exe {}", q(p)),
            "opens the folder; models download again when used".into(),
        ),
        Kind::ShaderCache => (
            empty,
            "the GPU driver rebuilds it; the first launch of each game loads slower once".into(),
        ),
        Kind::WallpaperEngine => {
            let top = crate::steam::biggest_wallpapers(n, 3)
                .into_iter()
                .map(|(t, b)| format!("{t} {} GB", gb(b)))
                .collect::<Vec<_>>()
                .join("; ");
            s(
                "In Wallpaper Engine: Installed tab, right-click a wallpaper, Unsubscribe",
                format!(
                    "{} wallpapers; deleted files come back from Steam. Biggest: {top}",
                    n.children.len()
                ),
            )
        }
        Kind::SteamDownload => {
            let note = match crate::steam::download(p) {
                Some(d) if d.to_download > 0 => format!(
                    "{}: {}% of a {} GB download done. Resume it or remove it from the queue in Steam's Downloads page",
                    d.name,
                    d.downloaded * 100 / d.to_download,
                    gb(d.to_download)
                ),
                Some(d) => format!("{}: resume it or remove it from the queue in Steam's Downloads page", d.name),
                None => format!("app {}: resume it or remove it from the queue in Steam's Downloads page", n.name),
            };
            ("Start-Process steam://open/downloads".into(), note)
        }
        Kind::RecycleBin => (
            format!(
                "Clear-RecycleBin -DriveLetter {} -Force",
                p.to_string_lossy().chars().next().unwrap_or('C')
            ),
            "deleted files waiting in the Recycle Bin; emptying it is permanent".into(),
        ),
        Kind::Installer | Kind::SteamGame | Kind::ContainerLayer => (remove, String::new()),
    }
}

/// Biggest first; ties by path, so the order never depends on which drive was typed first.
pub fn rank(items: &mut [Item]) {
    items.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
}
