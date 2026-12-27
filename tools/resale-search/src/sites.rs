//! The sites, and the search links built for them. Links are text: nothing here loads a page.

use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    #[default]
    Newest,
    Cheapest,
    /// The site's own order.
    Best,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Search {
    pub words: String,
    pub size: String,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub sort: Sort,
    /// Site ids. Empty means every site that is on.
    pub sites: Vec<String>,
}

impl Search {
    /// The words sent to a site: what was typed, then the size.
    pub fn text(&self) -> String {
        format!("{} {}", self.words, self.size).split_whitespace().collect::<Vec<_>>().join(" ")
    }

    pub fn check(&self) -> Result<(), String> {
        if self.words.trim().is_empty() {
            return Err("Type what to search for.".into());
        }
        if self.text().chars().count() > 100 {
            return Err("The search is longer than 100 characters, which is eBay's limit.".into());
        }
        for p in [self.min, self.max].into_iter().flatten() {
            if !p.is_finite() || !(0.0..=1_000_000.0).contains(&p) {
                return Err("A price must be 0 or more.".into());
            }
        }
        if let (Some(a), Some(b)) = (self.min, self.max) {
            if a > b {
                return Err("The lowest price is above the highest price.".into());
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    pub id: String,
    pub name: String,
    pub url: String,
    pub words: String,
    pub min: Option<String>,
    pub max: Option<String>,
    pub range: Option<String>,
    #[serde(default)]
    pub cents: bool,
    #[serde(default)]
    pub newest: String,
    #[serde(default)]
    pub cheapest: String,
    #[serde(default)]
    pub always: String,
    #[serde(default)]
    pub note: String,
    /// Left out unless it is picked.
    #[serde(default)]
    pub off: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteFile {
    #[serde(default)]
    pub site: Vec<Site>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Link {
    pub id: String,
    pub name: String,
    pub url: String,
    /// What was asked for that this site's link cannot carry.
    pub missing: Vec<&'static str>,
    pub note: String,
}

fn pairs(s: &str) -> impl Iterator<Item = (&str, &str)> {
    s.split('&').filter_map(|kv| kv.split_once('='))
}

fn money(v: f64, cents: bool) -> String {
    if cents {
        format!("{:.0}", v * 100.0)
    } else if v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.2}")
    }
}

impl Site {
    fn check(&self) -> Result<(), String> {
        let u = Url::parse(&self.url).map_err(|e| format!("site {}: the url is not valid ({e})", self.id))?;
        if u.scheme() != "https" || u.host_str().is_none() {
            return Err(format!("site {}: the url must start with https://", self.id));
        }
        Ok(())
    }

    pub fn domain(&self) -> String {
        let h = Url::parse(&self.url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        h.strip_prefix("www.").unwrap_or(&h).to_string()
    }

    pub fn link(&self, s: &Search) -> Result<Link, String> {
        let mut u = Url::parse(&self.url).map_err(|e| e.to_string())?;
        let mut missing = Vec::new();
        {
            let mut q = u.query_pairs_mut();
            q.append_pair(&self.words, &s.text());
            for (k, v) in pairs(&self.always) {
                q.append_pair(k, v);
            }
            if let Some(range) = &self.range {
                if s.min.is_some() || s.max.is_some() {
                    // Whole dollars, widened so a price at the edge is never cut off.
                    let lo = s.min.unwrap_or(0.0).floor();
                    let hi = s.max.map(|m| format!("{:.0}", m.ceil())).unwrap_or_default();
                    q.append_pair(range, &format!("{lo:.0}-{hi}"));
                }
            } else {
                for (want, param, label) in [(s.min, &self.min, "lowest price"), (s.max, &self.max, "highest price")] {
                    match (want, param) {
                        (Some(v), Some(p)) => {
                            q.append_pair(p, &money(v, self.cents));
                        }
                        (Some(_), None) => missing.push(label),
                        _ => {}
                    }
                }
            }
            let no_order = String::new();
            let (order, label) = match s.sort {
                Sort::Newest => (&self.newest, "newest first"),
                Sort::Cheapest => (&self.cheapest, "cheapest first"),
                Sort::Best => (&no_order, ""),
            };
            if s.sort != Sort::Best {
                if order.is_empty() {
                    missing.push(label);
                }
                for (k, v) in pairs(order) {
                    q.append_pair(k, v);
                }
            }
        }
        Ok(Link {
            id: self.id.clone(),
            name: self.name.clone(),
            url: u.into(),
            missing,
            note: self.note.clone(),
        })
    }
}

/// The built-in sites, with the ones from config.toml replacing or following them.
pub fn all(config: &str) -> Result<Vec<Site>, String> {
    let mut out: Vec<Site> = toml::from_str::<SiteFile>(include_str!("sites.toml")).map_err(|e| e.to_string())?.site;
    let own: SiteFile = toml::from_str(config.trim_start_matches('\u{feff}')).map_err(|e| format!("config.toml: {e}"))?;
    for s in own.site {
        s.check()?;
        match out.iter_mut().find(|x| x.id == s.id) {
            Some(x) => *x = s,
            None => out.push(s),
        }
    }
    Ok(out)
}

/// The sites this search covers, in list order.
pub fn picked<'a>(all: &'a [Site], s: &Search) -> Result<Vec<&'a Site>, String> {
    if let Some(bad) = s.sites.iter().find(|id| !all.iter().any(|x| &x.id == *id)) {
        let known: Vec<_> = all.iter().map(|x| x.id.as_str()).collect();
        return Err(format!("There is no site called {bad}. Sites: {}.", known.join(", ")));
    }
    Ok(all
        .iter()
        .filter(|x| if s.sites.is_empty() { !x.off } else { s.sites.contains(&x.id) })
        .collect())
}

/// One Google Images page limited to the picked sites.
pub fn pictures(sites: &[&Site], s: &Search) -> String {
    let only: Vec<_> = sites.iter().map(|x| format!("site:{}", x.domain())).collect();
    let mut u = Url::parse("https://www.google.com/search").expect("fixed address");
    u.query_pairs_mut()
        .append_pair("udm", "2")
        .append_pair("q", &format!("{} ({})", s.text(), only.join(" OR ")));
    u.into()
}

/// The site a listing link belongs to, by its host. The whole host or a subdomain of it.
pub fn site_of(all: &[Site], url: &Url) -> String {
    let h = url.host_str().unwrap_or_default();
    all.iter()
        .find(|s| {
            let d = s.domain();
            h == d || h.ends_with(&format!(".{d}"))
        })
        .map(|s| s.name.clone())
        .unwrap_or_else(|| h.strip_prefix("www.").unwrap_or(h).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn s() -> Search {
        Search {
            words: "carhartt  detroit jacket".into(),
            size: "L".into(),
            min: Some(20.0),
            max: Some(80.5),
            ..Default::default()
        }
    }

    fn link(id: &str, s: &Search) -> (Link, HashMap<String, String>) {
        let l = all("").unwrap().iter().find(|x| x.id == id).unwrap().link(s).unwrap();
        let q = Url::parse(&l.url).unwrap().query_pairs().into_owned().collect();
        (l, q)
    }

    #[test]
    fn each_site_gets_the_words_and_its_own_price_and_order_parameters() {
        let (_, q) = link("depop", &s());
        assert_eq!(
            (q["q"].as_str(), q["priceMin"].as_str(), q["priceMax"].as_str(), q["sort"].as_str()),
            ("carhartt detroit jacket L", "20", "80.50", "newlyListed")
        );
        let (_, q) = link("mercari", &s());
        assert_eq!(
            (q["minPrice"].as_str(), q["maxPrice"].as_str(), q["sortBy"].as_str()),
            ("2000", "8050", "2"),
            "cents"
        );
        let (_, q) = link("poshmark", &s());
        assert_eq!((q["price[]"].as_str(), q["sort_by"].as_str()), ("20-81", "added_desc"));
        let (_, q) = link("ebay", &Search { sort: Sort::Cheapest, ..s() });
        assert_eq!(
            (q["_udhi"].as_str(), q["_sop"].as_str(), q["LH_ItemCondition"].as_str()),
            ("80.50", "15", "3000|2990|3010")
        );
    }

    #[test]
    fn only_one_price_works_either_way() {
        assert_eq!(link("poshmark", &Search { min: None, ..s() }).1["price[]"], "0-81");
        assert_eq!(link("poshmark", &Search { max: None, ..s() }).1["price[]"], "20-");
        let (_, q) = link(
            "depop",
            &Search {
                min: None,
                max: None,
                sort: Sort::Best,
                ..s()
            },
        );
        assert_eq!(q.len(), 1, "just the words");
    }

    #[test]
    fn what_a_link_cannot_carry_is_listed() {
        assert_eq!(link("grailed", &s()).0.missing, ["lowest price", "highest price", "newest first"]);
        assert!(link("depop", &s()).0.missing.is_empty());
        assert!(link(
            "grailed",
            &Search {
                min: None,
                max: None,
                sort: Sort::Best,
                ..s()
            }
        )
        .0
        .missing
        .is_empty());
    }

    #[test]
    fn config_replaces_a_site_or_adds_one_and_must_be_https() {
        let c = "[[site]]\nid='depop'\nname='Depop'\nurl='https://www.depop.com/x/'\nwords='z'\n[[site]]\nid='new'\nname='New'\nurl='https://new.example/s'\nwords='q'";
        let a = all(c).unwrap();
        assert_eq!(a.iter().filter(|x| x.id == "depop").count(), 1);
        assert_eq!(a.iter().find(|x| x.id == "depop").unwrap().words, "z");
        assert_eq!(a.last().unwrap().id, "new");
        assert!(all("[[site]]\nid='a'\nname='A'\nurl='file:///c:/x'\nwords='q'").is_err());
    }

    #[test]
    fn picking_sites() {
        let a = all("").unwrap();
        let ids = |s: &Search| picked(&a, s).map(|v| v.iter().map(|x| x.id.clone()).collect::<Vec<_>>());
        assert_eq!(ids(&s()).unwrap(), ["depop", "grailed", "poshmark", "mercari", "ebay"], "Vinted and Facebook are off unless picked");
        assert_eq!(
            ids(&Search {
                sites: vec!["facebook".into(), "depop".into()],
                ..s()
            })
            .unwrap(),
            ["depop", "facebook"]
        );
        assert!(ids(&Search {
            sites: vec!["nope".into()],
            ..s()
        })
        .unwrap_err()
        .contains("nope"));
    }

    #[test]
    fn a_search_with_no_sites_picked_has_no_vinted_link() {
        let a = all("").unwrap();
        let p = picked(&a, &s()).unwrap();
        assert!(p.iter().all(|x| !x.link(&s()).unwrap().url.contains("vinted")));
        assert!(!pictures(&p, &s()).contains("vinted"));
    }

    #[test]
    fn pictures_cover_the_picked_sites() {
        let a = all("").unwrap();
        let p = picked(
            &a,
            &Search {
                sites: vec!["grailed".into(), "depop".into()],
                ..s()
            },
        )
        .unwrap();
        let u = Url::parse(&pictures(&p, &s())).unwrap();
        assert_eq!(
            u.query_pairs().find(|(k, _)| k == "q").unwrap().1,
            "carhartt detroit jacket L (site:depop.com OR site:grailed.com)"
        );
    }

    #[test]
    fn listing_links_are_named_by_real_host_only() {
        let a = all("").unwrap();
        let n = |u: &str| site_of(&a, &Url::parse(u).unwrap());
        assert_eq!(n("https://www.depop.com/products/x/"), "Depop");
        assert_eq!(n("https://notdepop.com/x"), "notdepop.com");
    }

    #[test]
    fn unusable_searches_say_why() {
        assert!(Search::default().check().is_err());
        assert!(Search {
            min: Some(90.0),
            max: Some(20.0),
            ..s()
        }
        .check()
        .unwrap_err()
        .contains("above"));
        assert!(Search {
            max: Some(-1.0),
            min: None,
            ..s()
        }
        .check()
        .is_err());
        assert!(s().check().is_ok());
    }
}
