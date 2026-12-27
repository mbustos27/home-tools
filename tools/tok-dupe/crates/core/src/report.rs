//! The text the command line prints. The window shows the same facts from the same `Craft`.

use crate::craft::Craft;

pub const BRAND_LINE: &str = "These listings are not from the brand.";
pub const SAFETY_LINE: &str = "Chargers, batteries, heaters, kids' items and cosmetics on these sites often lack US safety marks.";
pub const NOTHING_LINE: &str = "No product words found. A TikTok video link has none in it: paste the share text or caption, a comment that names the item, or add a screenshot of the product.";

/// The report. `notes` are lines about reading the inputs (oEmbed or OCR results), shown first.
pub fn render(c: &Craft, notes: &[String], ali_status: &str) -> String {
    let mut out = String::new();
    for n in notes {
        out.push_str(n);
        out.push('\n');
    }
    if !notes.is_empty() {
        out.push('\n');
    }
    for item in &c.items {
        out.push_str(&format!("AliExpress item linked: {item}\n"));
    }
    if c.ladder.is_empty() {
        out.push_str(NOTHING_LINE);
        out.push('\n');
    } else {
        out.push_str("Searches, specific to broad\n");
        for (i, r) in c.ladder.iter().enumerate() {
            out.push_str(&format!("  {}. {:<6} {}\n", i + 1, r.name, r.query));
            out.push_str(&format!("     AliExpress  {}\n", r.aliexpress));
            out.push_str(&format!("     Temu        {}\n", r.temu));
        }
    }
    if !c.clues.is_empty() {
        out.push_str("\nWhere the words came from\n");
        for l in &c.clues {
            out.push_str(&format!("  {}: {}\n", l.label, l.words.join(" ")));
        }
    }
    let mut facts = Vec::new();
    if !c.specs.is_empty() {
        facts.push(format!("Sizes: {}", c.specs.join(", ")));
    }
    if !c.prices.is_empty() {
        facts.push(format!("Price mentioned: {}", c.prices.join(", ")));
    }
    if !c.hints.is_empty() {
        facts.push(format!("Category: {}", c.hints.join(", ")));
    }
    if !facts.is_empty() {
        out.push('\n');
        out.push_str(&facts.join("   "));
        out.push('\n');
    }
    for (brand, _) in &c.brands {
        out.push_str(&format!("\nBrand item ({brand}). {BRAND_LINE}\n"));
    }
    if c.safety {
        out.push_str(&format!("\n{SAFETY_LINE}\n"));
    }
    if !ali_status.is_empty() {
        out.push_str(&format!("\n{ali_status}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::craft::{craft, Input};
    use crate::words::Extra;

    #[test]
    fn report_shows_searches_clues_brand_and_safety() {
        let c = craft(
            &Input { pasted: "".into(), caption: Some("Stanley dupe 40oz for kids #stanley".into()), screen: vec![] },
            &Extra::default(),
        );
        let text = render(&c, &["Caption read from TikTok.".into()], "AliExpress API: key pending.");
        assert!(text.starts_with("Caption read from TikTok.\n"), "{text}");
        assert!(text.contains("  1. Exact  tumbler handle straw lid kids 40oz\n"), "{text}");
        assert!(text.contains("AliExpress  https://www.aliexpress.com/wholesale?SearchText=tumbler+handle+straw+lid+kids+40oz"), "{text}");
        assert!(text.contains("Brand item (stanley). These listings are not from the brand."), "{text}");
        assert!(text.contains(SAFETY_LINE), "kids gets the safety line: {text}");
        assert!(text.trim_end().ends_with("AliExpress API: key pending."), "{text}");
    }

    #[test]
    fn empty_input_says_what_to_add() {
        let c = craft(&Input::default(), &Extra::default());
        assert_eq!(render(&c, &[], ""), format!("{NOTHING_LINE}\n"));
    }
}
