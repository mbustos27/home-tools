//! home-tools: lists the tools in this package and opens them through Launch Deck.
//! `build` and `sync` are for the person who maintains the package.
mod catalog;
mod sync;

use catalog::{Folder, LAUNCHER, Tool, exe};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const HELP: &str = "home-tools: small local tools for Windows, in one folder

  home-tools                 list the tools
  home-tools start           open Launch Deck with every tool in it
  home-tools config          print the Launch Deck settings for this folder

To make the package (run in its source folder):
  home-tools build [NAME..] [--fast]   build into dist\\ (--fast: unoptimized)
  home-tools sync  [NAME..]            copy the tools' newest commits into tools\\";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let names: Vec<&str> = args.iter().skip(1).map(String::as_str).filter(|a| !a.starts_with("--")).collect();
    let fast = args.iter().any(|a| a == "--fast");
    let done = match args.first().map(String::as_str) {
        None | Some("list") => {
            print!("{}", list(&catalog::load(), &bin_dir()));
            Ok(())
        }
        Some("start") => start(),
        Some("config") => {
            let bin = bin_dir();
            println!("{}\n{}", catalog::show_line(&bin), catalog::launcher_blocks(&catalog::load(), &bin));
            Ok(())
        }
        Some("build") => pick(&names).and_then(|t| build(&t, fast)),
        Some("sync") => pick(&names).and_then(|t| sync::run(&t)),
        Some("help" | "--help" | "-h") => {
            println!("{HELP}");
            Ok(())
        }
        Some("--version" | "-V") => {
            println!("home-tools {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(other) => Err(format!("no command \"{other}\"\n\n{HELP}")),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("home-tools: {e}");
            ExitCode::from(2)
        }
    }
}

/// The programs sit beside this one.
fn bin_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default()
}

fn pick(names: &[&str]) -> Result<Vec<Folder>, String> {
    let all = catalog::folders(&[]);
    if let Some(n) = names.iter().find(|n| !all.iter().any(|t| t.folder == **n)) {
        let known: Vec<_> = all.iter().map(|t| t.folder.as_str()).collect();
        return Err(format!("no tool \"{n}\". Tools: {}", known.join(", ")));
    }
    Ok(catalog::folders(names))
}

fn list(tools: &[Tool], bin: &Path) -> String {
    let mut out = String::new();
    let mut group = "";
    for t in tools {
        if t.group != group {
            group = &t.group;
            out += &format!("\n{}\n", group.to_uppercase());
        }
        let missing = if t.programs.iter().all(|p| bin.join(exe(p)).is_file()) {
            ""
        } else {
            "  (not in this folder)"
        };
        out += &format!("  {:<21} {}{missing}\n", t.name, t.about);
        out += &format!(
            "  {:<21} {}\n",
            "",
            t.programs.iter().map(|p| exe(p)).collect::<Vec<_>>().join(", ")
        );
        if let Some(n) = &t.note {
            out += &format!("  {:<21} {n}\n", "");
        }
    }
    out + "\nhome-tools start opens them all from one search box (Alt+Space).\n"
}

fn launcher_config() -> PathBuf {
    let home = std::env::var_os("LAUNCH_DECK_HOME").map(PathBuf::from);
    home.unwrap_or_else(|| user_home().join(".launch-deck")).join("config.toml")
}

pub fn user_home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn start() -> Result<(), String> {
    let bin = bin_dir();
    let deck = bin.join(exe(LAUNCHER));
    if !deck.is_file() {
        return Err(format!("{} is not in this folder", exe(LAUNCHER)));
    }
    let config = launcher_config();
    if write_new_config(&config, &catalog::load(), &bin)? {
        println!("Wrote {}", config.display());
    } else {
        println!("{} is already there and was left as it is.", config.display());
        println!("`home-tools config` prints the blocks for these tools.");
    }
    Command::new(&deck).spawn().map_err(|e| format!("{}: {e}", deck.display()))?;
    println!("Launch Deck is open. Alt+Space opens and closes it.");
    Ok(())
}

/// Settings someone already has are never changed: `create_new` fails if the file is there.
fn write_new_config(path: &Path, tools: &[Tool], bin: &Path) -> Result<bool, String> {
    let say = |e: std::io::Error| format!("{}: {e}", path.display());
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).map_err(say)?;
    let text = catalog::launcher_settings(tools, bin, "home-tools");
    match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut f) => std::io::Write::write_all(&mut f, text.as_bytes()).map(|()| true).map_err(say),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(say(e)),
    }
}

fn build(folders: &[Folder], fast: bool) -> Result<(), String> {
    if !Path::new("tools.toml").is_file() {
        return Err("run build in the package's source folder".into());
    }
    let here = std::env::current_dir().map_err(|e| e.to_string())?;
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| here.join("target"), PathBuf::from);
    let (profile, dist) = (if fast { "debug" } else { "release" }, here.join("dist"));
    std::fs::create_dir_all(&dist).map_err(|e| e.to_string())?;
    for t in folders {
        for x in &t.extra {
            copy_dir(&here.join("tools").join(&t.folder).join(x), &dist.join(format!("{}-{x}", t.folder)))?;
        }
        if t.programs.is_empty() {
            continue;
        }
        println!("== {}", t.folder);
        let mut c = Command::new("cargo");
        c.args(["build", "--locked", "--manifest-path"]).arg(
            here.join("tools")
                .join(&t.folder)
                .join(t.krate.as_deref().unwrap_or(""))
                .join("Cargo.toml"),
        );
        c.arg("--target-dir").arg(&target);
        for p in &t.programs {
            c.args(["--bin", p]);
        }
        if !fast {
            c.arg("--release");
        }
        if !c.status().map_err(|e| format!("cargo: {e}"))?.success() {
            return Err(format!("{} did not build", t.folder));
        }
        for p in &t.programs {
            let from = target.join(profile).join(exe(p));
            std::fs::copy(&from, dist.join(exe(p))).map_err(|e| format!("{}: {e}", from.display()))?;
        }
    }
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    if me.parent() != Some(&dist) {
        std::fs::copy(&me, dist.join(exe("home-tools"))).map_err(|e| e.to_string())?;
    }
    // The program that shows the tools' windows.
    println!("== setup");
    let mut c = Command::new("cargo");
    c.args(["build", "--locked", "--manifest-path"])
        .arg(here.join("setup").join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target);
    if !fast {
        c.arg("--release");
    }
    if !c.status().map_err(|e| format!("cargo: {e}"))?.success() {
        return Err("setup did not build".into());
    }
    let from = target.join(profile).join(exe("home-tools-setup"));
    std::fs::copy(&from, dist.join(catalog::APP)).map_err(|e| format!("{}: {e}", from.display()))?;
    println!("Built into {}", dist.display());
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    let say = |e: std::io::Error| format!("{}: {e}", from.display());
    std::fs::create_dir_all(to).map_err(say)?;
    for e in std::fs::read_dir(from).map_err(say)? {
        let e = e.map_err(say)?;
        if e.file_type().map_err(say)?.is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()))?;
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).map_err(say)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
