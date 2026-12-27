//! Shopify's documented Ajax product endpoint, `/{locale}/products/{handle}.js`: one product,
//! prices in integer cents of the presentment currency (which the answer doesn't name).
//! shop-hub never asks for `/products.json` or pages through a catalog.

use crate::money;
use serde_json::{Map, Value};
use shop_core::model::Cents;

#[derive(Debug, Clone, PartialEq)]
pub struct JsProduct {
    pub title: String,
    pub handle: String,
    pub image: Option<String>,
    pub variants: Vec<JsVariant>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JsVariant {
    pub id: Option<u64>,
    pub title: String,
    /// option1..option3 ("Matte Black", "Large").
    pub values: Vec<String>,
    pub price: Option<Cents>,
    pub compare_at: Option<Cents>,
    pub available: Option<bool>,
    pub image: Option<String>,
}

/// A Shopify image address: "//cdn.shopify.com/..." becomes https.
pub fn image_url(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    Some(if let Some(rest) = s.strip_prefix("//") { format!("https://{rest}") } else { s.to_string() })
}

/// Integer cents in `.js`; a decimal string ("59.99") is read as dollars, in case a theme
/// proxy answers in the `.json` style.
fn cents(v: Option<&Value>) -> Option<Cents> {
    match v? {
        Value::Number(n) => n.as_i64().filter(|c| *c >= 0),
        Value::String(s) if s.contains('.') => money::parse_decimal(s),
        Value::String(s) => money::json_int(&Value::String(s.clone())),
        _ => None,
    }
}

fn str_of(o: &Map<String, Value>, k: &str) -> Option<String> {
    o.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

fn image_of(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => image_url(s),
        Value::Object(o) => o.get("src").and_then(Value::as_str).and_then(image_url),
        Value::Array(a) => a.iter().find_map(|x| image_of(Some(x))),
        _ => None,
    }
}

/// A `/products/{handle}.js` answer. `Err` says why it isn't one, so the caller can treat the
/// store as "not Shopify" and read the page instead.
pub fn parse_js(body: &str) -> Result<JsProduct, String> {
    let t = body.trim_start();
    if t.starts_with('<') {
        return Err("the answer is a web page, not Shopify product data".into());
    }
    let v: Value = serde_json::from_str(t).map_err(|_| "the answer isn't JSON".to_string())?;
    let o = v.as_object().ok_or("the answer isn't one product")?;
    let list = o.get("variants").and_then(Value::as_array).ok_or("the answer has no variants")?;
    let title = str_of(o, "title").ok_or("the product has no title")?;
    let mut variants = Vec::new();
    for x in list {
        let Some(vo) = x.as_object() else { continue };
        let mut values: Vec<String> = match vo.get("options").and_then(Value::as_array) {
            Some(a) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
            None => vec![],
        };
        if values.is_empty() {
            values = ["option1", "option2", "option3"].iter().filter_map(|k| str_of(vo, k)).collect();
        }
        let price = cents(vo.get("price"));
        variants.push(JsVariant {
            id: vo.get("id").and_then(Value::as_u64),
            title: str_of(vo, "title").unwrap_or_else(|| values.join(" / ")),
            values,
            price,
            compare_at: cents(vo.get("compare_at_price")).filter(|c| price.is_some_and(|p| *c > p)),
            available: vo.get("available").and_then(Value::as_bool),
            image: image_of(vo.get("featured_image")),
        });
    }
    if variants.is_empty() {
        return Err("the product lists no variants".into());
    }
    Ok(JsProduct {
        title,
        handle: str_of(o, "handle").unwrap_or_default(),
        image: image_of(o.get("featured_image")).or_else(|| image_of(o.get("images"))),
        variants,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_shopify_is_said_plainly() {
        assert!(parse_js("<!doctype html><html>").unwrap_err().contains("web page"));
        assert!(parse_js("{\"title\":\"x\"}").unwrap_err().contains("no variants"));
        assert!(parse_js("[]").is_err());
        assert!(parse_js("nope").is_err());
    }

    #[test]
    fn compare_at_only_when_higher_and_images_get_https() {
        let p = parse_js(r#"{"title":"T","handle":"t","featured_image":"//cdn.shop.test/a.jpg",
            "variants":[{"id":1,"title":"A","price":1000,"compare_at_price":1000,"available":true},
                        {"id":2,"title":"B","price":"12.50","compare_at_price":null,"available":false,"featured_image":{"src":"//cdn.shop.test/b.jpg"}}]}"#)
        .unwrap();
        assert_eq!(p.image.as_deref(), Some("https://cdn.shop.test/a.jpg"));
        assert_eq!((p.variants[0].price, p.variants[0].compare_at), (Some(1000), None));
        assert_eq!((p.variants[1].price, p.variants[1].available), (Some(1250), Some(false)));
        assert_eq!(p.variants[1].image.as_deref(), Some("https://cdn.shop.test/b.jpg"));
    }
}
