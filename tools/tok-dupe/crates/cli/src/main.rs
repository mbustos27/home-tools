//! tok: turns a TikTok link, share text, caption or screenshot into AliExpress and Temu searches.

mod gather;
mod prompt;
mod ui;

use clap::{Parser, Subcommand};
use gather::{data_dir, gather};
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use tok_core::offers::{Pending, ProductSearch};
use tok_core::report;

#[derive(Parser)]
#[command(name = "tok", version, about = "Turns a TikTok link, share text, caption or screenshot into AliExpress and Temu searches.",
    after_help = "Data folder: TOK_DUPE_HOME, or .tok-dupe in your home folder. Add your own slang, brands and product nouns in words.json there.")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Read share text, a caption, product links, words or screenshot files, and show the searches.
    Find {
        /// Links, words and image files, in any order.
        #[arg(required = true)]
        input: Vec<String>,
        /// Open search 1, 2 or 3 on AliExpress and Temu, and skip the questions.
        #[arg(long, value_name = "N")]
        open: Option<usize>,
    },
    /// Paste share text, a caption, comments or screenshot paths, one or more lines. An empty line finishes.
    Paste,
    /// Open the window at http://127.0.0.1:8792/ (Ctrl+C or the window's Close button stops it).
    Ui {
        #[arg(long, default_value_t = ui::PORT)]
        port: u16,
        /// Start the window without opening the browser.
        #[arg(long)]
        no_open: bool,
    },
}

fn main() {
    let cli = Cli::parse();
    let code = match cli.cmd {
        Cmd::Find { input, open } => {
            let (text, images) = split_images(&input);
            run(&text, &images, open)
        }
        Cmd::Paste => {
            let stdin = std::io::stdin();
            if stdin.is_terminal() {
                println!("Paste share text, a caption, comments or screenshot paths. An empty line finishes.");
            }
            let lines = read_until_blank(&mut stdin.lock());
            let (text, images) = split_images(&lines);
            if text.trim().is_empty() && images.is_empty() {
                println!("Nothing pasted.");
                0
            } else {
                run(&text, &images, None)
            }
        }
        Cmd::Ui { port, no_open } => match ui::serve(port, !no_open) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("{e}");
                1
            }
        },
    };
    std::process::exit(code);
}

/// Lines until an empty line or the end of input.
fn read_until_blank(r: &mut impl BufRead) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    while r.read_line(&mut line).unwrap_or(0) > 0 {
        let t = line.trim();
        if t.is_empty() {
            break;
        }
        out.push(t.to_string());
        line.clear();
    }
    out
}

const IMAGE_EXT: &[&str] = &["png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "webp", "heic"];

/// Image files (that exist) go to OCR; everything else is text. Quotes from "Copy as path" are removed.
fn split_images(parts: &[String]) -> (String, Vec<PathBuf>) {
    let mut text = Vec::new();
    let mut images = Vec::new();
    for p in parts {
        let unq = p.trim().trim_matches('"');
        let path = PathBuf::from(unq);
        let is_img = path.extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_EXT.contains(&e.to_ascii_lowercase().as_str()));
        if is_img && path.is_file() {
            images.push(path);
        } else {
            text.push(p.as_str());
        }
    }
    (text.join(" "), images)
}

fn run(text: &str, images: &[PathBuf], open: Option<usize>) -> i32 {
    let dir = data_dir();
    let mut g = gather(text, images, vec![], &dir);
    let status = match Pending.search("") {
        Ok(_) => String::new(),
        Err(e) => e.to_string(),
    };
    print!("{}", report::render(&g.craft, &g.notes, &status));
    if let Some(n) = open {
        return match g.craft.ladder.get(n.wrapping_sub(1)) {
            Some(r) => {
                open_url(&r.aliexpress);
                open_url(&r.temu);
                0
            }
            None => {
                let k = g.craft.ladder.len();
                eprintln!("There is no search {n}. {}", if k == 1 { "There is 1 search.".to_string() } else { format!("There are {k} searches.") });
                1
            }
        };
    }
    let stdin = std::io::stdin();
    if stdin.is_terminal() && (!g.craft.ladder.is_empty() || !g.craft.items.is_empty()) {
        let mut out = std::io::stdout();
        prompt::ask(&mut g.craft, &mut stdin.lock(), &mut out, &mut |u| open_url(u));
        let _ = out.flush();
    }
    0
}

/// Opens a link tok-dupe built (a search, an item, or its own window) in the default browser.
pub(crate) fn open_url(url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://127.0.0.1:")) {
        return;
    }
    #[cfg(windows)]
    let r = std::process::Command::new("explorer").arg(url).spawn();
    #[cfg(not(windows))]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    if r.is_err() {
        println!("Open {url} in your browser.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_ends_on_an_empty_line_or_end_of_input() {
        let mut a = std::io::Cursor::new("one\ntwo\n\nthree\n");
        assert_eq!(read_until_blank(&mut a), ["one", "two"]);
        let mut b = std::io::Cursor::new("one\ntwo");
        assert_eq!(read_until_blank(&mut b), ["one", "two"]);
    }

    #[test]
    fn image_paths_are_split_from_words_in_either_order() {
        let img = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ocr/tests/fixtures/packaging.png").display().to_string();
        let (t1, i1) = split_images(&[format!("\"{img}\""), "mini".into(), "lamp".into()]);
        let (t2, i2) = split_images(&["mini".into(), "lamp".into(), img.clone()]);
        assert_eq!((t1.as_str(), i1.len()), ("mini lamp", 1));
        assert_eq!((t2.as_str(), i2.len()), ("mini lamp", 1));
        let (t3, i3) = split_images(&["missing.png".into()]);
        assert_eq!((t3.as_str(), i3.len()), ("missing.png", 0), "a missing file stays text");
    }
}
