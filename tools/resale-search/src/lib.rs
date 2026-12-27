//! resale: one search across resale sites.

mod ebay;
mod sites;
pub mod store;
pub mod ui;

use clap::{Args, Parser, Subcommand};
use serde_json::{json, Value};
use sites::{Link, Search, Site, Sort};
use std::path::Path;

#[derive(Parser)]
#[command(
    name = "resale",
    version,
    about = "One search across Depop, Grailed, Poshmark, Mercari, eBay and more.",
    after_help = "Data folder: RESALE_SEARCH_HOME, or .resale-search in the home folder. Your own words for `dupe`: words.json in TOK_DUPE_HOME, or .tok-dupe."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Args)]
struct Out {
    /// Open every site's search in the browser.
    #[arg(long)]
    open: bool,
    /// Also open one Google Images page covering all the sites.
    #[arg(long)]
    pictures: bool,
    /// Skip the eBay API call.
    #[arg(long)]
    no_ebay: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// Search. Prints each site's link, and eBay results when eBay keys are set.
    Find {
        #[arg(required = true)]
        words: Vec<String>,
        #[arg(long, default_value = "")]
        size: String,
        #[arg(long)]
        min: Option<f64>,
        #[arg(long)]
        max: Option<f64>,
        #[arg(long, value_enum, default_value = "newest")]
        sort: Sort,
        /// Only these sites, for example depop,grailed.
        #[arg(long, value_delimiter = ',')]
        sites: Vec<String>,
        /// Save the search under this name.
        #[arg(long, value_name = "NAME")]
        save: Option<String>,
        #[command(flatten)]
        out: Out,
    },
    /// AliExpress and Temu searches from a TikTok link, share text, caption, words or screenshot files.
    Dupe {
        /// Links, words and image files, in any order. Without any, pasted lines are read until an empty one.
        input: Vec<String>,
        /// Open search 1, 2 or 3 on AliExpress and Temu, and skip the questions.
        #[arg(long, value_name = "N", requires = "input")]
        open: Option<usize>,
    },
    /// List saved searches.
    Saved {
        #[arg(long)]
        json: bool,
    },
    /// Run a saved search.
    Run {
        name: String,
        #[command(flatten)]
        out: Out,
    },
    /// Delete a saved search.
    Forget { name: String },
    /// Keep a listing to compare. The same link again updates it.
    Keep {
        link: String,
        #[arg(long)]
        price: f64,
        /// Shipping; 0 for free. Leave it out when it is not known.
        #[arg(long)]
        shipping: Option<f64>,
        #[arg(long, default_value = "")]
        note: String,
    },
    /// List kept listings, cheapest total first.
    Kept {
        #[arg(long)]
        json: bool,
    },
    /// Remove a kept listing by its number in `resale kept`, or by its link.
    Drop { which: String },
    /// Go back to the version before the last change. A second undo swaps back.
    Undo,
    /// List the sites and what each link can carry.
    Sites,
    /// Open the window at http://127.0.0.1:8796/ (Ctrl+C or its Close button stops it).
    Ui {
        #[arg(long, default_value_t = ui::PORT)]
        port: u16,
        #[arg(long)]
        no_open: bool,
    },
}

/// The links for a search, plus the Google Images page.
pub fn plan(dir: &Path, s: &Search) -> Result<(Vec<Link>, String), String> {
    s.check()?;
    let all = sites::all(&store::config(dir)?)?;
    let picked = sites::picked(&all, s)?;
    let links = picked.iter().map(|x| x.link(s)).collect::<Result<_, _>>()?;
    Ok((links, sites::pictures(&picked, s)))
}

/// eBay's results as JSON: {"hits": [...]}, {"off": why} without keys, or {"error": why}.
pub fn ebay_part(dir: &Path, s: &Search, links: &[Link]) -> Value {
    if !links.iter().any(|l| l.id == "ebay") {
        return json!({ "off": "" });
    }
    match ebay::keys(dir) {
        Err(e) => json!({ "error": e }),
        Ok(None) => json!({ "off": "eBay results show here once eBay developer keys are set." }),
        Ok(Some(k)) => match ebay::search(&ebay::Https, &k, s) {
            Ok(h) => json!({ "hits": h }),
            Err(e) => json!({ "error": e }),
        },
    }
}

/// Runs one command line, without the program's own name, and returns its exit code. `name` is how the help names it.
pub fn main_entry(args: impl IntoIterator<Item = std::ffi::OsString>, name: &str) -> i32 {
    match go(Cli::parse_from(std::iter::once(name.into()).chain(args)).cmd) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn go(cmd: Cmd) -> Result<(), String> {
    let dir = store::data_dir();
    match cmd {
        Cmd::Find {
            words,
            size,
            min,
            max,
            sort,
            sites,
            save,
            out,
        } => {
            let s = Search {
                words: words.join(" "),
                size,
                min,
                max,
                sort,
                sites,
            };
            plan(&dir, &s)?;
            if let Some(n) = &save {
                store::change(&dir, |d| d.save(n, s.clone()))?;
            }
            run(&dir, &s, save.as_deref(), &out)
        }
        Cmd::Run { name, out } => {
            let s = store::load(&dir)?.find(&name)?.search.clone();
            run(&dir, &s, Some(&name), &out)
        }
        Cmd::Dupe { input, open } => {
            let code = if input.is_empty() {
                tok_dupe::paste()
            } else {
                tok_dupe::find(&input, open)
            };
            std::process::exit(code)
        }
        Cmd::Saved { json } => {
            let d = store::load(&dir)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&d.saved).map_err(|e| e.to_string())?);
            } else if d.saved.is_empty() {
                println!("No saved searches. `resale find ... --save NAME` adds one.");
            }
            for s in d.saved.iter().filter(|_| !json) {
                println!(
                    "{}  ({}{}){}",
                    s.name,
                    s.search.text(),
                    s.search.max.map(|m| format!(", up to ${m:.2}")).unwrap_or_default(),
                    ago(s.opened)
                );
            }
            Ok(())
        }
        Cmd::Forget { name } => {
            store::change(&dir, |d| d.forget(&name))?;
            println!("Deleted {name}.");
            Ok(())
        }
        Cmd::Keep {
            link,
            price,
            shipping,
            note,
        } => {
            let all = sites::all(&store::config(&dir)?)?;
            store::change(&dir, |d| d.keep(&all, &link, price, shipping, &note))?;
            println!("Kept.");
            Ok(())
        }
        Cmd::Kept { json } => {
            let d = store::load(&dir)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&d.kept).map_err(|e| e.to_string())?);
            } else if d.kept.is_empty() {
                println!("No kept listings. `resale keep <link> --price N` adds one.");
            }
            for (i, k) in d.kept.iter().enumerate().filter(|_| !json) {
                println!("{}. {}  {}  {}\n   {}", i + 1, cost(k.price, k.shipping), k.site, k.note, k.url);
            }
            Ok(())
        }
        Cmd::Undo => {
            println!("{}", store::undo(&dir)?);
            Ok(())
        }
        Cmd::Drop { which } => {
            store::change(&dir, |d| {
                let url = match which.parse::<usize>() {
                    Ok(n) => d
                        .kept
                        .get(n.wrapping_sub(1))
                        .map(|k| k.url.clone())
                        .ok_or(format!("There is no listing {n}."))?,
                    Err(_) => which.clone(),
                };
                d.drop_kept(&url)
            })?;
            println!("Removed.");
            Ok(())
        }
        Cmd::Sites => {
            for s in sites::all(&store::config(&dir)?)? {
                println!(
                    "{:<10} {:<22} carries {}{}",
                    s.id,
                    s.name,
                    carries(&s),
                    if s.off { "  (off unless picked)" } else { "" }
                );
            }
            Ok(())
        }
        Cmd::Ui { port, no_open } => ui::serve(port, !no_open, dir),
    }
}

fn carries(s: &Site) -> String {
    let mut v = vec!["words"];
    if s.range.is_some() || s.max.is_some() {
        v.push("price");
    }
    if !s.newest.is_empty() {
        v.push("newest");
    }
    if !s.cheapest.is_empty() {
        v.push("cheapest");
    }
    v.join(", ")
}

fn ago(t: Option<u64>) -> String {
    match t.map(|t| store::now().saturating_sub(t) / 86_400) {
        None => String::new(),
        Some(0) => "  opened today".into(),
        Some(1) => "  opened yesterday".into(),
        Some(n) => format!("  opened {n} days ago"),
    }
}

fn cost(price: f64, shipping: Option<f64>) -> String {
    match shipping {
        Some(s) => format!("${:.2} total (${price:.2} + ${s:.2} shipping)", price + s),
        None => format!("${price:.2} + unknown shipping"),
    }
}

fn run(dir: &Path, s: &Search, name: Option<&str>, o: &Out) -> Result<(), String> {
    let (links, pictures) = plan(dir, s)?;
    let e = if o.no_ebay {
        json!({ "off": "" })
    } else {
        ebay_part(dir, s, &links)
    };
    if o.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "search": s, "links": links, "pictures": pictures, "ebay": e }))
                .map_err(|e| e.to_string())?
        );
    } else {
        for l in &links {
            println!("{}\n  {}", l.name, l.url);
            if !l.missing.is_empty() {
                println!("  Not in the link: {}.", l.missing.join(", "));
            }
        }
        println!("All sites, as pictures (Google Images)\n  {pictures}");
        for h in e["hits"].as_array().into_iter().flatten() {
            println!(
                "eBay  {}  {}\n  {}",
                cost(h["price"].as_f64().unwrap_or(0.0), h["shipping"].as_f64()),
                h["title"].as_str().unwrap_or(""),
                h["url"].as_str().unwrap_or("")
            );
        }
        if let Some(m) = e["off"].as_str().or(e["error"].as_str()).filter(|m| !m.is_empty()) {
            println!("{m}");
        }
    }
    if o.open {
        links.iter().for_each(|l| open_url(&l.url));
        if let Some(n) = name {
            store::change(dir, |d| {
                d.mark_opened(n);
                Ok(())
            })?;
        }
    }
    if o.pictures {
        open_url(&pictures);
    }
    Ok(())
}

/// Opens a link this program built, or its own window, in the default browser.
pub fn open_url(url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://127.0.0.1:")) {
        return;
    }
    // Not `explorer <url>`: it reads commas and equals signs in a link as its own options.
    #[cfg(windows)]
    let r = std::process::Command::new("rundll32")
        .arg("url.dll,FileProtocolHandler")
        .arg(url)
        .spawn();
    #[cfg(not(windows))]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    if r.is_err() {
        eprintln!("Open {url} in a browser.");
    }
}
