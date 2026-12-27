//! `tools.toml`: every tool in the package, and the launcher settings made from it.
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const CATALOG: &str = include_str!("../tools.toml");
pub const LAUNCHER: &str = "launch-deck";

#[derive(Deserialize)]
struct File {
    tool: Vec<Tool>,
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

pub fn load() -> Vec<Tool> {
    toml::from_str::<File>(CATALOG).expect("tools.toml is checked by the tests").tool
}

pub fn exe(program: &str) -> String {
    format!("{program}{}", std::env::consts::EXE_SUFFIX)
}

/// The `[[tool]]` blocks for every tool whose programs are in `bin`.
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
        .filter_map(|t| {
            Some(Block {
                name: &t.name,
                about: &t.about,
                dir: dir.clone(),
                launcher: t.launcher.as_ref()?,
            })
        })
        .collect::<Vec<_>>();
    if tool.is_empty() {
        return String::new();
    }
    toml::to_string(&Blocks { tool }).expect("plain values")
}
