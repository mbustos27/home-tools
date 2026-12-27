//! WooCommerce's public Store API (`/wp-json/wc/store/v1`): one product by slug, and one
//! variation by id when the user named a variant. Prices are strings in the currency's minor
//! units (`currency_minor_unit`). Never a listing.

use crate::money;
use serde_json::{Map, Value};
use shop_core::model::Cents;

#[derive(Debug, Clone, PartialEq)]
pub struct WooProduct {
    pub id: u64,
    pub name: String,
    /// "simple", "variable", "variation", ...
    pub kind: String,
    pub permalink: Option<String>,
    pub image: Option<String>,
    pub price: Option<Cents>,
    pub regular: Option<Cents>,
    pub range: Option<(Cents, Cents)>,
    pub currency: String,
    pub in_stock: Option<bool>,
    pub attributes: Vec<WooAttr>,
    pub variations: Vec<WooVariation>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WooAttr {
    pub name: String,
    pub taxonomy: Option<String>,
    /// (name, slug)
    pub terms: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WooVariation {
    pub id: u64,
    /// (attribute name, value: a term slug, or the text of a custom attribute)
    pub attrs: Vec<(String, String)>,
}

impl WooProduct {
    pub fn is_variable(&self) -> bool {
        self.kind == "variable" || !self.variations.is_empty()
    }

    /// A variation's option names, using the parent's term names ("matte-black" -> "Matte Black").
    pub fn variation_values(&self, v: &WooVariation) -> Vec<String> {
        v.attrs
            .iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(name, value)| {
                let attr = self.attributes.iter().find(|a| a.name.eq_ignore_ascii_case(name) || a.taxonomy.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(name)));
                attr.and_then(|a| a.terms.iter().find(|(_, slug)| slug.eq_ignore_ascii_case(value)).map(|(n, _)| n.clone())).unwrap_or_else(|| value.clone())
            })
            .collect()
    }
}

fn s(o: &Map<String, Value>, k: &str) -> Option<String> {
    o.get(k).and_then(Value::as_str).map(|x| crate::html::collapse(&crate::html::decode_entities(x))).filter(|x| !x.is_empty())
}

/// A Store API product object.
pub fn parse_product(v: &Value) -> Result<WooProduct, String> {
    let o = v.as_object().ok_or("the answer isn't a product")?;
    let id = o.get("id").and_then(Value::as_u64).ok_or("the product has no id")?;
    let p = o.get("prices").and_then(Value::as_object).ok_or("the product has no prices")?;
    let minor = p.get("currency_minor_unit").and_then(Value::as_u64).unwrap_or(2) as u32;
    let conv = |x: Option<&Value>| x.and_then(money::json_int).and_then(|a| money::minor_to_cents(a, minor)).filter(|c| *c > 0);
    let range = p.get("price_range").and_then(Value::as_object).and_then(|r| Some((conv(r.get("min_amount"))?, conv(r.get("max_amount"))?)));
    let currency = s(p, "currency_code").map(|c| c.to_ascii_uppercase()).ok_or("the prices have no currency")?;
    let attributes = o
        .get("attributes")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_object)
                .map(|at| WooAttr {
                    name: s(at, "name").unwrap_or_default(),
                    taxonomy: s(at, "taxonomy"),
                    terms: at
                        .get("terms")
                        .and_then(Value::as_array)
                        .map(|t| t.iter().filter_map(Value::as_object).map(|t| (s(t, "name").unwrap_or_default(), s(t, "slug").unwrap_or_default())).collect())
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();
    let variations = o
        .get("variations")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_object)
                .filter_map(|v| {
                    let attrs = v.get("attributes").and_then(Value::as_array).map(|x| x.iter().filter_map(Value::as_object).map(|x| (s(x, "name").unwrap_or_default(), s(x, "value").unwrap_or_default())).collect()).unwrap_or_default();
                    Some(WooVariation { id: v.get("id").and_then(Value::as_u64)?, attrs })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(WooProduct {
        id,
        name: s(o, "name").ok_or("the product has no name")?,
        kind: s(o, "type").unwrap_or_default(),
        permalink: s(o, "permalink"),
        image: o.get("images").and_then(Value::as_array).and_then(|a| a.iter().filter_map(Value::as_object).find_map(|i| s(i, "src"))),
        price: conv(p.get("price")),
        regular: conv(p.get("regular_price")),
        range,
        currency,
        in_stock: o.get("is_in_stock").and_then(Value::as_bool),
        attributes,
        variations,
    })
}

/// The answer to `products?slug=...`: the product, or `None` when the store has none by that
/// slug. `Err` when the answer isn't the Store API's.
pub fn parse_slug_answer(body: &str) -> Result<Option<WooProduct>, String> {
    let t = body.trim_start();
    if t.starts_with('<') {
        return Err("the answer is a web page, not WooCommerce Store API data".into());
    }
    let v: Value = serde_json::from_str(t).map_err(|_| "the answer isn't JSON".to_string())?;
    let list = v.as_array().ok_or("the answer isn't a product list")?;
    match list.first() {
        None => Ok(None),
        Some(p) => parse_product(p).map(Some),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minor_units_and_missing_parts() {
        let p = parse_slug_answer(r#"[{"id":7,"name":"Tea &amp; Pot","type":"simple","prices":{"price":"1200","regular_price":"1500","currency_code":"jpy","currency_minor_unit":0},"is_in_stock":false}]"#)
            .unwrap()
            .unwrap();
        assert_eq!((p.name.as_str(), p.price, p.regular, p.currency.as_str(), p.in_stock), ("Tea & Pot", Some(120_000), Some(150_000), "JPY", Some(false)));
        assert_eq!(parse_slug_answer("[]").unwrap(), None);
        assert!(parse_slug_answer("{\"code\":\"rest_no_route\"}").is_err());
        assert!(parse_slug_answer("<html>").is_err());
        assert!(parse_slug_answer(r#"[{"id":1,"name":"x"}]"#).unwrap_err().contains("prices"));
    }
}
