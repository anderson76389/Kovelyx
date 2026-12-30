//! SDH annotation filtering (`SubtitleSdhFilter.kt`), using the upstream regexes verbatim.

use fancy_regex::{Captures, Regex as FancyRegex};
use regex::Regex;
use std::sync::OnceLock;

fn square_brackets() -> &'static FancyRegex {
    static RE: OnceLock<FancyRegex> = OnceLock::new();
    RE.get_or_init(|| FancyRegex::new(r"\[[^]]*][ \t]*").expect("square brackets"))
}

fn parentheses() -> &'static FancyRegex {
    static RE: OnceLock<FancyRegex> = OnceLock::new();
    RE.get_or_init(|| {
        FancyRegex::new(
            r#"(?:\((?=[A-Za-z0-9 '#.,"\\\-\r\n]*\))(?![0-9]*\))[^)]*\)|（(?=[A-Za-z0-9 '#.,"\\\-\r\n]*）)(?![0-9]*）)[^）]*）)[ \t]*"#,
        )
        .expect("parentheses")
    })
}

fn speaker_label() -> &'static FancyRegex {
    static RE: OnceLock<FancyRegex> = OnceLock::new();
    RE.get_or_init(|| {
        FancyRegex::new(r"(?m)^([ \t]*-[ \t]*)?(?:[A-Za-z0-9 ()'#.,]+|\[[^]\r\n]*]):(?=\s|$)[ \t]*")
            .expect("speaker label")
    })
}

pub(crate) fn filter(text: &str) -> Option<String> {
    let speaker = speaker_label()
        .replace_all(text, |caps: &Captures| {
            caps.get(1).map(|m| m.as_str().to_string()).unwrap_or_default()
        })
        .into_owned();
    let filtered = square_brackets().replace_all(&speaker, "").into_owned();
    let filtered = parentheses().replace_all(&filtered, "").into_owned();
    let lines: Vec<&str> = filtered
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter(|line| line.chars().any(|ch| !ch.is_whitespace() && ch != '-'))
        .collect();
    let joined = lines.join("\n");
    (!joined.trim().is_empty()).then_some(joined)
}

pub(crate) fn music_only_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[\s♪♫#*~-]*$").expect("music only"))
}

pub(crate) fn music_line_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*[♪♫#].*|.*[♪♫]\s*$").expect("music line"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_sdh_annotations_but_keeps_dialogue() {
        assert_eq!(filter("[door slams] Hello").as_deref(), Some("Hello"));
        assert_eq!(filter("John: Hi there").as_deref(), Some("Hi there"));
        assert_eq!(filter("- [Mary]: Bye").as_deref(), Some("- Bye"));
        assert_eq!(filter("(laughs) OK").as_deref(), Some("OK"));
        assert_eq!(filter("(1984)").as_deref(), Some("(1984)"));
        assert_eq!(filter("[door slams]").as_deref(), None);
        assert_eq!(filter("[door\nslams]").as_deref(), None);
        assert_eq!(filter("(two\nlines)").as_deref(), None);
        assert_eq!(filter("  - John: Hi").as_deref(), Some("  - Hi"));
        assert_eq!(filter("[Mary]John: Hi").as_deref(), Some("John: Hi"));
    }
}
