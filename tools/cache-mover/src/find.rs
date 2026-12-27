//! Which folders can be moved: space-hunter's recognizers, narrowed to caches that programs
//! rebuild or download again, plus game launcher caches.

use space_hunter::kinds::{classify, Ctx, Kind};
use space_hunter::scan::Node;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum How {
    /// Moved, and a junction left at the old path.
    Junction,
    /// The user's temp folder: TEMP and TMP are pointed at the new folder.
    TempVars,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub path: PathBuf,
    pub kind: &'static str,
    pub how: How,
    pub bytes: u64,
    pub files: u64,
    pub newest: u64,
}

/// Places used to recognize launcher caches, from the environment.
#[derive(Debug, Clone)]
pub struct Places {
    pub ctx: Ctx,
    pub program_data: PathBuf,
}

impl Places {
    pub fn from_env() -> Places {
        let pd = std::env::var_os("PROGRAMDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        Places {
            ctx: Ctx::from_env(),
            program_data: pd,
        }
    }
}

/// What a folder is and how it would move, or None when cache-mover leaves it alone.
pub fn movable(n: &Node, p: &Places) -> Option<(&'static str, How)> {
    if let Some(k) = classify(n, &p.ctx) {
        return match k {
            Kind::Temp if crate::same(&n.path, &p.ctx.temp) => Some(("temp files", How::TempVars)),
            Kind::RustTarget
            | Kind::TaggedCache
            | Kind::CargoCache
            | Kind::NpmCache
            | Kind::GradleCache
            | Kind::MavenRepo
            | Kind::NugetCache
            | Kind::PipCache
            | Kind::Models
            | Kind::ShaderCache
            | Kind::ModArchives => Some((k.label(), How::Junction)),
            // Windows' own temp, games, Steam-managed folders, worktrees, the Recycle Bin, installers: left alone.
            _ => None,
        };
    }
    launcher(&n.path, p).map(|k| (k, How::Junction))
}

fn launcher(path: &Path, p: &Places) -> Option<&'static str> {
    let l = &p.ctx.local;
    let exact = [
        (
            p.program_data.join(r"Epic\EpicGamesLauncher\VaultCache"),
            "Epic launcher download cache",
        ),
        (l.join(r"Steam\htmlcache"), "Steam web cache"),
    ];
    if let Some((_, k)) = exact.iter().find(|(e, _)| crate::same(path, e)) {
        return Some(k);
    }
    let parent = path.parent()?;
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    (crate::same(parent, &l.join(r"EpicGamesLauncher\Saved")) && name.starts_with("webcache")).then_some("Epic launcher web cache")
}

/// Every movable folder under `root`, biggest first. A recognized folder is one item; its insides
/// are not listed again. Folders under `skip` (where earlier moves put things) are left out.
pub fn candidates(root: &Node, p: &Places, skip: &[PathBuf]) -> Vec<Candidate> {
    let mut out = Vec::new();
    collect(root, p, skip, &mut out);
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    out
}

fn collect(n: &Node, p: &Places, skip: &[PathBuf], out: &mut Vec<Candidate>) {
    if skip.iter().any(|s| crate::inside(&n.path, s)) {
        return;
    }
    if let Some((kind, how)) = movable(n, p) {
        if n.total_bytes > 0 {
            out.push(Candidate {
                path: n.path.clone(),
                kind,
                how,
                bytes: n.total_bytes,
                files: n.total_files,
                newest: n.newest,
            });
        }
        return;
    }
    for c in &n.children {
        collect(c, p, skip, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use space_hunter::scan::Markers;

    fn node(path: &str, bytes: u64, children: Vec<Node>) -> Node {
        let path = PathBuf::from(path);
        Node {
            name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            path,
            depth: 0,
            own_bytes: bytes,
            own_files: 1,
            total_bytes: bytes + children.iter().map(|c| c.total_bytes).sum::<u64>(),
            total_files: 1 + children.iter().map(|c| c.total_files).sum::<u64>(),
            newest: 0,
            unreadable: false,
            markers: Markers::default(),
            files: vec![],
            exts: vec![],
            children,
        }
    }

    fn places() -> Places {
        Places {
            ctx: Ctx::at(Path::new(r"C:\Users\pat"), 1_797_379_200),
            program_data: PathBuf::from(r"C:\ProgramData"),
        }
    }

    #[test]
    fn caches_temp_and_launchers_but_not_games_or_windows_temp() {
        let p = places();
        let mut target = node(r"C:\Users\pat\Dev\app\target", 50, vec![]);
        target.markers.rustc_info = true;
        let mut moved = node(r"D:\cache-mover\C\Users\pat\Dev\other\target", 70, vec![]);
        moved.markers.rustc_info = true;
        let tree = node(
            r"C:\",
            1,
            vec![
                node(r"C:\Users\pat\.nuget\packages", 40, vec![]),
                node(r"C:\Users\pat\AppData\Local\Temp", 30, vec![]),
                node(r"C:\Windows\Temp", 90, vec![]),
                node(r"C:\ProgramData\Epic\EpicGamesLauncher\VaultCache", 20, vec![]),
                node(r"C:\Users\pat\AppData\Local\EpicGamesLauncher\Saved\webcache_4430", 5, vec![]),
                node(r"C:\Steam\steamapps\common\Some Game", 99, vec![]),
                node(r"C:\Users\pat\Dev\app", 1, vec![target]),
                node(r"D:\cache-mover", 0, vec![moved]),
            ],
        );
        let skip = vec![PathBuf::from(r"d:\CACHE-MOVER")];
        let c = candidates(&tree, &p, &skip);
        let got: Vec<(&str, &str, How)> = c.iter().map(|c| (c.path.to_str().unwrap(), c.kind, c.how)).collect();
        assert_eq!(
            got,
            vec![
                (r"C:\Users\pat\Dev\app\target", "Rust build output", How::Junction),
                (r"C:\Users\pat\.nuget\packages", "NuGet cache", How::Junction),
                (r"C:\Users\pat\AppData\Local\Temp", "temp files", How::TempVars),
                (
                    r"C:\ProgramData\Epic\EpicGamesLauncher\VaultCache",
                    "Epic launcher download cache",
                    How::Junction
                ),
                (
                    r"C:\Users\pat\AppData\Local\EpicGamesLauncher\Saved\webcache_4430",
                    "Epic launcher web cache",
                    How::Junction
                ),
            ]
        );
    }
}
