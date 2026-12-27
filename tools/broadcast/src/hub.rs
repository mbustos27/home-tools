//! The hub registry (hub.toml): which claude.ai Project owns which folders.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The suffix of a folder that holds a repo's worktrees, such as `garden-app-wt`.
pub const WORKTREE_SUFFIX: &str = "-wt";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHub {
    /// Folder names are relative to this (relative to hub.toml's own folder). Default: the folder above it.
    root: Option<String>,
    /// Model for builder and reviewer sessions in project folders (the coordinator is not pinned).
    model: Option<String>,
    #[serde(default)]
    project: BTreeMap<String, RawProject>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProject {
    claude_ai: String,
    /// The project's folder in claude-project-kb; defaults to the project's key.
    kb: Option<String>,
    folders: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    /// The registry key, such as `office`.
    pub key: String,
    /// The claude.ai Project's name, such as `Local Office`.
    pub claude_ai: String,
    pub kb: String,
    /// Folder names as written in hub.toml, in order.
    pub folders: Vec<String>,
}

#[derive(Debug)]
pub struct Hub {
    pub path: PathBuf,
    pub root: PathBuf,
    pub model: Option<String>,
    pub projects: Vec<Project>,
}

/// One folder a project covers, as `status` and the writers see it.
#[derive(Debug, Clone, PartialEq)]
pub struct Folder {
    /// How it is shown: the name from hub.toml, or `<repo>-wt\<name>` for a worktree.
    pub name: String,
    pub path: PathBuf,
    /// A worktree follows its main repo: shown in status, never written.
    pub worktree: bool,
}

impl Hub {
    pub fn load(path: &Path) -> Result<Hub, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read the hub registry {}: {e}", path.display()))?;
        Hub::parse(&text, path)
    }

    /// No projects yet: what the window starts with before there is a registry file.
    pub fn none(path: PathBuf) -> Hub {
        Hub { root: path.parent().map(Path::to_path_buf).unwrap_or_default(), path, model: None, projects: Vec::new() }
    }

    pub fn parse(text: &str, path: &Path) -> Result<Hub, String> {
        let raw: RawHub = toml::from_str(text).map_err(|e| format!("{} is not a valid registry: {e}", path.display()))?;
        let base = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let root = match raw.root {
            Some(r) => base.join(r),
            None => base.join(".."),
        };
        let mut projects = Vec::new();
        for (key, p) in raw.project {
            if p.folders.is_empty() {
                return Err(format!("project \"{key}\" in {} has no folders", path.display()));
            }
            for f in &p.folders {
                // A leading separator or a drive prefix ("C:x") would make join() leave the registry root.
                if f.trim().is_empty()
                    || Path::new(f).is_absolute()
                    || f.starts_with(['/', '\\'])
                    || f.contains(':')
                    || f.split(['/', '\\']).any(|part| part == "..")
                {
                    return Err(format!("project \"{key}\": folder \"{f}\" must be a name under the registry root"));
                }
            }
            // Windows folder names ignore case, so "Office" and "office" are the same folder.
            let same = |a: &str, b: &str| a.trim_end_matches(['/', '\\']).eq_ignore_ascii_case(b.trim_end_matches(['/', '\\']));
            for (i, f) in p.folders.iter().enumerate() {
                if p.folders[..i].iter().any(|g| same(f, g)) {
                    return Err(format!("project \"{key}\" lists folder \"{f}\" twice"));
                }
            }
            if let Some(other) =
                projects.iter().find_map(|q: &Project| p.folders.iter().find(|f| q.folders.iter().any(|g| same(f, g))).map(|f| (q.key.clone(), f.clone())))
            {
                return Err(format!("folder \"{}\" is in both \"{}\" and \"{key}\"; a folder belongs to one project", other.1, other.0));
            }
            projects.push(Project { kb: p.kb.unwrap_or_else(|| key.clone()), key, claude_ai: p.claude_ai, folders: p.folders });
        }
        if projects.is_empty() {
            return Err(format!("{} lists no [project.<name>] tables", path.display()));
        }
        Ok(Hub { path: path.to_path_buf(), root, model: raw.model, projects })
    }

    pub fn project(&self, key: &str) -> Result<&Project, String> {
        let k = key.trim().to_lowercase();
        self.projects.iter().find(|p| p.key.to_lowercase() == k || p.claude_ai.to_lowercase() == k).ok_or_else(|| {
            let names: Vec<&str> = self.projects.iter().map(|p| p.key.as_str()).collect();
            format!("no project \"{key}\" in {}. Projects: {}.", self.path.display(), names.join(", "))
        })
    }

    /// The folders whose CLAUDE.md a `--to` write changes: the main repos, never worktrees.
    pub fn write_folders(&self, p: &Project) -> Vec<Folder> {
        p.folders.iter().filter(|f| !is_worktree_name(f)).map(|f| Folder { name: f.clone(), path: self.root.join(f), worktree: false }).collect()
    }

    /// Every folder status shows: each listed folder, then the worktrees under `<folder>-wt\`.
    pub fn status_folders(&self, p: &Project) -> Vec<Folder> {
        let mut out = Vec::new();
        for f in &p.folders {
            out.push(Folder { name: f.clone(), path: self.root.join(f), worktree: is_worktree_name(f) });
            if is_worktree_name(f) {
                continue;
            }
            let wt_name = format!("{f}{WORKTREE_SUFFIX}");
            let wt_dir = self.root.join(&wt_name);
            let Ok(entries) = std::fs::read_dir(&wt_dir) else { continue };
            let mut found: Vec<String> =
                entries.filter_map(Result::ok).filter(|e| e.path().join(".git").exists()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            found.sort();
            for name in found {
                out.push(Folder { name: format!("{wt_name}{}{name}", std::path::MAIN_SEPARATOR), path: wt_dir.join(&name), worktree: true });
            }
        }
        out
    }
}

fn is_worktree_name(f: &str) -> bool {
    f.split(['/', '\\']).next().is_some_and(|first| first.ends_with(WORKTREE_SUFFIX))
}

/// The registry file: `--hub`, else BROADCAST_HUB, else `%USERPROFILE%\.broadcast\hub.toml`.
pub fn default_hub_path() -> PathBuf {
    if let Some(p) = std::env::var_os("BROADCAST_HUB").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).unwrap_or_default();
    PathBuf::from(home).join(".broadcast").join("hub.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
model = "claude-sonnet-5-5"
[project.office]
claude_ai = "Local Office"
folders = ["office-site", "office-hub"]
[project.garden]
claude_ai = "Garden"
folders = ["garden-app", "garden-app-wt"]
"#;

    #[test]
    fn parses_projects_root_and_model() {
        let h = Hub::parse(SAMPLE, Path::new("/x/Dev/hub/hub.toml")).unwrap();
        assert_eq!(h.root, Path::new("/x/Dev/hub/.."));
        assert_eq!(h.model.as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(h.project("Local Office").unwrap().key, "office");
        assert_eq!(h.project("GARDEN").unwrap().kb, "garden");
        assert!(h.project("home").unwrap_err().contains("Projects: garden, office"));
        let n = h.project("garden").unwrap();
        assert_eq!(h.write_folders(n).len(), 1, "a -wt folder is never written");
    }

    #[test]
    fn refuses_shared_folders_escapes_and_unknown_keys() {
        let p = Path::new("hub.toml");
        let shared = "[project.a]\nclaude_ai=\"A\"\nfolders=[\"x\"]\n[project.b]\nclaude_ai=\"B\"\nfolders=[\"x\"]\n";
        assert!(Hub::parse(shared, p).unwrap_err().contains("belongs to one project"));
        assert!(Hub::parse("[project.a]\nclaude_ai=\"A\"\nfolders=[\"../up\"]\n", p).unwrap_err().contains("under the registry root"));
        assert!(Hub::parse("[project.a]\nclaude_ai=\"A\"\nfolder=[\"x\"]\n", p).is_err());
        assert!(Hub::parse("", p).unwrap_err().contains("no [project"));
    }

    #[test]
    fn refuses_rooted_drive_prefixed_and_case_duplicate_folders() {
        let p = Path::new("hub.toml");
        for bad in ["\\\\Windows", "/Windows", "C:x", "a:b"] {
            let text = format!("[project.a]\nclaude_ai=\"A\"\nfolders=['{bad}']\n");
            assert!(Hub::parse(&text, p).unwrap_err().contains("under the registry root"), "{bad}");
        }
        let cased = "[project.a]\nclaude_ai=\"A\"\nfolders=[\"Office\"]\n[project.b]\nclaude_ai=\"B\"\nfolders=[\"office\"]\n";
        assert!(Hub::parse(cased, p).unwrap_err().contains("belongs to one project"));
        let twice = "[project.a]\nclaude_ai=\"A\"\nfolders=[\"x\", \"X\"]\n";
        assert!(Hub::parse(twice, p).unwrap_err().contains("twice"));
    }
}
