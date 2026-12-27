//! Turns a check outcome into the short Markdown list the user reads.

use crate::edition::Edition;
use crate::links;
use crate::model::Item;
use crate::rules::{Level, Outcome};

pub fn markdown(edition: Edition, item: &Item, out: &Outcome, date: &str) -> String {
    let mut s = String::new();
    s.push_str(&format!("# Ready to buy? {}\n\n", item.title));
    s.push_str(&format!("Checked {date} by {} (offline: nothing was fetched or bought).\n\n", edition.program()));

    let (_, head, rest) = verdict(out);
    if rest.is_empty() {
        s.push_str(&format!("**{head}**\n\n"));
    } else {
        s.push_str(&format!("**{head}:** {rest}\n\n"));
    }

    s.push_str("## The item\n\n");
    // A refused link is never printed as given: it could carry credentials or a fake host.
    let link = item.url.as_deref().map(|u| match links::clean(u) {
        Ok(links::Cleaned { url, note: Some(n), .. }) => format!("{url} ({n})"),
        Ok(c) => c.url,
        Err(_) => "(link not usable: it isn't a plain web address)".to_string(),
    });
    let mut row = |k: &str, v: Option<String>| {
        if let Some(v) = v {
            s.push_str(&format!("- {k}: {v}\n"));
        }
    };
    row("Link", link);
    row("Model", item.model.clone());
    row("Price", item.price.map(|p| format!("${p:.2}")));
    row("Shipping", item.shipping.map(|p| if p == 0.0 { "free".into() } else { format!("${p:.2}") }));
    row("Seller", item.seller.clone().map(|sel| match &item.ships_from {
        Some(f) => format!("{sel}, ships from {f}"),
        None => sel,
    }));
    row("Condition", item.condition.clone());
    row("Arrives", item.delivery_date.clone());
    row("Notes", item.notes.clone());
    if edition == Edition::Business {
        row("Expense account", item.expense_account.clone());
    }
    s.push('\n');

    if !out.needs.is_empty() {
        s.push_str("## Also buy\n\n");
        for n in &out.needs {
            let price = match n.approx_each {
                Some(p) => format!(" (about ${:.2})", p * f64::from(n.qty)),
                None => String::new(),
            };
            s.push_str(&format!("- **{} × {}**{price}: {}\n  Search: {}\n", n.qty, n.label, n.reason, n.search));
        }
        s.push('\n');
    }

    if let Some(total) = out.landed(item) {
        let floor = if out.landed_is_partial(item) { " so far (shipping, bids or some accessory prices aren't known)" } else { "" };
        s.push_str(&format!("**Landed total:** about ${total:.2}{floor}, before sales tax.\n\n"));
    }

    for (level, heading) in [
        (Level::Blocker, "Stops it working"),
        (Level::Caution, "Worth knowing"),
        (Level::Question, "Check before buying"),
        (Level::Ok, "Checked and fine"),
    ] {
        let lines: Vec<_> = out.findings.iter().filter(|f| f.level == level).collect();
        if lines.is_empty() {
            continue;
        }
        s.push_str(&format!("## {heading}\n\n"));
        for f in lines {
            s.push_str(&format!("- {}\n", f.text));
        }
        s.push('\n');
    }

    s.push_str("You add to cart and pay yourself, signed in on your own. This tool never signs in.\n");
    s
}

/// The one-line verdict: a key for styling (`blocked`, `ready`, `almost`, `buy`), a
/// headline, and the rest of the sentence.
pub fn verdict(out: &Outcome) -> (&'static str, &'static str, &'static str) {
    if out.has_blocker() {
        ("blocked", "Not yet", "something below stops it working as planned.")
    } else if out.needs.is_empty() && !out.has_open_points() {
        ("ready", "Ready", "nothing else needed.")
    } else if out.needs.is_empty() {
        ("almost", "Almost", "nothing extra to buy, but check the points below.")
    } else if out.has_open_points() {
        ("almost", "Almost", "buy the accessories below, and check the points under them first.")
    } else {
        ("buy", "Buy it with the accessories below.", "")
    }
}

/// A file-name-safe slug from a title.
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 60 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() { "item".into() } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{Finding, Need};

    #[test]
    fn slugs_are_safe() {
        assert_eq!(slug("DOCKMATE 4-Bay, 10Gbps USB-C!"), "dockmate-4-bay-10gbps-usb-c");
        assert_eq!(slug("../../etc"), "etc");
        assert_eq!(slug("***"), "item");
    }

    #[test]
    fn report_lists_needs_total_and_never_offers_checkout() {
        let item = Item { title: "Box".into(), price: Some(100.0), url: Some("https://www.amazon.com/x/dp/B0EXAMPL01?tag=a-20".into()), ..Default::default() };
        let out = Outcome {
            needs: vec![Need {
                kind: "bracket-2.5-to-3.5".into(),
                label: "bracket".into(),
                qty: 2,
                reason: "small drives".into(),
                approx_each: Some(4.5),
                search: "https://www.amazon.com/s?k=bracket".into(),
            }],
            findings: vec![Finding { level: Level::Question, text: "Check X.".into() }],
        };
        let md = markdown(Edition::Personal, &item, &out, "2026-10-24");
        assert!(md.contains("2 × bracket"));
        assert!(md.contains("$109.00"));
        assert!(md.contains("https://www.amazon.com/dp/B0EXAMPL01\n"));
        assert!(!md.contains("tag=a-20"));
        assert!(md.contains("## Check before buying"));
        assert!(md.contains("**Almost:** buy the accessories"));
        assert!(md.contains("This tool never signs in."));
    }

    #[test]
    fn refused_links_are_not_printed() {
        let item = Item { title: "Box".into(), url: Some("https://user:pw@evil.example/p?tag=aff".into()), ..Default::default() };
        let out = Outcome { needs: vec![], findings: vec![] };
        let md = markdown(Edition::Personal, &item, &out, "2026-10-24");
        assert!(md.contains("link not usable"));
        assert!(!md.contains("user:pw"), "{md}");
        assert!(md.contains("**Ready:**"));
    }
}
