//! tok: turns a TikTok link, share text, caption or screenshot into AliExpress and Temu searches.

use clap::{Parser, Subcommand};
use tok_dupe::{find, paste, ui};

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
        Cmd::Find { input, open } => find(&input, open),
        Cmd::Paste => paste(),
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
