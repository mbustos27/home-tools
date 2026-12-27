//! Builds `data/rxnorm.tsv` (the bundled medication list) from NLM's RxNorm Current Prescribable Content (public domain, no license):
//! https://www.nlm.nih.gov/research/umls/rxnorm/docs/prescribe.html
//!
//! `cargo run --example rxnorm_import -- path\to\rrf\RXNCONSO.RRF crates\hs-meds\data\rxnorm.tsv`
//!
//! Keeps clinical drugs (SCD) and branded drugs (SBD) that are not suppressed. Each name, such as
//! "12 HR disopyramide 100 MG Extended Release Oral Capsule [Norpace]", becomes columns:
//! rxcui, brand, form, ingredients (name:amount:unit;...), quantity ("12 HR"). Names that do not parse are skipped and counted.
use std::io::{BufRead, Write};

fn is_number(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || c == '.') && s.chars().next().is_some_and(|c| c.is_ascii_digit())
}

fn is_unit(s: &str) -> bool {
    s == "%" || (!s.is_empty() && s.chars().all(|c| c.is_ascii_uppercase() || c == '/'))
}

/// One "ingredient AMOUNT UNIT" part; the last part also carries the form after the unit.
fn component(part: &str) -> Option<(String, String, String, String)> {
    let w: Vec<&str> = part.split(' ').collect();
    // the first number followed by an all-caps unit, with an ingredient name before it
    let i = (1..w.len().saturating_sub(1)).find(|&i| is_number(w[i]) && is_unit(w[i + 1]))?;
    Some((w[..i].join(" "), w[i].to_string(), w[i + 1].to_string(), w[i + 2..].join(" ")))
}

/// brand, form, ingredients (name, amount, unit), quantity
type Parsed = (String, String, Vec<(String, String, String)>, String);

pub fn parse(name: &str) -> Option<Parsed> {
    let (body, brand) = match name.strip_suffix(']').and_then(|n| n.rsplit_once(" [")) {
        Some((b, brand)) => (b, brand.to_string()),
        None => (name, String::new()),
    };
    // a leading quantity: "12 HR", "0.5 ML", "120 ACTUAT", "3-Bead 24 HR"
    let (bead, body) = match body.split_once(' ') {
        Some((b, rest)) if b.ends_with("-Bead") => (format!("{b} "), rest),
        _ => (String::new(), body),
    };
    let w: Vec<&str> = body.splitn(3, ' ').collect();
    let (quantity, body) =
        if w.len() == 3 && is_number(w[0]) && is_unit(w[1]) { (format!("{bead}{} {}", w[0], w[1]), w[2]) } else { (bead.trim().to_string(), body) };
    let parts: Vec<&str> = body.split(" / ").collect();
    let mut ings = Vec::new();
    let mut form = String::new();
    for (k, p) in parts.iter().enumerate() {
        let (ing, amt, unit, rest) = component(p)?;
        if ing.is_empty() || (k + 1 < parts.len() && !rest.is_empty()) {
            return None;
        }
        if k + 1 == parts.len() {
            form = rest;
        }
        ings.push((ing, amt, unit));
    }
    if form.is_empty() {
        return None;
    }
    Some((brand, form, ings, quantity))
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [src, out] = a.as_slice() else { panic!("usage: rxnorm_import RXNCONSO.RRF OUT.tsv") };
    let input = std::io::BufReader::new(std::fs::File::open(src).expect("RXNCONSO.RRF opens"));
    let mut rows = Vec::new();
    let mut skipped = 0;
    for line in input.lines() {
        let line = line.expect("readable line");
        let f: Vec<&str> = line.split('|').collect();
        // RXCUI|LAT|TS|LUI|STT|SUI|ISPREF|RXAUI|SAUI|SCUI|SDUI|SAB|TTY|CODE|STR|SRL|SUPPRESS|CVF
        if f.len() < 17 || f[11] != "RXNORM" || !(f[12] == "SCD" || f[12] == "SBD") || f[16] != "N" {
            continue;
        }
        match parse(f[14]) {
            Some((brand, form, ings, quantity)) => {
                let ing: Vec<String> = ings.iter().map(|(n, a, u)| format!("{n}:{a}:{u}")).collect();
                rows.push(format!("{}\t{}\t{}\t{}\t{}", f[0], brand, form, ing.join(";"), quantity));
            }
            None => {
                skipped += 1;
                eprintln!("skipped: {}", f[14]);
            }
        }
    }
    rows.sort();
    rows.dedup();
    let mut w = std::io::BufWriter::new(std::fs::File::create(out).expect("output file"));
    writeln!(w, "# RxNorm Current Prescribable Content (NLM, public domain). Columns: rxcui, brand, form, ingredients, quantity.").unwrap();
    for r in &rows {
        writeln!(w, "{r}").unwrap();
    }
    println!("{} medications written, {skipped} names skipped", rows.len());
}
