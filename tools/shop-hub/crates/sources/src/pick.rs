//! Matching a variant name the user typed ("Matte Black") against what a store calls its
//! options, without guessing: an exact title first, then the option values, and a clear "not
//! found" or "several match" otherwise.

/// Lower-case, every run of non-letters/digits as one space: "Matte-Black / L" -> "matte black l".
pub fn norm(s: &str) -> String {
    let mapped: String = s.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    mapped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `needle` appears in `hay` as whole words (both already normalised).
pub fn has_words(hay: &str, needle: &str) -> bool {
    !needle.is_empty() && format!(" {hay} ").contains(&format!(" {needle} "))
}

/// One option as a store lists it.
#[derive(Debug, Clone)]
pub struct Opt<'a> {
    pub title: &'a str,
    /// The separate option values ("Matte Black", "Large"), when the store gives them.
    pub values: Vec<&'a str>,
    pub available: Option<bool>,
    pub id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Picked {
    /// This option, and a note when the choice wasn't by name.
    At(usize, Option<String>),
    NotFound(Vec<String>),
    /// The name fits several options.
    Unclear(Vec<String>),
}

/// Titles that mean "this product has no options".
pub fn is_default_title(t: &str) -> bool {
    let n = norm(t);
    n.is_empty() || n == "default title" || n == "default"
}

pub fn pick(opts: &[Opt], wanted: Option<&str>, preferred_id: Option<u64>) -> Picked {
    let names = || opts.iter().map(|o| o.title.to_string()).filter(|t| !is_default_title(t)).collect::<Vec<_>>();
    if opts.is_empty() {
        return Picked::NotFound(vec![]);
    }
    if let Some(w) = wanted.map(norm).filter(|w| !w.is_empty()) {
        let exact: Vec<usize> = (0..opts.len()).filter(|&i| norm(opts[i].title) == w).collect();
        if let Some(&i) = exact.first() {
            return Picked::At(i, None);
        }
        // "Matte Black" or "Matte Black / Large": every part must be one of the option's values
        // (or words of its title, when the store gives no separate values).
        let parts: Vec<String> = wanted.unwrap_or("").split(['/', ',', '|']).map(norm).filter(|p| !p.is_empty()).collect();
        let fits = |o: &Opt| {
            let vals: Vec<String> = o.values.iter().map(|v| norm(v)).filter(|v| !v.is_empty()).collect();
            let title = norm(o.title);
            parts.iter().all(|p| if vals.is_empty() { has_words(&title, p) } else { vals.iter().any(|v| v == p) })
        };
        let mut hits: Vec<usize> = (0..opts.len()).filter(|&i| fits(&opts[i])).collect();
        if hits.is_empty() {
            // Last chance: the words appear in the title ("Black" in "Matte Black").
            hits = (0..opts.len()).filter(|&i| has_words(&norm(opts[i].title), &w)).collect();
        }
        return match hits.len() {
            1 => Picked::At(hits[0], None),
            0 if opts.len() == 1 && is_default_title(opts[0].title) => Picked::At(0, Some("the product has only one option".into())),
            0 => Picked::NotFound(names()),
            _ => Picked::Unclear(hits.iter().map(|&i| opts[i].title.to_string()).collect()),
        };
    }
    if let Some(i) = preferred_id.and_then(|id| opts.iter().position(|o| o.id == Some(id))) {
        return Picked::At(i, Some(format!("following {:?}, the option in the link", opts[i].title)));
    }
    if opts.len() == 1 {
        return Picked::At(0, None);
    }
    match opts.iter().position(|o| o.available == Some(true)) {
        Some(i) => Picked::At(
            i,
            Some(format!("{} options; following {:?}, the first in stock. Add the item with --variant to follow another.", opts.len(), opts[i].title)),
        ),
        None => Picked::At(0, Some(format!("{} options, none in stock; following {:?}, the first.", opts.len(), opts[0].title))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn o<'a>(title: &'a str, values: &[&'a str], available: bool, id: u64) -> Opt<'a> {
        Opt { title, values: values.to_vec(), available: Some(available), id: Some(id) }
    }

    #[test]
    fn names_match_without_guessing() {
        let opts = [o("Silver", &["Silver"], false, 1), o("Matte Black", &["Matte Black"], true, 2), o("Black", &["Black"], true, 3)];
        assert_eq!(pick(&opts, Some("matte black"), None), Picked::At(1, None));
        assert_eq!(pick(&opts, Some("BLACK"), None), Picked::At(2, None), "an exact title beats a partial one");
        assert!(matches!(pick(&opts, Some("Gold"), None), Picked::NotFound(n) if n == ["Silver", "Matte Black", "Black"]));
        let sized = [o("Matte Black / S", &["Matte Black", "S"], true, 1), o("Matte Black / L", &["Matte Black", "L"], true, 2)];
        assert_eq!(pick(&sized, Some("Matte Black / L"), None), Picked::At(1, None));
        assert_eq!(pick(&sized, Some("l, matte black"), None), Picked::At(1, None));
        assert!(matches!(pick(&sized, Some("Matte Black"), None), Picked::Unclear(v) if v.len() == 2));
    }

    #[test]
    fn without_a_name_the_link_then_the_only_then_the_first_in_stock() {
        let opts = [o("Silver", &[], false, 1), o("Matte Black", &[], true, 2), o("Gold", &[], true, 3)];
        assert!(matches!(pick(&opts, None, Some(3)), Picked::At(2, Some(_))));
        assert!(matches!(pick(&opts, None, None), Picked::At(1, Some(n)) if n.contains("first in stock")));
        let one = [o("Default Title", &[], true, 9)];
        assert_eq!(pick(&one, None, None), Picked::At(0, None));
        assert!(matches!(pick(&one, Some("Matte Black"), None), Picked::At(0, Some(_))), "a product with no options is that product");
    }
}
