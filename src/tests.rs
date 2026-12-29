use super::*;
use std::collections::HashSet;

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("home-tools-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn names_programs_and_ports_are_used_once() {
    let tools = catalog::load();
    let (mut seen, mut ports) = (HashSet::new(), HashSet::new());
    for t in &tools {
        assert!(seen.insert(t.folder.clone()), "{} twice", t.folder);
        for p in &t.programs {
            assert!(seen.insert(format!("{p}.exe")), "{p} twice");
        }
        for l in t.launcher.iter().chain(t.also.iter().map(|a| &a.launcher)) {
            assert!(l.port.is_none_or(|p| ports.insert(p)), "{}: port used twice", t.name);
            for r in l.run.iter().chain(&l.today) {
                assert!(
                    t.programs.iter().any(|p| r[0] == format!("{p}.exe")),
                    "{}: {} is not its program",
                    t.name,
                    r[0]
                );
            }
        }
    }
}

#[test]
fn every_folder_in_the_catalog_has_its_source_here_and_the_other_way_round() {
    let folders = catalog::folders(&[]);
    for t in &folders {
        let dir = Path::new("tools").join(&t.folder);
        assert!(
            dir.join(t.krate.as_deref().unwrap_or("")).join("Cargo.toml").is_file(),
            "{} has no source",
            t.folder
        );
        for x in &t.extra {
            assert!(dir.join(x).is_dir(), "{}: no {x} folder", t.folder);
        }
    }
    for e in std::fs::read_dir("tools").unwrap() {
        let name = e.unwrap().file_name().into_string().unwrap();
        assert!(folders.iter().any(|t| t.folder == name), "tools/{name} is not in tools.toml");
    }
}

#[test]
fn a_part_belongs_to_a_tool_and_comes_with_it() {
    let tools = catalog::load();
    for p in catalog::parts() {
        assert!(tools.iter().any(|t| t.folder == p.of), "{}: no tool {}", p.folder, p.of);
        assert!(!tools.iter().any(|t| t.folder == p.folder), "{} is a tool as well", p.folder);
    }
    let shop: Vec<_> = catalog::folders(&["shop-hub"]).into_iter().map(|f| f.folder).collect();
    assert!(shop.len() > 1 && shop.contains(&"buy-check".to_string()), "{shop:?}");
    let shop = tools.iter().find(|t| t.folder == "shop-hub").unwrap();
    assert!(shop.programs.contains(&"buy-check-bg".to_string()));
}

#[test]
fn the_launcher_only_gets_tools_that_are_there() {
    let bin = temp("blocks");
    std::fs::write(bin.join(exe("peek")), "").unwrap();
    std::fs::write(bin.join(exe("meds")), "").unwrap(); // one of three programs: not complete
    let text = catalog::launcher_blocks(&catalog::load(), &bin);
    let v: toml::Table = toml::from_str(&text).unwrap();
    let t = v["tool"].as_array().unwrap();
    assert_eq!(t.len(), 1, "{text}");
    assert_eq!((t[0]["name"].as_str(), t[0]["port"].as_integer()), (Some("Budget"), Some(8793)));
}

#[test]
fn launch_deck_shows_pages_with_our_window_only_when_it_is_there() {
    let bin = std::env::temp_dir().join(format!("home-tools-show-{}", std::process::id()));
    std::fs::create_dir_all(&bin).unwrap();
    let read = || toml::from_str::<toml::Table>(&catalog::launcher_settings(&catalog::load(), &bin, "a test")).unwrap();
    assert!(!read().contains_key("show_with"));
    for t in catalog::load() {
        for p in &t.programs {
            std::fs::write(bin.join(catalog::exe(p)), "").unwrap();
        }
    }
    std::fs::write(bin.join(catalog::APP), "").unwrap();
    let t = read();
    assert!(t["show_with"][0].as_str().unwrap().ends_with("/home-tools-app.exe") && t["show_with"][1].as_str() == Some("page"));
    assert!(t["tool"].as_array().unwrap().iter().all(|t| t.get("show_with").is_none()));
    std::fs::remove_dir_all(&bin).unwrap();
}

#[test]
fn settings_that_are_already_there_are_left_alone() {
    let dir = temp("config");
    let file = dir.join("deck").join("config.toml");
    assert!(write_new_config(&file, &catalog::load(), &dir).unwrap());
    std::fs::write(&file, "mine").unwrap();
    assert!(!write_new_config(&file, &catalog::load(), &dir).unwrap());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");
}

#[test]
fn a_line_with_a_personal_word_is_found_in_any_case_and_a_public_name_passes() {
    let r = sync::rules("from = 'x'\nmust_not_ship = ['Pat']\nallowed = ['pat-tools']");
    assert_eq!(
        sync::must_stay("ok\nC:/Users/PAT/x\ngithub.com/pat-tools/a\npat-tools by pat", &r).collect::<Vec<_>>(),
        [2, 4]
    );
}

#[test]
fn left_out_paths_match_whole_names() {
    assert!(sync::matches("docs/research", "docs/research/a.md") && sync::matches("PLAN*", "PLAN-B.md"));
    assert!(!sync::matches("tools", "tools.rs") && !sync::matches("tools", "src/tools/a.rs"));
}

#[test]
fn links_to_files_that_were_left_out_become_text() {
    let md = "See [the plan](docs/PLAN.md), [use](docs/USE.md#top), [web](https://a.example/x) and [below](#b).";
    assert_eq!(
        sync::unlink(md, |p| p == "docs/USE.md"),
        "See the plan, [use](docs/USE.md#top), [web](https://a.example/x) and [below](#b)."
    );
    assert_eq!(
        sync::unlink("[![ci](../badge.svg)](../ci.yml)\nText ![s](a.png)", |p| p == "a.png"),
        "\nText ![s](a.png)"
    );
}

#[test]
fn the_readme_lists_every_tool_and_counts_them() {
    let (tools, readme) = (catalog::load(), include_str!("../README.md"));
    assert!(readme.contains(&format!("**{} small tools", tools.len())));
    for t in &tools {
        assert!(
            readme.contains(&format!("### [{}](tools/{})\n\n**{}**", t.name, t.folder, t.about)),
            "{} is missing or worded differently",
            t.name
        );
    }
}

/// The page Claude reads: every tool is on it under its name, each command in it is a program we ship, and its links lead somewhere.
#[test]
fn the_claude_page_matches_the_tools() {
    let (tools, page) = (catalog::load(), include_str!("../CLAUDE_SETUP.md"));
    for t in &tools {
        assert!(page.contains(&format!("\n### {}\n", t.name)), "no part for {}", t.name);
        let row = page
            .lines()
            .any(|l| l.starts_with("| ") && l.contains(&format!("{} (`{}`)", t.name, t.folder)));
        assert!(row, "{} is in no set", t.folder);
    }
    let usage = page.split("\n## 4.").nth(1).unwrap().split("\n## 5.").next().unwrap();
    let mut commands = 0;
    for block in usage.split("```powershell\n").skip(1) {
        for line in block.split("```").next().unwrap().lines() {
            let program = line.split(' ').next().unwrap();
            assert!(tools.iter().any(|t| t.programs.iter().any(|p| p == program)), "{line}");
            commands += 1;
        }
    }
    assert!(commands > 40);
    for link in page.split("](").skip(1).map(|l| l.split(')').next().unwrap()) {
        assert!(link.starts_with("https://") || std::path::Path::new(link).exists(), "{link}");
    }
}
