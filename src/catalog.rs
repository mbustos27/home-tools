//! `tools.toml`: every tool in the package, and the launcher settings made from it.
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const CATALOG: &str = include_str!("../tools.toml");
pub const LAUNCHER: &str = "launch-deck";

#[derive(Deserialize)]
struct File {
    tool: Vec<Tool>,
    #[serde(default)]
    part: Vec<Part>,
}

/// A folder in `tools/`: what is copied from it, built in it and shipped.
#[derive(Debug, Clone)]
pub struct Folder {
    pub folder: String,
    pub source: Option<String>,
    pub krate: Option<String>,
    pub programs: Vec<String>,
    pub extra: Vec<String>,
    pub leave_out: Vec<String>,
}

/// Source that a tool is built from, kept in a folder of its own. It is not a tool in the list.
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub folder: String,
    /// The folder of the tool it belongs to.
    pub of: String,
    pub source: Option<String>,
    #[serde(rename = "crate")]
    pub krate: Option<String>,
    /// Programs it still ships, beside the tool's own.
    #[serde(default)]
    pub programs: Vec<String>,
    #[serde(default)]
    pub extra: Vec<String>,
    #[serde(default)]
    pub leave_out: Vec<String>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub name: String,
    pub folder: String,
    /// The folder it is copied from, when that has another name.
    pub source: Option<String>,
    pub group: String,
    pub about: String,
    pub programs: Vec<String>,
    /// Where its Cargo.toml is, when not at the top.
    #[serde(rename = "crate")]
    pub krate: Option<String>,
    /// Folders that ship beside the programs.
    #[serde(default)]
    pub extra: Vec<String>,
    /// Paths the copy leaves out, on top of the ones every tool leaves out.
    #[serde(default)]
    pub leave_out: Vec<String>,
    pub note: Option<String>,
    pub launcher: Option<Launcher>,
    /// More launcher entries that run its programs, such as a second list of what is due.
    #[serde(default)]
    pub also: Vec<Also>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Also {
    pub name: String,
    pub about: String,
    pub launcher: Launcher,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Launcher {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opens_itself: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep_running: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wait_seconds: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub today: Option<Vec<String>>,
}

fn file() -> File {
    toml::from_str(CATALOG).expect("tools.toml is checked by the tests")
}

/// The tools, each with the programs of its parts.
pub fn load() -> Vec<Tool> {
    let File { mut tool, part } = file();
    for p in part {
        if let Some(t) = tool.iter_mut().find(|t| t.folder == p.of) {
            t.programs.extend(p.programs);
        }
    }
    tool
}

#[cfg(test)]
pub fn parts() -> Vec<Part> {
    file().part
}

/// Every folder in `tools/`. A name picks a tool with its parts, or one part.
pub fn folders(names: &[&str]) -> Vec<Folder> {
    let File { tool, part } = file();
    let wanted = |n: &str| names.is_empty() || names.contains(&n);
    let tools = tool.into_iter().filter(|t| wanted(&t.folder)).map(|t| Folder {
        folder: t.folder,
        source: t.source,
        krate: t.krate,
        programs: t.programs,
        extra: t.extra,
        leave_out: t.leave_out,
    });
    let parts = part.into_iter().filter(|p| wanted(&p.folder) || wanted(&p.of)).map(|p| Folder {
        folder: p.folder,
        source: p.source,
        krate: p.krate,
        programs: p.programs,
        extra: p.extra,
        leave_out: p.leave_out,
    });
    tools.chain(parts).collect()
}

pub fn exe(program: &str) -> String {
    format!("{program}{}", std::env::consts::EXE_SUFFIX)
}

/// The `[[tool]]` blocks for every tool whose programs are in `bin`.
/// The program that shows tools' pages in a window of their own. It is built from `setup`.
pub const APP: &str = "home-tools-app.exe";

/// The setting that makes Launch Deck show pages with it. It belongs above the first `[[tool]]`. Empty when the program is not there.
pub fn show_line(bin: &Path) -> String {
    let app = bin.join(APP);
    if app.is_file() {
        format!("show_with = [\"{}\", \"page\"]\n", app.display().to_string().replace('\\', "/"))
    } else {
        String::new()
    }
}

/// Launch Deck's whole settings file. `by` is who writes it.
pub fn launcher_settings(tools: &[Tool], bin: &Path, by: &str) -> String {
    format!(
        "# Launch Deck settings, written by {by}. Every setting is explained in Launch Deck's README.\n# This file is left alone once it is changed.\nhotkey = \"Alt+Space\"\ntoday = true\n{}\n{}",
        show_line(bin),
        launcher_blocks(tools, bin)
    )
}

pub fn launcher_blocks(tools: &[Tool], bin: &Path) -> String {
    #[derive(Serialize)]
    struct Block<'a> {
        name: &'a str,
        about: &'a str,
        dir: String,
        #[serde(flatten)]
        launcher: &'a Launcher,
    }
    #[derive(Serialize)]
    struct Blocks<'a> {
        tool: Vec<Block<'a>>,
    }
    let dir = bin.display().to_string().replace('\\', "/");
    let tool = tools
        .iter()
        .filter(|t| t.programs.iter().all(|p| bin.join(exe(p)).is_file()))
        .flat_map(|t| {
            let own = t.launcher.as_ref().map(|l| (&t.name, &t.about, l));
            own.into_iter().chain(t.also.iter().map(|a| (&a.name, &a.about, &a.launcher)))
        })
        .map(|(name, about, launcher)| Block {
            name,
            about,
            dir: dir.clone(),
            launcher,
        })
        .collect::<Vec<_>>();
    if tool.is_empty() {
        return String::new();
    }
    toml::to_string(&Blocks { tool }).expect("plain values")
}
