//! `library-app`: the offline library as a native window. Browse what is on the drive, and read the ZIMs in it (Wikipedia and the other wikis) inside the app, with no other program.
//! Read-only on the library: it lists files, reads the manifest and opens files for reading, and never writes there. It writes two things elsewhere: the PNG named by `--screenshot`, which must end
//! in `.png` and may not be inside the library, and a copy in the temp folder of a PDF the person clicks, which it hands to Windows to open.
//!
//! Options (all optional): `--root DIR` (default `LIBRARY_ROOT` or `C:\library`), `--shelves CSV`, `--shelf-titles CSV` (defaults are built in), `--theme light|dark`, and for screenshots and
//! shortcuts `--screenshot PNG`, `--size WxH`, `--tab library|read`, `--select PATH`, `--query TEXT`, `--shelf ID`, `--state KEY`, `--basis KEY`, `--sort NAME`, `--open-zim PATH`, `--page PATH`,
//! `--search TEXT`. `--open-zim` names a held ZIM inside the root as the manifest spells it (`zim/name.zim`); `--page` and `--search` are used only with it.
mod app;
mod documents;
mod html;
mod page_view;
mod reader;
mod theme;
mod zim_archive;

use app::{App, Config, Startup, Tab};
use eframe::egui;
use library_core::browse::Sort;
use library_core::{shelf, titles};
use std::path::{Path, PathBuf};

const STARTER_SHELVES: &str = include_str!("../../../shelves/starter.csv");
const STARTER_TITLES: &str = include_str!("../../../shelves/titles.csv");

fn usage(why: &str) -> ! {
    eprintln!(
        "{why}\nusage: library-app [--root DIR] [--shelves CSV] [--shelf-titles CSV] [--theme light|dark] [--screenshot PNG] [--size WxH] [--tab library|read] [--select PATH] [--query TEXT] [--shelf ID] [--state KEY] [--basis KEY] [--sort shelf|size|name|added|flagged] [--open-zim PATH] [--page PATH] [--search TEXT]"
    );
    std::process::exit(2);
}

/// Why the screenshot may not be written to `shot`, if it may not: only a `.png` file outside the library root is written (an existing picture is replaced; no other file is touched).
fn screenshot_problem(root: &Path, shot: &Path) -> Option<String> {
    if shot.extension().and_then(|e| e.to_str()).is_none_or(|e| !e.eq_ignore_ascii_case("png")) {
        return Some(format!("--screenshot {} must be a file name ending in .png", shot.display()));
    }
    let parent = shot.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    if library_sys::inside(root, parent).ok().flatten().is_some() {
        return Some(format!("--screenshot {} is inside the library; the app never writes there", shot.display()));
    }
    None
}

fn read_text(path: &Path, what: &str) -> String {
    match std::fs::read_to_string(path) {
        Ok(t) => t.strip_prefix('\u{feff}').map(str::to_string).unwrap_or(t),
        Err(e) => {
            eprintln!("could not read the {what} {}: {e}", path.display());
            std::process::exit(4);
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut root: Option<PathBuf> = None;
    let mut shelves_path: Option<PathBuf> = None;
    let mut titles_path: Option<PathBuf> = None;
    let mut theme: Option<egui::Theme> = None;
    let mut size = [1280.0f32, 860.0];
    let mut startup = Startup::default();
    while let Some(a) = args.next() {
        let mut value = |name: &str| args.next().unwrap_or_else(|| usage(&format!("{name} needs a value")));
        match a.as_str() {
            "--root" => root = Some(PathBuf::from(value("--root"))),
            "--shelves" => shelves_path = Some(PathBuf::from(value("--shelves"))),
            "--shelf-titles" => titles_path = Some(PathBuf::from(value("--shelf-titles"))),
            "--theme" => {
                theme = Some(match value("--theme").as_str() {
                    "light" => egui::Theme::Light,
                    "dark" => egui::Theme::Dark,
                    other => usage(&format!("--theme is light or dark, not {other:?}")),
                })
            }
            "--screenshot" => startup.screenshot = Some(PathBuf::from(value("--screenshot"))),
            "--size" => {
                let v = value("--size");
                let parsed = v.split_once('x').and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?]));
                size = parsed.unwrap_or_else(|| usage("--size is WIDTHxHEIGHT, for example 1280x860"));
            }
            "--tab" => {
                startup.tab = Some(match value("--tab").as_str() {
                    "library" => Tab::Library,
                    "read" => Tab::Read,
                    other => usage(&format!("--tab is library or read, not {other:?}")),
                })
            }
            "--select" => startup.select = Some(value("--select")),
            "--query" => startup.query = Some(value("--query")),
            "--shelf" => startup.shelf = Some(value("--shelf")),
            "--state" => startup.state = Some(value("--state")),
            "--basis" => startup.basis = Some(value("--basis")),
            "--sort" => {
                startup.sort = Some(match value("--sort").as_str() {
                    "shelf" => Sort::Shelf,
                    "size" => Sort::Size,
                    "name" => Sort::Name,
                    "added" => Sort::Added,
                    "flagged" => Sort::Flagged,
                    other => usage(&format!("--sort is shelf, size, name, added or flagged, not {other:?}")),
                })
            }
            "--open-zim" => startup.open_zim = Some(value("--open-zim")),
            "--page" => startup.page = Some(value("--page")),
            "--search" => startup.search = Some(value("--search")),
            "-h" | "--help" => usage("The offline library as a native window."),
            other => usage(&format!("unknown option {other}")),
        }
    }
    // a page or a title search is for the ZIM `--open-zim` names; without one they would land on whatever ZIM the person opens first
    if startup.open_zim.is_none() && (startup.page.is_some() || startup.search.is_some()) {
        eprintln!("--page and --search are used only with --open-zim; they were ignored.");
        startup.page = None;
        startup.search = None;
    }
    let root = root.or_else(|| std::env::var_os("LIBRARY_ROOT").map(PathBuf::from)).unwrap_or_else(|| PathBuf::from(r"C:\library"));
    if let Some(why) = startup.screenshot.as_deref().and_then(|shot| screenshot_problem(&root, shot)) {
        usage(&why);
    }
    let shelves_text = shelves_path.as_deref().map_or_else(|| STARTER_SHELVES.to_string(), |p| read_text(p, "shelf list"));
    let shelves = shelf::parse(&shelves_text).unwrap_or_else(|problems| {
        eprintln!("the shelf list has problems and was not used:");
        for p in problems {
            eprintln!("  line {}: {}", p.line, p.why);
        }
        std::process::exit(4);
    });
    let titles_text = titles_path.as_deref().map_or_else(|| STARTER_TITLES.to_string(), |p| read_text(p, "shelf titles"));
    let titles = titles::parse(&titles_text).unwrap_or_else(|problems| {
        eprintln!("the shelf titles have problems and were not used:");
        for p in problems {
            eprintln!("  line {}: {}", p.line, p.why);
        }
        std::process::exit(4);
    });
    let cfg = Config { root, shelves: Some(shelves), titles };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Offline library").with_inner_size(size).with_min_inner_size([760.0, 520.0]),
        ..Default::default()
    };
    let result = eframe::run_native(
        "Offline library",
        options,
        Box::new(move |cc| {
            if let Some(t) = theme {
                cc.egui_ctx.set_theme(t);
            }
            Ok(Box::new(App::new(cc, cfg, startup)))
        }),
    );
    if let Err(e) = result {
        eprintln!("the window could not start: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screenshot_is_a_png_outside_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("library");
        let out = dir.path().join("shots");
        std::fs::create_dir_all(root.join("zim")).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(root.join("manifest.csv"), "x").unwrap();
        assert_eq!(screenshot_problem(&root, &out.join("a.png")), None);
        assert_eq!(screenshot_problem(&root, &out.join("A.PNG")), None);
        for bad in [root.join("manifest.csv"), root.join("zim").join("w.zim"), out.join("notes.txt"), out.join("noextension"), out.join("a.png.csv")] {
            assert!(screenshot_problem(&root, &bad).is_some(), "{}", bad.display());
        }
        // a .png inside the library, spelled with a dot-dot out of the shots folder and back in, is still inside
        assert!(screenshot_problem(&root, &out.join("..").join("library").join("a.png")).is_some());
        assert!(screenshot_problem(&root, &root.join("a.png")).is_some());
    }
}
