//! `DebridStreamTemplateEngine`: `{field::op::op}` placeholders, `{condition["then"||"else"]}`
//! branches and the transforms the stream name and description templates use.

use std::collections::HashMap;

/// A template value (`Any?` in the upstream map).
#[derive(Debug, Clone, PartialEq)]
pub enum TemplateValue {
    Null,
    Text(String),
    Bool(bool),
    Int(i64),
    /// `DebridTemplateBytes`.
    Bytes(i64),
    List(Vec<TemplateValue>),
}

impl From<Option<String>> for TemplateValue {
    fn from(value: Option<String>) -> Self {
        value.map_or(Self::Null, Self::Text)
    }
}

impl From<Option<i64>> for TemplateValue {
    fn from(value: Option<i64>) -> Self {
        value.map_or(Self::Null, Self::Int)
    }
}

impl From<Option<bool>> for TemplateValue {
    fn from(value: Option<bool>) -> Self {
        value.map_or(Self::Null, Self::Bool)
    }
}

pub type TemplateValues = HashMap<&'static str, TemplateValue>;

/// `render`.
pub fn render(template: &str, values: &TemplateValues) -> String {
    if template.is_empty() {
        return String::new();
    }
    let bytes = template.as_bytes();
    let mut out = String::new();
    let mut index = 0;
    while index < template.len() {
        let Some(start) = template[index..].find('{').map(|offset| index + offset) else {
            out.push_str(&template[index..]);
            break;
        };
        out.push_str(&template[index..start]);
        let Some(end) = find_placeholder_end(bytes, start + 1) else {
            out.push_str(&template[start..]);
            break;
        };
        out.push_str(&render_expression(&template[start + 1..end], values));
        index = end + 1;
    }
    out
}

fn render_expression(expression: &str, values: &TemplateValues) -> String {
    if let Some(bracket) = find_top_level_char(expression, b'[')
        && expression.ends_with(']')
    {
        let condition = &expression[..bracket];
        let (then, otherwise) = parse_branches(&expression[bracket + 1..expression.len() - 1]);
        let selected = if evaluate_condition(condition, values) {
            then
        } else {
            otherwise
        };
        return render(&selected, values);
    }
    let tokens = split_ops(expression);
    let Some(first) = tokens.first() else {
        return String::new();
    };
    let mut value = lookup(values, first);
    for op in &tokens[1..] {
        value = apply_transform(value, op);
    }
    value_to_text(&value)
}

fn lookup(values: &TemplateValues, field: &str) -> TemplateValue {
    values.get(field).cloned().unwrap_or(TemplateValue::Null)
}

fn is_field_path(token: &str) -> bool {
    token.starts_with("stream.") || token.starts_with("service.") || token.starts_with("addon.")
}

fn evaluate_condition(expression: &str, values: &TemplateValues) -> bool {
    let tokens: Vec<String> = split_ops(expression)
        .into_iter()
        .filter(|token| !token.trim().is_empty())
        .collect();
    if tokens.is_empty() {
        return false;
    }
    let mut groups: Vec<Vec<bool>> = Vec::new();
    let mut current: Vec<bool> = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        match tokens[index].as_str() {
            "or" => {
                groups.push(std::mem::take(&mut current));
                index += 1;
            }
            "and" => index += 1,
            field => {
                let field = field.to_owned();
                index += 1;
                let mut ops = Vec::new();
                while index < tokens.len()
                    && tokens[index] != "and"
                    && tokens[index] != "or"
                    && !is_field_path(&tokens[index])
                {
                    ops.push(tokens[index].clone());
                    index += 1;
                }
                current.push(evaluate_single_condition(&lookup(values, &field), &ops));
            }
        }
    }
    groups.push(current);
    groups
        .iter()
        .any(|group| !group.is_empty() && group.iter().all(|value| *value))
}

fn evaluate_single_condition(value: &TemplateValue, ops: &[String]) -> bool {
    if ops.is_empty() {
        return is_truthy(value);
    }
    let mut result = false;
    let mut has_result = false;
    for op in ops {
        let op = op.as_str();
        if op == "exists" {
            result = exists(value);
        } else if op == "istrue" {
            result = if has_result {
                result
            } else {
                as_boolean(value) == Some(true)
            };
        } else if op == "isfalse" {
            result = if has_result {
                !result
            } else {
                as_boolean(value) == Some(false)
            };
        } else if let Some(rest) = op.strip_prefix("~=") {
            result = contains_text(value, rest.trim());
        } else if let Some(rest) = op.strip_prefix('~') {
            result = contains_text(value, rest.trim());
        } else if let Some(rest) = op.strip_prefix('=') {
            result = equals_text(value, rest.trim());
        } else if let Some(rest) = op.strip_prefix(">=") {
            result = compare_number(value, rest, |left, right| left >= right);
        } else if let Some(rest) = op.strip_prefix("<=") {
            result = compare_number(value, rest, |left, right| left <= right);
        } else if let Some(rest) = op.strip_prefix('>') {
            result = compare_number(value, rest, |left, right| left > right);
        } else if let Some(rest) = op.strip_prefix('<') {
            result = compare_number(value, rest, |left, right| left < right);
        } else {
            continue;
        }
        has_result = true;
    }
    result
}

fn apply_transform(value: TemplateValue, op: &str) -> TemplateValue {
    match op {
        "title" => TemplateValue::Text(title_cased(&value_to_text(&value))),
        "lower" => TemplateValue::Text(value_to_text(&value).to_lowercase()),
        "upper" => TemplateValue::Text(value_to_text(&value).to_uppercase()),
        "bytes" => TemplateValue::Text(as_number(&value).map(format_bytes).unwrap_or_default()),
        "time" => TemplateValue::Text(as_number(&value).map(format_time).unwrap_or_default()),
        _ if op.starts_with("join(") => {
            let separator = parse_args(op).into_iter().next().unwrap_or_else(|| ", ".into());
            match &value {
                TemplateValue::List(items) => TemplateValue::Text(
                    items
                        .iter()
                        .map(value_to_text)
                        .filter(|text| !text.trim().is_empty())
                        .collect::<Vec<_>>()
                        .join(&separator),
                ),
                other => TemplateValue::Text(value_to_text(other)),
            }
        }
        _ if op.starts_with("replace(") => {
            let args = parse_args(op);
            let text = value_to_text(&value);
            if args.len() < 2 {
                TemplateValue::Text(text)
            } else {
                TemplateValue::Text(text.replace(&args[0], &args[1]))
            }
        }
        _ => value,
    }
}

fn find_placeholder_end(text: &[u8], start: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    let mut index = start;
    while index < text.len() {
        let char = text[index];
        if let Some(open) = quote {
            if char == open && (index == 0 || text[index - 1] != b'\\') {
                quote = None;
            }
        } else {
            match char {
                b'\'' | b'"' => quote = Some(char),
                b'}' => return Some(index),
                _ => {}
            }
        }
        index += 1;
    }
    None
}

fn find_top_level_char(text: &str, target: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut quote: Option<u8> = None;
    let mut depth = 0usize;
    for (index, &char) in bytes.iter().enumerate() {
        if let Some(open) = quote {
            if char == open && (index == 0 || bytes[index - 1] != b'\\') {
                quote = None;
            }
            continue;
        }
        match char {
            b'\'' | b'"' => quote = Some(char),
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            _ if char == target && depth == 0 => return Some(index),
            _ => {}
        }
    }
    None
}

fn split_ops(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut quote: Option<u8> = None;
    let mut depth = 0usize;
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        let char = bytes[index];
        if let Some(open) = quote {
            if char == open && (index == 0 || bytes[index - 1] != b'\\') {
                quote = None;
            }
            index += 1;
            continue;
        }
        match char {
            b'\'' | b'"' => quote = Some(char),
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b':' if depth == 0 && bytes.get(index + 1) == Some(&b':') => {
                tokens.push(text[start..index].trim().to_owned());
                index += 2;
                start = index;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    tokens.push(text[start..].trim().to_owned());
    tokens.retain(|token| !token.is_empty());
    tokens
}

fn parse_branches(text: &str) -> (String, String) {
    match find_branch_separator(text) {
        None => (parse_quoted(text), String::new()),
        Some(split) => (parse_quoted(&text[..split]), parse_quoted(&text[split + 2..])),
    }
}

fn find_branch_separator(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut quote: Option<u8> = None;
    for (index, &char) in bytes.iter().enumerate() {
        if let Some(open) = quote {
            if char == open && (index == 0 || bytes[index - 1] != b'\\') {
                quote = None;
            }
            continue;
        }
        match char {
            b'\'' | b'"' => quote = Some(char),
            b'|' if bytes.get(index + 1) == Some(&b'|') => return Some(index),
            _ => {}
        }
    }
    None
}

fn parse_args(op: &str) -> Vec<String> {
    let (Some(start), Some(end)) = (op.find('('), op.rfind(')')) else {
        return Vec::new();
    };
    if end <= start {
        return Vec::new();
    }
    let body = &op[start + 1..end];
    let bytes = body.as_bytes();
    let mut args = Vec::new();
    let mut quote: Option<u8> = None;
    let mut arg_start = 0;
    for (index, &char) in bytes.iter().enumerate() {
        if let Some(open) = quote {
            if char == open && (index == 0 || bytes[index - 1] != b'\\') {
                quote = None;
            }
            continue;
        }
        match char {
            b'\'' | b'"' => quote = Some(char),
            b',' => {
                args.push(parse_quoted(&body[arg_start..index]));
                arg_start = index + 1;
            }
            _ => {}
        }
    }
    args.push(parse_quoted(&body[arg_start..]));
    args
}

fn parse_quoted(raw: &str) -> String {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    let unquoted = if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    unquoted
        .replace("\\n", "\n")
        .replace("\\\"", "\"")
        .replace("\\'", "'")
        .replace("\\\\", "\\")
}

fn exists(value: &TemplateValue) -> bool {
    match value {
        TemplateValue::Null => false,
        TemplateValue::Text(text) => !text.trim().is_empty(),
        TemplateValue::List(items) => !items.is_empty(),
        _ => true,
    }
}

fn is_truthy(value: &TemplateValue) -> bool {
    match value {
        TemplateValue::Bool(value) => *value,
        TemplateValue::Bytes(value) | TemplateValue::Int(value) => *value != 0,
        other => exists(other),
    }
}

fn as_boolean(value: &TemplateValue) -> Option<bool> {
    match value {
        TemplateValue::Bool(value) => Some(*value),
        TemplateValue::Text(text) => match text.as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn as_number(value: &TemplateValue) -> Option<f64> {
    match value {
        TemplateValue::Int(value) | TemplateValue::Bytes(value) => Some(*value as f64),
        TemplateValue::Text(text) => text.parse().ok(),
        _ => None,
    }
}

fn compare_number(value: &TemplateValue, raw_target: &str, compare: impl Fn(f64, f64) -> bool) -> bool {
    let Some(left) = as_number(value) else {
        return false;
    };
    let Ok(right) = raw_target.trim().parse::<f64>() else {
        return false;
    };
    compare(left, right)
}

fn equals_ignore_case(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

fn equals_text(value: &TemplateValue, target: &str) -> bool {
    match value {
        TemplateValue::List(items) => items
            .iter()
            .any(|item| equals_ignore_case(value_to_text(item).trim(), target)),
        other => equals_ignore_case(value_to_text(other).trim(), target),
    }
}

fn contains_text(value: &TemplateValue, target: &str) -> bool {
    let target = target.to_lowercase();
    match value {
        TemplateValue::List(items) => items
            .iter()
            .any(|item| value_to_text(item).to_lowercase().contains(&target)),
        other => value_to_text(other).to_lowercase().contains(&target),
    }
}

/// `valueToText`.
pub fn value_to_text(value: &TemplateValue) -> String {
    match value {
        TemplateValue::Null => String::new(),
        TemplateValue::Text(text) => text.clone(),
        TemplateValue::Bool(value) => value.to_string(),
        TemplateValue::Int(value) => value.to_string(),
        TemplateValue::Bytes(value) => format_bytes(*value as f64),
        TemplateValue::List(items) => items
            .iter()
            .map(value_to_text)
            .filter(|text| !text.trim().is_empty())
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn title_cased(text: &str) -> String {
    static WHITESPACE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    WHITESPACE
        .get_or_init(|| regex::Regex::new(r"\s+").expect("whitespace regex"))
        .split(text)
        .map(|word| {
            if word.trim().is_empty() {
                word.to_owned()
            } else {
                let lower = word.to_lowercase();
                let mut chars = lower.chars();
                match chars.next() {
                    Some(first) if first.is_lowercase() => {
                        first.to_uppercase().collect::<String>() + chars.as_str()
                    }
                    Some(first) => first.to_string() + chars.as_str(),
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `Math.round` (half up).
fn round_half_up(value: f64) -> i64 {
    (value + 0.5).floor() as i64
}

/// `formatBytes`: binary units, one decimal under 10.
pub fn format_bytes(value: f64) -> String {
    let bytes = value.abs();
    if bytes < 1024.0 {
        return format!("{} B", value as i64);
    }
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    let mut current = bytes;
    let mut unit: isize = -1;
    while current >= 1024.0 && unit < UNITS.len() as isize - 1 {
        current /= 1024.0;
        unit += 1;
    }
    let unit = unit.max(0) as usize;
    let signed = if value < 0.0 { -current } else { current };
    if signed >= 10.0 || signed % 1.0 == 0.0 {
        format!("{} {}", signed as i64, UNITS[unit])
    } else {
        let tenths = round_half_up(signed * 10.0);
        format!("{}.{} {}", tenths / 10, (tenths % 10).abs(), UNITS[unit])
    }
}

fn format_time(value: f64) -> String {
    let seconds = value as i64;
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let remaining = seconds % 60;
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {remaining}s")
    } else {
        format!("{remaining}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(entries: Vec<(&'static str, TemplateValue)>) -> TemplateValues {
        entries.into_iter().collect()
    }

    #[test]
    fn placeholders_branches_and_transforms() {
        let values = values(vec![
            ("stream.resolution", TemplateValue::Text("2160p".into())),
            ("service.shortName", TemplateValue::Text("TB".into())),
            ("service.cached", TemplateValue::Bool(true)),
            ("stream.size", TemplateValue::Bytes(8_589_934_592)),
            (
                "stream.audioTags",
                TemplateValue::List(vec![
                    TemplateValue::Text("DTS".into()),
                    TemplateValue::Text("".into()),
                ]),
            ),
            ("stream.title", TemplateValue::Text("the  dark KNIGHT".into())),
        ]);
        assert_eq!(
            render(
                crate::debrid::settings::formatter_defaults::NAME_TEMPLATE,
                &values
            ),
            "2160p TB Instant"
        );
        assert_eq!(render("{stream.size::bytes}", &values), "8 GB");
        assert_eq!(render("{stream.audioTags::join(' | ')}", &values), "DTS");
        assert_eq!(render("{stream.title::title}", &values), "The Dark Knight");
        assert_eq!(
            render("{service.cached::istrue[\"Ready\"||\"Not Ready\"]}", &values),
            "Ready"
        );
        assert_eq!(
            render(
                "{stream.missing::exists::or::stream.resolution::=2160p[\"4K\"||\"\"]}",
                &values
            ),
            "4K"
        );
        assert_eq!(render("{stream.size::>0[\"big\"||\"none\"]}", &values), "big");
        assert_eq!(render("{stream.resolution::replace('p', 'P')}", &values), "2160P");
        assert_eq!(render("{unterminated", &values), "{unterminated");
    }

    #[test]
    fn bytes_and_time_follow_kotlin_formatting() {
        assert_eq!(format_bytes(512.0), "512 B");
        assert_eq!(format_bytes(1536.0), "1.5 KB");
        assert_eq!(format_bytes(4_000_000_000.0), "3.7 GB");
        assert_eq!(format_bytes(40_000_000_000.0), "37 GB");
        assert_eq!(format_time(3_725.0), "1h 2m");
        assert_eq!(format_time(65.0), "1m 5s");
    }
}
