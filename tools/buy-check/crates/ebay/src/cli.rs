//! `buy-personal ebay …` and `buy-business ebay …`.

use crate::keys::{self, Keys};
use crate::map::Hit;
use crate::{Client, Condition, Https, Search, Transport};
use buy_check_core::{cli as core_cli, links, report, Edition};
use std::path::{Path, PathBuf};

fn usage(e: Edition) -> String {
    let p = e.program();
    format!(
        "{p} ebay: read public eBay listings through eBay's official Browse API.\n\
         Uses your developer keys (an app token); never signs in to eBay, never bids or buys.\n\n\
         Usage:\n  \
           {p} ebay status                       where the keys come from (secret never shown)\n  \
           {p} ebay search <words…> [--new|--used] [--max PRICE] [--near ZIP [--radius MILES]] [--limit N]\n                                        \
                                                 --near: local pickup only, default 25 miles\n  \
           {p} ebay item <link or item number> [--out FILE] [--check] [--zip ZIP]\n                                        \
                                                 writes an item file; --check also runs the check\n\n\
         Keys: set EBAY_CLIENT_ID and EBAY_CLIENT_SECRET (and EBAY_SANDBOX=1 for sandbox keys),\n\
         or put them in {keys}:\n  \
           client_id = \"…\"\n  client_secret = \"…\"\n  sandbox = false\n",
        keys = buy_check_core::edition::base_dir()
            .map(|b| keys::keys_path(&b).display().to_string())
            .unwrap_or_else(|_| "ebay-keys.toml in the data folder".into())
    )
}

pub fn main(edition: Edition, args: &[String]) -> i32 {
    match run(edition, args, None::<&Https>) {
        Ok(text) => {
            print!("{text}");
            0
        }
        Err(e) => {
            eprintln!("{} ebay: {e}", edition.program());
            2
        }
    }
}

/// `transport` lets tests stand in for eBay; `None` means real HTTPS.
pub fn run<T: Transport>(edition: Edition, args: &[String], transport: Option<&T>) -> Result<String, String> {
    let Some(cmd) = args.first() else {
        return Ok(usage(edition));
    };
    let rest = &args[1..];
    match cmd.as_str() {
        "help" | "-h" | "--help" => Ok(usage(edition)),
        "status" => status(),
        "search" => {
            let s = parse_search(rest)?;
            let hits = with_client(transport, |c| c.search(&s))?;
            Ok(print_hits(&s, &hits))
        }
        "item" => item(edition, rest, transport),
        other => Err(format!("unknown ebay command {other:?}; run `{} ebay help`", edition.program())),
    }
}

fn load_keys() -> Result<Keys, String> {
    let base = buy_check_core::edition::base_dir()?;
    keys::find(&base)?.ok_or_else(|| {
        format!(
            "no eBay keys yet. Get them at developer.ebay.com (Application Keys), then set EBAY_CLIENT_ID and \
             EBAY_CLIENT_SECRET, or put them in {}",
            keys::keys_path(&base).display()
        )
    })
}

fn with_client<T: Transport, R>(transport: Option<&T>, f: impl FnOnce(&dyn Api) -> Result<R, String>) -> Result<R, String> {
    let keys = load_keys()?;
    match transport {
        Some(t) => f(&Client::new(keys, Borrowed(t))),
        None => f(&Client::new(keys, Https::default())),
    }
}

/// The two calls the commands use, so `with_client` can hand out either transport.
trait Api {
    fn search(&self, s: &Search) -> Result<Vec<Hit>, String>;
    fn item(&self, id: &str, var: Option<&str>, zip: Option<&str>) -> Result<buy_check_core::model::Item, String>;
}

impl<T: Transport> Api for Client<T> {
    fn search(&self, s: &Search) -> Result<Vec<Hit>, String> {
        Client::search(self, s)
    }
    fn item(&self, id: &str, var: Option<&str>, zip: Option<&str>) -> Result<buy_check_core::model::Item, String> {
        Client::item(self, id, var, zip)
    }
}

struct Borrowed<'a, T: Transport>(&'a T);

impl<T: Transport> Transport for Borrowed<'_, T> {
    fn post_form(&self, url: &str, headers: &[(&str, String)], body: &str) -> Result<(u16, String), String> {
        self.0.post_form(url, headers, body)
    }
    fn get(&self, url: &str, headers: &[(&str, String)]) -> Result<(u16, String), String> {
        self.0.get(url, headers)
    }
}

fn status() -> Result<String, String> {
    let base = buy_check_core::edition::base_dir()?;
    Ok(match keys::find(&base)? {
        Some(k) => format!(
            "Keys found in {}.\nClient id {}, secret hidden. Using eBay {}.\n",
            k.from,
            keys::mask(&k.client_id),
            if k.sandbox { "sandbox (test listings only)" } else { "production" }
        ),
        None => format!("No eBay keys yet. Put them in {} or set EBAY_CLIENT_ID and EBAY_CLIENT_SECRET.\n", keys::keys_path(&base).display()),
    })
}

fn parse_search(rest: &[String]) -> Result<Search, String> {
    let mut words = Vec::new();
    let mut s = Search { query: String::new(), condition: Condition::Any, max_price: None, near: None, limit: 10 };
    let mut zip: Option<String> = None;
    let mut radius: Option<u32> = None;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        let mut value = |n: &str| it.next().cloned().ok_or(format!("{n} needs a value"));
        match a.as_str() {
            "--new" => s.condition = Condition::New,
            "--used" => s.condition = Condition::Used,
            "--max" => {
                let v = value("--max")?;
                s.max_price = Some(v.trim_start_matches('$').parse().map_err(|_| format!("--max must be a price, got {v:?}"))?);
            }
            "--near" => zip = Some(value("--near")?),
            "--radius" => {
                let v = value("--radius")?;
                radius = Some(v.parse().map_err(|_| format!("--radius must be whole miles, got {v:?}"))?);
            }
            "--limit" => {
                let v = value("--limit")?;
                s.limit = v.parse().map_err(|_| format!("--limit must be a number, got {v:?}"))?;
            }
            w if w.starts_with("--") => return Err(format!("unknown option {w:?}")),
            w => words.push(w.to_string()),
        }
    }
    if radius.is_some() && zip.is_none() {
        return Err("--radius goes with --near ZIP".into());
    }
    s.near = zip.map(|z| (z, radius.unwrap_or(25)));
    s.query = words.join(" ");
    s.validate()?;
    Ok(s)
}

fn money(v: Option<f64>) -> String {
    match v {
        Some(0.0) => "free".into(),
        Some(v) => format!("${v:.2}"),
        None => "?".into(),
    }
}

fn print_hits(s: &Search, hits: &[Hit]) -> String {
    if hits.is_empty() {
        return format!("No eBay listings found for {:?}.\n", s.query);
    }
    let mut out = format!("eBay listings for {:?} ({} shown):\n\n", s.query, hits.len());
    for (i, h) in hits.iter().enumerate() {
        out.push_str(&format!("{}. {}\n", i + 1, h.title));
        let mut line = format!("   {} + {} shipping, {}", money(h.price), money(h.shipping), h.condition);
        if h.auction {
            line.push_str(", auction");
        }
        if h.has_variations {
            line.push_str(", has variations (pick one on eBay, then use that link)");
        }
        line.push_str(&format!(", seller {}", h.seller));
        if let Some(f) = &h.feedback {
            line.push_str(&format!(" ({f})"));
        }
        if let Some(l) = &h.location {
            line.push_str(&format!(", {l}"));
        }
        out.push_str(&line);
        out.push('\n');
        if let Some(u) = &h.url {
            out.push_str(&format!("   {u}\n"));
        }
    }
    out.push_str("\nTo check one against your gear: ebay item <link> --check\n");
    out
}

/// eBay item number and variation from a link or a bare number.
pub fn item_ref(s: &str) -> Result<(String, Option<String>), String> {
    let s = s.trim();
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        return Ok((s.to_string(), None));
    }
    // A pasted "ebay.com/itm/…" without the scheme.
    let with_scheme;
    let s = if s.contains("://") {
        s
    } else {
        with_scheme = format!("https://{s}");
        &with_scheme
    };
    let c = links::clean(s)?;
    if let Some(note) = c.note {
        return Err(format!("can't use that link: {note}"));
    }
    let host = c.url.trim_start_matches("https://").split('/').next().unwrap_or("");
    if !links::is_ebay(host) {
        return Err(format!("not an eBay link: {s:?}"));
    }
    let rest = c
        .url
        .split_once("/itm/")
        .map(|(_, r)| r)
        .ok_or_else(|| format!("not an eBay item link: {s:?}"))?;
    let (id, query) = match rest.split_once('?') {
        Some((i, q)) => (i, Some(q)),
        None => (rest, None),
    };
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("not an eBay item link: {s:?}"));
    }
    let var = query.and_then(|q| q.strip_prefix("var=")).map(str::to_string);
    Ok((id.to_string(), var))
}

fn item<T: Transport>(edition: Edition, rest: &[String], transport: Option<&T>) -> Result<String, String> {
    let mut target = None;
    let mut out_file: Option<PathBuf> = None;
    let mut check = false;
    let mut zip: Option<String> = None;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--out" => out_file = Some(PathBuf::from(it.next().ok_or("--out needs a file")?)),
            "--check" => check = true,
            "--zip" => {
                let z = it.next().ok_or("--zip needs a ZIP code")?.clone();
                if z.len() != 5 || !z.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(format!("--zip needs a 5-digit US ZIP code, got {z:?}"));
                }
                zip = Some(z);
            }
            t if !t.starts_with("--") && target.is_none() => target = Some(t.to_string()),
            other => return Err(format!("unexpected {other:?}")),
        }
    }
    let target = target.ok_or("ebay item needs a link or item number")?;
    let (id, var) = item_ref(&target)?;
    let item = with_client(transport, |c| c.item(&id, var.as_deref(), zip.as_deref()))?;
    let json = serde_json::to_string_pretty(&item).map_err(|e| e.to_string())?;

    let path = match out_file {
        Some(p) => {
            write_new_exact(&p, &json)?;
            p
        }
        None => {
            let dir = edition.data_dir()?.join("items");
            std::fs::create_dir_all(&dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
            let stem = format!("{}-{}", buy_check_core::date::today(), report::slug(&item.title));
            write_unique(&dir, &stem, &json)?
        }
    };
    let mut msg = format!(
        "Wrote {}.\neBay's data doesn't say the category, bays, connection or what's in the box: add those from the listing \
         for a full check (the report asks about each until then).\n",
        path.display()
    );
    if check {
        msg.push('\n');
        // The item file is already written: report a failed check without losing its path.
        match core_cli::run(edition, &["check".to_string(), path.display().to_string()]) {
            Ok(report) => msg.push_str(&report),
            Err(e) => msg.push_str(&format!("The check didn't run: {e}\nRun it later with: {} check \"{}\"\n", edition.program(), path.display())),
        }
    }
    Ok(msg)
}

/// Writes a new file; refuses to replace an existing one.
fn write_new_exact(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("can't create {} (it may already exist): {e}", path.display()))?;
    f.write_all(text.as_bytes()).map_err(|e| format!("can't write {}: {e}", path.display()))
}

fn write_unique(dir: &Path, stem: &str, text: &str) -> Result<PathBuf, String> {
    for n in 1..1000 {
        let p = if n == 1 { dir.join(format!("{stem}.item.json")) } else { dir.join(format!("{stem}-{n}.item.json")) };
        match write_new_exact(&p, text) {
            Ok(()) => return Ok(p),
            Err(_) if p.exists() => continue,
            Err(e) => return Err(e),
        }
    }
    Err(format!("too many item files named {stem}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn item_refs_from_links_and_numbers() {
        assert_eq!(item_ref("315123456789").unwrap(), ("315123456789".into(), None));
        assert_eq!(
            item_ref("https://www.ebay.com/itm/Title-Slug/315123456789?var=614123456789&_trksid=x").unwrap(),
            ("315123456789".into(), Some("614123456789".into()))
        );
        assert!(item_ref("https://www.amazon.com/dp/B0EXAMPL01").is_err());
        assert!(item_ref("hello").is_err());
        assert_eq!(item_ref("https://m.ebay.com/itm/Some-Title/315123456789").unwrap().0, "315123456789");
        assert_eq!(item_ref("ebay.com/itm/315123456789").unwrap().0, "315123456789");
        assert!(item_ref("https://ebay.evil.example/itm/315123456789").is_err());
        assert!(item_ref("https://anything.example/itm/123456789012").is_err());
        assert!(item_ref("https://ebay.us/abc").unwrap_err().contains("short link"));
    }

    /// The whole `ebay item` path with a stand-in for eBay, in a temporary data folder.
    /// BUY_CHECK_HOME is only set by this test in this crate.
    #[test]
    fn item_command_writes_files_in_the_right_edition_and_never_overwrites() {
        use crate::fake::Fake;
        let home = std::env::temp_dir().join(format!("buy-check-ebay-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("BUY_CHECK_HOME", &home);
        if std::env::var_os("EBAY_CLIENT_ID").is_none() {
            std::fs::write(home.join("ebay-keys.toml"), "client_id = \"id\"\nclient_secret = \"topsecret\"\n").unwrap();
        }
        let fake = Fake {
            token_reply: (200, r#"{"access_token":"T"}"#.into()),
            get_reply: (200, r#"{"legacyItemId":"315123456789","title":"Used 4-Bay Enclosure","price":{"value":"60.00","currency":"USD"},"conditionId":"3000","seller":{"username":"s1"}}"#.into()),
            ..Default::default()
        };
        let link = "https://www.ebay.com/itm/315123456789";

        // --check with no setup: the file is still written and its path is shown.
        let out = run(Edition::Personal, &args(&["item", link, "--check"]), Some(&fake)).unwrap();
        assert!(out.contains("The check didn't run") && out.contains("Run it later"), "{out}");
        let items = home.join("personal").join("items");
        assert_eq!(std::fs::read_dir(&items).unwrap().count(), 1);

        // A second fetch gets its own file.
        run(Edition::Personal, &args(&["item", link]), Some(&fake)).unwrap();
        assert_eq!(std::fs::read_dir(&items).unwrap().count(), 2);
        assert!(!home.join("business").exists(), "personal must not touch business");

        // --out refuses to replace an existing file.
        let existing = home.join("mine.json");
        std::fs::write(&existing, "keep me").unwrap();
        assert!(run(Edition::Personal, &args(&["item", link, "--out", existing.to_str().unwrap()]), Some(&fake)).is_err());
        assert_eq!(std::fs::read_to_string(&existing).unwrap(), "keep me");

        // With a setup, --check saves the report in the same edition, and the secret appears nowhere.
        std::fs::write(home.join("personal").join("setup.toml"), "[[gear]]\nname=\"PC\"\nkind=\"computer\"\nports=[\"usb-c-10gbps\"]\n").unwrap();
        let out = run(Edition::Personal, &args(&["item", link, "--check"]), Some(&fake)).unwrap();
        assert!(out.contains("# Ready to buy? Used 4-Bay Enclosure"), "{out}");
        assert!(out.contains("Condition is used"));
        assert!(std::fs::read_dir(home.join("personal").join("reports")).unwrap().count() == 1);
        for f in std::fs::read_dir(&items).unwrap() {
            assert!(!std::fs::read_to_string(f.unwrap().path()).unwrap().contains("topsecret"));
        }
        assert!(!out.contains("topsecret"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn search_options_parse() {
        let s = parse_search(&args(&["4", "bay", "enclosure", "--used", "--max", "$80", "--near", "90012", "--radius", "10"])).unwrap();
        assert_eq!(s.query, "4 bay enclosure");
        assert_eq!(s.condition, Condition::Used);
        assert_eq!(s.max_price, Some(80.0));
        assert_eq!(s.near, Some(("90012".into(), 10)));
        assert_eq!(parse_search(&args(&["x", "--near", "90012"])).unwrap().near, Some(("90012".into(), 25)));
        assert!(parse_search(&args(&["x", "--radius", "10"])).is_err());
        assert!(parse_search(&args(&["--used"])).is_err());
        assert!(parse_search(&args(&["x", "--bogus"])).is_err());
    }

    #[test]
    fn hits_print_cleanly() {
        let s = parse_search(&args(&["enclosure"])).unwrap();
        let h = Hit {
            item_number: Some("1".into()),
            title: "Box".into(),
            price: Some(50.0),
            shipping: Some(0.0),
            condition: "used".into(),
            seller: "s".into(),
            feedback: Some("99.0% of 10".into()),
            location: None,
            auction: true,
            has_variations: false,
            url: Some("https://www.ebay.com/itm/1".into()),
        };
        let out = print_hits(&s, &[h]);
        assert!(out.contains("$50.00 + free shipping, used, auction, seller s (99.0% of 10)"), "{out}");
        assert!(print_hits(&s, &[]).starts_with("No eBay listings"));
    }
}
