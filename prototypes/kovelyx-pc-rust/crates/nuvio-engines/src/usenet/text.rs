//! `UsenetText.kt` and `UsenetText.jvm.kt`: text operations shared by the Usenet code.

use std::sync::LazyLock;

use regex::Regex;
use sha2::{Digest, Sha256};

/// `UsenetText.sha256Hex`: the lowercase hex SHA-256 of `value`'s UTF-8 bytes.
pub fn sha256_hex(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    let mut out = String::with_capacity(64);
    for byte in digest.iter() {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// `UsenetText.decomposed`: Unicode canonical decomposition (NFD).
pub fn decomposed(value: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    value.nfd().collect()
}

/// `UsenetText.composed`: Unicode canonical composition (NFC).
pub fn composed(value: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    value.nfc().collect()
}

/// `UsenetText.isLatinLetter`: whether `c` is a letter of the Latin script.
pub fn is_latin_letter(c: char) -> bool {
    use unicode_script::UnicodeScript;
    c.is_alphabetic() && c.script() == unicode_script::Script::Latin
}

/// Kotlin's `CharCategory` NON_SPACING_MARK, COMBINING_SPACING_MARK or ENCLOSING_MARK.
pub fn is_combining_mark(c: char) -> bool {
    unicode_normalization::char::is_combining_mark(c)
}

/// `UserPattern`: a pattern a user wrote in a sorting profile, matched case-insensitively.
/// Lookaround and backreferences are rejected (RE2J upstream, the `regex` crate here), so a
/// profile cannot make matching take exponential time.
#[derive(Debug, Clone)]
pub struct UserPattern(Regex);

impl UserPattern {
    pub fn new(value: &str) -> Result<Self, regex::Error> {
        regex::RegexBuilder::new(value)
            .case_insensitive(true)
            .size_limit(1 << 20)
            .build()
            .map(Self)
    }

    pub fn contains_match_in(&self, input: &str) -> bool {
        self.0.is_match(input)
    }
}

/// `isValidRankingPattern`: whether `value` compiles as a bounded-time pattern.
pub fn is_valid_ranking_pattern(value: &str) -> bool {
    UserPattern::new(value).is_ok()
}

/// `formatDecimal`: `value` with `decimals` digits after the point, halves rounded away from
/// zero, for display.
pub fn format_decimal(value: f64, decimals: u32) -> String {
    let factor = 10_i64.pow(decimals);
    let scaled = (value.abs() * factor as f64 + 0.5).floor() as i64;
    let whole = scaled / factor;
    let fraction = format!("{:0width$}", scaled % factor, width = decimals as usize);
    let sign = if value < 0.0 && scaled != 0 { "-" } else { "" };
    if decimals == 0 {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{fraction}")
    }
}

/// `LruMap`: keeps its `max` most recently used entries; reading an entry uses it.
#[derive(Debug, Clone)]
pub struct LruMap<K, V> {
    max: usize,
    /// Least recently used first.
    entries: Vec<(K, V)>,
}

impl<K: PartialEq, V> LruMap<K, V> {
    pub fn new(max: usize) -> Self {
        Self {
            max,
            entries: Vec::new(),
        }
    }

    pub fn get(&mut self, key: &K) -> Option<&V> {
        let index = self.entries.iter().position(|(known, _)| known == key)?;
        let entry = self.entries.remove(index);
        self.entries.push(entry);
        self.entries.last().map(|(_, value)| value)
    }

    /// Like [`LruMap::get`], for a change in place.
    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        let index = self.entries.iter().position(|(known, _)| known == key)?;
        let entry = self.entries.remove(index);
        self.entries.push(entry);
        self.entries.last_mut().map(|(_, value)| value)
    }

    pub fn set(&mut self, key: K, value: V) {
        self.entries.retain(|(known, _)| *known != key);
        self.entries.push((key, value));
        if self.entries.len() > self.max {
            self.entries.remove(0);
        }
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        let index = self.entries.iter().position(|(known, _)| known == key)?;
        Some(self.entries.remove(index).1)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

static TEMPLATE_PLACEHOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"%%|%(?:([0-9]+)[$])?s").expect("template placeholder"));

/// `fillTemplate`: `template` with its `%1$s`, `%2$s`... (or plain `%s`) placeholders replaced
/// by `args`, as `String.format` fills a translated string's arguments. `%%` writes a percent
/// sign. A missing argument is written as `null`, as Kotlin's `toString()` of a missing one.
pub fn fill_template(template: &str, args: &[&str]) -> String {
    let mut next = 0;
    TEMPLATE_PLACEHOLDER
        .replace_all(template, |captures: &regex::Captures<'_>| {
            if &captures[0] == "%%" {
                return "%".to_owned();
            }
            let index = match captures.get(1) {
                Some(position) => position.as_str().parse::<usize>().unwrap_or(0).wrapping_sub(1),
                None => {
                    next += 1;
                    next - 1
                }
            };
            args.get(index)
                .map_or_else(|| "null".to_owned(), |arg| (*arg).to_owned())
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_is_lowercase_hex() {
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn decimals_round_halves_away_from_zero() {
        assert_eq!(format_decimal(1.25, 1), "1.3");
        assert_eq!(format_decimal(-1.25, 1), "-1.3");
        assert_eq!(format_decimal(-0.04, 1), "0.0");
        assert_eq!(format_decimal(2.5, 0), "3");
        assert_eq!(format_decimal(12.0, 2), "12.00");
    }

    #[test]
    fn lru_map_keeps_the_most_recently_used() {
        let mut map = LruMap::new(2);
        map.set("a", 1);
        map.set("b", 2);
        assert_eq!(map.get(&"a"), Some(&1));
        map.set("c", 3);
        assert_eq!(map.get(&"b"), None);
        assert_eq!(map.get(&"a"), Some(&1));
        assert_eq!(map.len(), 2);
    }

    #[test]
    fn templates_fill_positional_and_plain_placeholders() {
        assert_eq!(fill_template("%1$s of %2$s", &["3", "5"]), "3 of 5");
        assert_eq!(fill_template("%s and %s, 100%%", &["a", "b"]), "a and b, 100%");
        assert_eq!(fill_template("%2$s", &["a"]), "null");
    }

    #[test]
    fn user_patterns_are_case_insensitive_and_reject_lookaround() {
        assert!(
            UserPattern::new("remux")
                .unwrap()
                .contains_match_in("A.REMUX.mkv")
        );
        assert!(!is_valid_ranking_pattern("(?=x)"));
        assert!(!is_valid_ranking_pattern(r"(a)\1"));
        assert!(is_valid_ranking_pattern("(?:^|[ ._-])proper[0-9]*"));
    }
}
