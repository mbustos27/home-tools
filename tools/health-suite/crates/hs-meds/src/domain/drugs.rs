//! The bundled medication list: clinical and branded drugs from NLM's RxNorm Current Prescribable Content (public domain),
//! built into `data/rxnorm.tsv` by `examples/rxnorm_import.rs`. Names, strengths, forms and active ingredients only.
use super::Ingredient;
use std::sync::OnceLock;

static DATA: &str = include_str!("../../data/rxnorm.tsv");

#[derive(Debug, Clone, PartialEq)]
pub struct Drug {
    pub rxcui: u32,
    /// Empty for a generic (clinical) drug.
    pub brand: &'static str,
    /// "Oral Tablet", "Extended Release Oral Capsule"...
    pub form: &'static str,
    /// "12 HR", "0.5 ML", or empty.
    pub quantity: &'static str,
    pub ingredients: Vec<Ingredient>,
    /// Lowercase text searched: brand, ingredients, strengths, form.
    haystack: String,
}

/// How a unit reads on screen.
pub fn unit_text(unit: &str) -> String {
    unit.split('/')
        .map(|u| match u {
            "MG" => "mg",
            "ML" => "ml",
            "MCG" => "mcg",
            "UNT" => "units",
            "MEQ" => "mEq",
            "ACTUAT" => "actuation",
            "HR" => "hr",
            "%" => "%",
            other => other,
        })
        .map(str::to_string)
        .collect::<Vec<_>>()
        .join("/")
}

/// "1,000", "12.5", "0.05".
pub fn amount_text(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        let digits = format!("{}", v as i64);
        let mut out = String::new();
        for (i, c) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(c);
        }
        out
    } else {
        let s = format!("{v:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

impl Drug {
    /// The name for the list: the brand, or the ingredients ("Acetaminophen / Hydrocodone bitartrate").
    pub fn name(&self) -> String {
        if !self.brand.is_empty() {
            return self.brand.to_string();
        }
        self.ingredients.iter().map(|i| capitalized(&i.name)).collect::<Vec<_>>().join(" / ")
    }

    /// Strength and form: "500 mg oral tablet", "325 mg / 5 mg oral tablet".
    pub fn dose(&self) -> String {
        let strengths: Vec<String> = self.ingredients.iter().map(|i| format!("{} {}", amount_text(i.amount), unit_text(&i.unit))).collect();
        let mut s = strengths.join(" / ");
        if !self.form.is_empty() {
            s.push(' ');
            s.push_str(&self.form.to_lowercase());
        }
        if !self.quantity.is_empty() {
            s = format!("{s}, {}", self.quantity.to_lowercase().replace(" hr", " hour"));
        }
        s
    }

    /// One line for a search result: "Tylenol · acetaminophen 500 mg oral tablet".
    pub fn label(&self) -> String {
        let what: Vec<String> = self.ingredients.iter().map(|i| format!("{} {} {}", i.name, amount_text(i.amount), unit_text(&i.unit))).collect();
        let what = format!("{} {}", what.join(" / "), self.form.to_lowercase());
        if self.brand.is_empty() { capitalized(&what) } else { format!("{} · {what}", self.brand) }
    }
}

fn parse_line(line: &'static str) -> Option<Drug> {
    let mut f = line.split('\t');
    let rxcui = f.next()?.parse().ok()?;
    let (brand, form, ings, quantity) = (f.next()?, f.next()?, f.next()?, f.next().unwrap_or(""));
    let ingredients = ings
        .split(';')
        .map(|i| {
            let mut p = i.rsplitn(3, ':');
            let unit = p.next()?;
            let amount = p.next()?.parse().ok()?;
            Some(Ingredient { name: p.next()?.to_string(), amount, unit: unit.to_string() })
        })
        .collect::<Option<Vec<_>>>()?;
    let haystack = format!("{} {}", brand, ings.replace([':', ';'], " ")).to_lowercase() + " " + &form.to_lowercase();
    Some(Drug { rxcui, brand, form, quantity, ingredients, haystack })
}

pub fn all() -> &'static [Drug] {
    static ALL: OnceLock<Vec<Drug>> = OnceLock::new();
    ALL.get_or_init(|| DATA.lines().filter(|l| !l.starts_with('#') && !l.is_empty()).filter_map(parse_line).collect())
}

pub fn by_rxcui(rxcui: u32) -> Option<&'static Drug> {
    all().iter().find(|d| d.rxcui == rxcui)
}

/// Up to `limit` drugs whose brand, ingredients, strengths or form contain every word typed, best first:
/// a brand or ingredient that starts with the first word, then oral forms, then shorter names.
pub fn search(query: &str, limit: usize) -> Vec<&'static Drug> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_string).collect();
    if words.is_empty() || words[0].chars().count() < 2 {
        return Vec::new();
    }
    let mut hits: Vec<(u8, usize, &Drug)> = all()
        .iter()
        .filter(|d| words.iter().all(|w| d.haystack.contains(w.as_str())))
        .map(|d| {
            let first = &words[0];
            let starts = d.brand.to_lowercase().starts_with(first.as_str()) || d.ingredients.iter().any(|i| i.name.to_lowercase().starts_with(first.as_str()));
            let oral = d.form.contains("Oral");
            let rank = match (starts, oral) {
                (true, true) => 0,
                (true, false) => 1,
                (false, true) => 2,
                (false, false) => 3,
            };
            (rank, d.label().len(), d)
        })
        .collect();
    hits.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then(a.2.label().cmp(&b.2.label())));
    hits.into_iter().take(limit).map(|h| h.2).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_loads_and_finds_brands_and_generics_by_any_word() {
        assert!(all().len() > 15_000, "the bundled list has {} rows", all().len());
        let tylenol = search("tylenol 500", 10);
        assert!(
            tylenol.iter().any(|d| d.label() == "Tylenol · acetaminophen 500 mg oral tablet"),
            "{:?}",
            tylenol.iter().map(|d| d.label()).collect::<Vec<_>>()
        );
        let d = by_rxcui(209459).unwrap();
        assert_eq!((d.name(), d.dose()), ("Tylenol".to_string(), "500 mg oral tablet".to_string()));
        // a generic, found by its ingredient, in either word order
        for q in ["ibuprofen 600", "600 ibuprofen"] {
            assert!(search(q, 20).iter().any(|d| d.rxcui == 197806), "{q}");
        }
        assert_eq!(by_rxcui(197806).unwrap().name(), "Ibuprofen");
        assert!(search("x", 10).is_empty(), "one letter shows nothing");
        assert!(search("zzzzqq", 10).is_empty());
    }

    #[test]
    fn combination_products_keep_every_ingredient() {
        let d = all().iter().find(|d| d.brand == "Mydayis").unwrap();
        assert_eq!(d.ingredients.len(), 4);
        assert!(d.dose().ends_with("extended release oral capsule, 3-bead 24 hour"), "{}", d.dose());
    }

    #[test]
    fn amounts_read_plainly() {
        assert_eq!(amount_text(1000.0), "1,000");
        assert_eq!(amount_text(12.5), "12.5");
        assert_eq!(amount_text(0.05), "0.05");
        assert_eq!(unit_text("MG/ML"), "mg/ml");
    }
}
