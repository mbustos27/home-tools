//! Tolerant readers for fields other tools write. The inventory has `"UsedGB": ""` when it does not know a number, Python writes `""` into history lines, a count may arrive as a string:
//! a wrongly typed field must become "unknown" (None), never make the whole record vanish (review finding 1: 7 of the 14 real inventory entries have `"UsedGB": ""`).
use serde::{Deserialize, Deserializer};
use serde_json::Value;

fn value<'de, D: Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
    Value::deserialize(d)
}

fn number_of(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|x| x.is_finite())
}

pub fn f64_opt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    Ok(number_of(&value(d)?))
}

pub fn i64_opt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    Ok(number_of(&value(d)?).filter(|x| x.abs() < 9.0e15).map(|x| x.round() as i64))
}

pub fn string_opt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match value(d)? {
        Value::String(s) => Some(s),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    })
}

pub fn string_default<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(string_opt(d)?.unwrap_or_default())
}

fn bool_of(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_f64().map(|x| x != 0.0),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "y" | "1" => Some(true),
            "false" | "no" | "n" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

pub fn bool_opt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    Ok(bool_of(&value(d)?))
}

pub fn bool_default<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(bool_of(&value(d)?).unwrap_or(false))
}

/// A list of strings; null, a missing list or a single string all become a (possibly one-item) list rather than an error.
pub fn strings<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Ok(match value(d)? {
        Value::Array(items) => {
            items.into_iter().filter_map(|i| if i.is_null() { None } else { Some(if let Value::String(s) = i { s } else { i.to_string() }) }).collect()
        }
        Value::String(s) if !s.is_empty() => vec![s],
        _ => Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    #[derive(Deserialize, Default, Debug, PartialEq)]
    #[serde(default)]
    struct T {
        #[serde(deserialize_with = "super::f64_opt")]
        f: Option<f64>,
        #[serde(deserialize_with = "super::i64_opt")]
        i: Option<i64>,
        #[serde(deserialize_with = "super::string_opt")]
        s: Option<String>,
        #[serde(deserialize_with = "super::bool_default")]
        b: bool,
        #[serde(deserialize_with = "super::strings")]
        l: Vec<String>,
    }

    fn t(json: &str) -> T {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn numbers_may_be_numbers_numeric_strings_or_empty() {
        assert_eq!(t(r#"{"f": 3}"#).f, Some(3.0));
        assert_eq!(t(r#"{"f": 3.5}"#).f, Some(3.5));
        assert_eq!(t(r#"{"f": " 3.5 "}"#).f, Some(3.5));
        assert_eq!(t(r#"{"f": ""}"#).f, None, "The inventory holds an empty string for an unknown number");
        assert_eq!(t(r#"{"f": null}"#).f, None);
        assert_eq!(t(r#"{"f": "abc"}"#).f, None);
        assert_eq!(t(r#"{"f": [1]}"#).f, None);
        assert_eq!(t(r#"{}"#).f, None);
        assert_eq!(t(r#"{"f": "NaN"}"#).f, None, "a non-finite number is unknown");
        assert_eq!(t(r#"{"f": "inf"}"#).f, None);
    }

    #[test]
    fn integers_round_and_refuse_absurd_values() {
        assert_eq!(t(r#"{"i": 2}"#).i, Some(2));
        assert_eq!(t(r#"{"i": "7"}"#).i, Some(7));
        assert_eq!(t(r#"{"i": 2.6}"#).i, Some(3));
        assert_eq!(t(r#"{"i": ""}"#).i, None);
        assert_eq!(t(r#"{"i": 1e300}"#).i, None);
    }

    #[test]
    fn strings_bools_and_lists_never_fail() {
        assert_eq!(t(r#"{"s": 12}"#).s, Some("12".to_string()));
        assert_eq!(t(r#"{"s": null}"#).s, None);
        assert!(t(r#"{"b": "True"}"#).b && t(r#"{"b": 1}"#).b && !t(r#"{"b": "no"}"#).b && !t(r#"{"b": null}"#).b && !t(r#"{"b": "maybe"}"#).b);
        assert_eq!(t(r#"{"l": null}"#).l, Vec::<String>::new());
        assert_eq!(t(r#"{"l": "one"}"#).l, ["one"]);
        assert_eq!(t(r#"{"l": ["a", 2, null]}"#).l, ["a", "2"]);
        assert_eq!(t(r#"{"l": 5}"#).l, Vec::<String>::new());
    }
}
