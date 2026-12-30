//! Reader for Java `.properties` files (`java.util.Properties.load`), the format of
//! NuvioDesktop's `DesktopStorage` stores.
//!
//! Supports `#`/`!` comments, `=`/`:`/whitespace separators, line continuations, and the
//! `\t \n \r \f \uXXXX` escapes (surrogate pairs included); any other escaped character
//! stands for itself (`\:`, `\=`, `\\`, `\ `).

use std::collections::HashMap;

/// Parses a `.properties` document. Later keys override earlier ones, as in Java.
pub fn parse_properties(input: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for logical in logical_lines(input) {
        let (key, value) = split_key_value(&logical);
        map.insert(unescape(&key), unescape(&value));
    }
    map
}

/// Joins physical lines into logical ones: a line ending in an odd number of backslashes
/// continues on the next line, whose leading whitespace is dropped.
fn logical_lines(input: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut continuing = false;
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    for raw in normalized.split('\n') {
        let line = if continuing {
            raw.trim_start_matches([' ', '\t', '\u{c}'])
        } else {
            raw
        };
        if !continuing {
            let trimmed = line.trim_start_matches([' ', '\t', '\u{c}']);
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
                continue;
            }
            current = trimmed.to_string();
        } else {
            current.push_str(line);
        }
        let trailing = current.chars().rev().take_while(|c| *c == '\\').count();
        if trailing % 2 == 1 {
            current.pop();
            continuing = true;
        } else {
            continuing = false;
            lines.push(std::mem::take(&mut current));
        }
    }
    if continuing && !current.is_empty() {
        lines.push(current);
    }
    lines
}

/// Splits at the first unescaped `=`, `:` or whitespace (whitespace around a following
/// `=`/`:` is part of the separator).
fn split_key_value(line: &str) -> (String, String) {
    let chars: Vec<char> = line.chars().collect();
    let mut index = 0;
    let mut escaped = false;
    while index < chars.len() {
        let c = chars[index];
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '=' || c == ':' || c == ' ' || c == '\t' || c == '\u{c}' {
            break;
        }
        index += 1;
    }
    let key: String = chars[..index].iter().collect();
    let mut rest = index;
    while rest < chars.len() && matches!(chars[rest], ' ' | '\t' | '\u{c}') {
        rest += 1;
    }
    if rest < chars.len() && matches!(chars[rest], '=' | ':') {
        rest += 1;
        while rest < chars.len() && matches!(chars[rest], ' ' | '\t' | '\u{c}') {
            rest += 1;
        }
    }
    let value: String = chars[rest..].iter().collect();
    (key, value)
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    let mut pending_high: Option<u16> = None;
    while let Some(c) = chars.next() {
        if c != '\\' {
            flush_high(&mut out, &mut pending_high);
            out.push(c);
            continue;
        }
        let Some(next) = chars.next() else { break };
        match next {
            'u' => {
                let hex: String = chars.by_ref().take(4).collect();
                match u16::from_str_radix(&hex, 16) {
                    Ok(unit) if (0xD800..0xDC00).contains(&unit) => {
                        flush_high(&mut out, &mut pending_high);
                        pending_high = Some(unit);
                    }
                    Ok(unit) if (0xDC00..0xE000).contains(&unit) => match pending_high.take() {
                        Some(high) => out.push_str(
                            &String::from_utf16(&[high, unit]).unwrap_or_else(|_| "\u{FFFD}".into()),
                        ),
                        None => out.push('\u{FFFD}'),
                    },
                    Ok(unit) => {
                        flush_high(&mut out, &mut pending_high);
                        out.push(char::from_u32(u32::from(unit)).unwrap_or('\u{FFFD}'));
                    }
                    Err(_) => {
                        flush_high(&mut out, &mut pending_high);
                        out.push('\u{FFFD}');
                    }
                }
            }
            't' => push_plain(&mut out, &mut pending_high, '\t'),
            'n' => push_plain(&mut out, &mut pending_high, '\n'),
            'r' => push_plain(&mut out, &mut pending_high, '\r'),
            'f' => push_plain(&mut out, &mut pending_high, '\u{c}'),
            other => push_plain(&mut out, &mut pending_high, other),
        }
    }
    flush_high(&mut out, &mut pending_high);
    out
}

fn push_plain(out: &mut String, pending_high: &mut Option<u16>, c: char) {
    flush_high(out, pending_high);
    out.push(c);
}

fn flush_high(out: &mut String, pending_high: &mut Option<u16>) {
    if pending_high.take().is_some() {
        out.push('\u{FFFD}');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_java_properties_syntax() {
        let input = "#Mon Dec 11 12:00:00 WET 2026\n\
            ! another comment\n\
            installed_addon_urls_1=[\"https\\://a.invalid/manifest.json\"]\n\
            key\\ with\\ spaces = value with spaces  \n\
            colon:sep\n\
            spaced    value\n\
            empty=\n\
            multi = first \\\n    second\n\
            unicode=caf\\u00E9 \\uD83C\\uDFAC\n\
            escapes=tab\\tnew\\nline\\\\back\n";
        let map = parse_properties(input);
        assert_eq!(
            map["installed_addon_urls_1"],
            r#"["https://a.invalid/manifest.json"]"#
        );
        assert_eq!(map["key with spaces"], "value with spaces  ");
        assert_eq!(map["colon"], "sep");
        assert_eq!(map["spaced"], "value");
        assert_eq!(map["empty"], "");
        assert_eq!(map["multi"], "first second");
        assert_eq!(map["unicode"], "café 🎬");
        assert_eq!(map["escapes"], "tab\tnew\nline\\back");
        assert_eq!(map.len(), 8);
    }

    #[test]
    fn handles_crlf_and_later_keys_win() {
        let map = parse_properties("a=1\r\nb=2\r\na=3\r\nc=x \\\r\n  y\r\n");
        assert_eq!(map["a"], "3");
        assert_eq!(map["b"], "2");
        assert_eq!(map["c"], "x y");
        assert!(parse_properties("").is_empty());
    }

    #[test]
    fn even_trailing_backslashes_do_not_continue() {
        let map = parse_properties("path=C\\:\\\\\nnext=1\n");
        assert_eq!(map["path"], "C:\\");
        assert_eq!(map["next"], "1");
    }
}
