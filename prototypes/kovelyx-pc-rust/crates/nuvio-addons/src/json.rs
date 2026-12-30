//! Lenient JSON accessors shared by the addon parsers.
//!
//! NuvioDesktop parses addon payloads with `kotlinx.serialization`'s `jsonPrimitive.contentOrNull`
//! and `ignoreUnknownKeys`, so strings, numbers and booleans are all accepted where a string is
//! expected and missing fields are defaults, never errors. These helpers reproduce that.

use serde_json::{Map, Value};

/// `jsonPrimitive.contentOrNull`: strings, numbers and booleans as text; null and containers are
/// `None`.
pub fn string(object: &Map<String, Value>, name: &str) -> Option<String> {
    match object.get(name)? {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        _ => None,
    }
}

/// A trimmed, non-empty string.
pub fn text(object: &Map<String, Value>, name: &str) -> Option<String> {
    let value = string(object, name)?;
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// `jsonPrimitive.booleanOrNull`.
pub fn boolean(object: &Map<String, Value>, name: &str) -> Option<bool> {
    match object.get(name)? {
        Value::Bool(value) => Some(*value),
        Value::String(value) => match value.trim().to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// `jsonPrimitive.intOrNull` (or a numeric string, as the addon clients send both).
pub fn int(object: &Map<String, Value>, name: &str) -> Option<i32> {
    i64_value(object, name).and_then(|value| i32::try_from(value).ok())
}

/// `jsonPrimitive.longOrNull` (or a numeric string).
pub fn long(object: &Map<String, Value>, name: &str) -> Option<i64> {
    i64_value(object, name)
}

fn i64_value(object: &Map<String, Value>, name: &str) -> Option<i64> {
    match object.get(name)? {
        Value::Number(value) => value.as_i64(),
        Value::String(value) => value.trim().parse::<i64>().ok(),
        _ => None,
    }
}

/// A whole number sent as a number or as text; `None` for fractions, negatives and junk.
pub fn whole_number(object: &Map<String, Value>, name: &str) -> Option<i32> {
    let value = object.get(name)?;
    match value {
        Value::String(text) => text.trim().parse::<i32>().ok().filter(|value| *value >= 0),
        Value::Number(_) => {
            let number = value.as_f64()?;
            if number >= 0.0 && number <= f64::from(i32::MAX) && number.fract() == 0.0 {
                Some(number as i32)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// A JSON array; anything else is empty.
pub fn array<'a>(object: &'a Map<String, Value>, name: &str) -> &'a [Value] {
    object
        .get(name)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// Non-blank strings of an array.
pub fn string_list(object: &Map<String, Value>, name: &str) -> Vec<String> {
    array(object, name)
        .iter()
        .filter_map(|element| match element {
            Value::String(value) => Some(value.trim().to_owned()),
            Value::Number(value) => Some(value.to_string()),
            Value::Bool(value) => Some(value.to_string()),
            _ => None,
        })
        .filter(|value| !value.is_empty())
        .collect()
}

/// `stringListOrCsv`: an array, or a comma-separated string.
pub fn string_list_or_csv(object: &Map<String, Value>, name: &str) -> Vec<String> {
    match object.get(name) {
        Some(Value::Array(_)) => string_list(object, name),
        Some(_) => match string(object, name) {
            Some(text) => text
                .split(',')
                .map(|part| part.trim().to_owned())
                .filter(|part| !part.is_empty())
                .collect(),
            None => Vec::new(),
        },
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn primitives_are_read_leniently() {
        let object = json!({
            "text": " value ",
            "number": 12,
            "flag": true,
            "object": {"a": 1},
            "list": ["a", " ", 2, null],
            "csv": "a, b ,,c"
        })
        .as_object()
        .cloned()
        .unwrap();
        assert_eq!(string(&object, "number").as_deref(), Some("12"));
        assert_eq!(text(&object, "text").as_deref(), Some("value"));
        assert_eq!(text(&object, "flag").as_deref(), Some("true"));
        assert_eq!(text(&object, "object"), None);
        assert_eq!(boolean(&object, "flag"), Some(true));
        assert_eq!(int(&object, "number"), Some(12));
        assert_eq!(long(&object, "number"), Some(12));
        assert_eq!(
            string_list(&object, "list"),
            vec!["a".to_string(), "2".to_string()]
        );
        assert_eq!(
            string_list_or_csv(&object, "csv"),
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );
        assert!(array(&object, "text").is_empty());
        assert_eq!(whole_number(&object, "number"), Some(12));
        assert_eq!(whole_number(json!({"v": 1.5}).as_object().unwrap(), "v"), None);
        assert_eq!(whole_number(json!({"v": "7"}).as_object().unwrap(), "v"), Some(7));
    }
}
