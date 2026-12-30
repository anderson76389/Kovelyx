//! Port of `SubtitleLanguageMatching` (`PlayerSubtitleMatching.kt` at `3bc13a527`): the language
//! matching used to pick subtitle tracks, including its Portuguese/Spanish variant tags. Kept 1:1,
//! quirks included (a Spanish name containing "la" counts as Latin American).

pub(crate) const BRAZILIAN_TAGS: &[&str] = &[
    "pt-br",
    "pt_br",
    "pob",
    "brazilian",
    "brazil",
    "brasil",
    "brasileiro",
    " br",
];
pub(crate) const EUROPEAN_PT_TAGS: &[&str] = &[
    "pt-pt", "pt_pt", "iberian", "european", "portugal", "europeu", " eu",
];
pub(crate) const LATINO_TAGS: &[&str] = &[
    "es-419",
    "es_419",
    "es-la",
    "es-lat",
    "latino",
    "latinoamerica",
    "latinoamericano",
    "latam",
    "lat am",
    "latin america",
];
pub(crate) const CASTILIAN_TAGS: &[&str] = &[
    "es-es",
    "es_es",
    "castilian",
    "castellano",
    "spain",
    "españa",
    "espana",
    "iberian",
];
pub(crate) const INDONESIAN_TAGS: &[&str] = &["indonesia", "indonesian", "bahasa indonesia"];

/// `AvailableLanguageOptions` codes (`PlayerLanguagePreferences.kt`), in upstream order.
pub(crate) const AVAILABLE_LANGUAGE_CODES: &[&str] = &[
    "af", "sq", "am", "ar", "hy", "az", "eu", "be", "bn", "bs", "bg", "my", "ca", "zh", "zh-CN", "zh-TW",
    "hr", "cs", "da", "nl", "en", "et", "tl", "fi", "fr", "gl", "ka", "de", "el", "gu", "he", "hi", "hu",
    "is", "id", "ga", "it", "ja", "kn", "kk", "km", "ko", "lo", "lv", "lt", "mk", "ms", "ml", "mt", "mr",
    "mn", "ne", "no", "pa", "fa", "pl", "pt", "pt-BR", "ro", "ru", "sr", "si", "sk", "sl", "es", "es-419",
    "sw", "sv", "ta", "te", "th", "tr", "uk", "ur", "uz", "vi", "cy", "zu",
];

const LANGUAGE_OVERRIDES: &[(&str, &str)] = &[
    ("pt", "pt"),
    ("pt-pt", "pt"),
    ("pt_pt", "pt"),
    ("por", "pt"),
    ("pt-br", "pt-br"),
    ("pt_br", "pt-br"),
    ("br", "pt-br"),
    ("pob", "pt-br"),
    ("fre", "fr"),
    ("ger", "de"),
    ("deu", "de"),
    ("dut", "nl"),
    ("nld", "nl"),
    ("chi", "zh"),
    ("zho", "zh"),
    ("jpn", "ja"),
    ("kor", "ko"),
    ("ara", "ar"),
    ("hin", "hi"),
    ("rus", "ru"),
    ("pol", "pl"),
    ("spa", "es"),
    ("spl", "es-419"),
    ("es-419", "es-419"),
    ("es_419", "es-419"),
    ("es-la", "es-419"),
    ("es-lat", "es-419"),
    ("fra", "fr"),
    ("ita", "it"),
    ("eng", "en"),
    ("swe", "sv"),
    ("nor", "no"),
    ("dan", "da"),
    ("fin", "fi"),
    ("tur", "tr"),
    ("ell", "el"),
    ("gre", "el"),
    ("heb", "he"),
    ("tha", "th"),
    ("vie", "vi"),
    ("ind", "id"),
    ("msa", "ms"),
    ("may", "ms"),
    ("ces", "cs"),
    ("cze", "cs"),
    ("hun", "hu"),
    ("ron", "ro"),
    ("rum", "ro"),
    ("ukr", "uk"),
    ("bul", "bg"),
    ("hrv", "hr"),
    ("srp", "sr"),
    ("slk", "sk"),
    ("slo", "sk"),
    ("slv", "sl"),
    ("zht", "zh-tw"),
    ("zhs", "zh-cn"),
    ("chi-tw", "zh-tw"),
    ("chi-cn", "zh-cn"),
    ("zh-tw", "zh-tw"),
    ("zh_tw", "zh-tw"),
    ("zh-cn", "zh-cn"),
    ("zh_cn", "zh-cn"),
    ("cat", "ca"),
    ("alb", "sq"),
    ("sqi", "sq"),
    ("bos", "bs"),
    ("mac", "mk"),
    ("mkd", "mk"),
    ("lav", "lv"),
    ("lit", "lt"),
    ("est", "et"),
    ("isl", "is"),
    ("ice", "is"),
    ("glg", "gl"),
    ("baq", "eu"),
    ("eus", "eu"),
    ("wel", "cy"),
    ("cym", "cy"),
    ("gle", "ga"),
    ("ben", "bn"),
    ("tam", "ta"),
    ("tel", "te"),
    ("mal", "ml"),
    ("kan", "kn"),
    ("mar", "mr"),
    ("pan", "pa"),
    ("guj", "gu"),
    ("urd", "ur"),
    ("fas", "fa"),
    ("per", "fa"),
    ("amh", "am"),
    ("swa", "sw"),
    ("zul", "zu"),
    ("afr", "af"),
    ("mlt", "mt"),
    ("bel", "be"),
    ("geo", "ka"),
    ("kat", "ka"),
    ("arm", "hy"),
    ("hye", "hy"),
    ("aze", "az"),
    ("kaz", "kk"),
    ("uzb", "uz"),
    ("mon", "mn"),
    ("khm", "km"),
    ("lao", "lo"),
    ("mya", "my"),
    ("bur", "my"),
    ("sin", "si"),
    ("nep", "ne"),
    ("tgl", "tl"),
    ("fil", "tl"),
];

const LANGUAGE_NAMES: &[(&str, &str)] = &[
    ("af", "afrikaans"),
    ("sq", "albanian"),
    ("am", "amharic"),
    ("ar", "arabic"),
    ("hy", "armenian"),
    ("az", "azerbaijani"),
    ("eu", "basque"),
    ("be", "belarusian"),
    ("bn", "bengali"),
    ("bs", "bosnian"),
    ("bg", "bulgarian"),
    ("my", "burmese"),
    ("ca", "catalan"),
    ("zh", "chinese"),
    ("zh-cn", "chinese"),
    ("zh-tw", "chinese"),
    ("hr", "croatian"),
    ("cs", "czech"),
    ("da", "danish"),
    ("nl", "dutch"),
    ("en", "english"),
    ("et", "estonian"),
    ("tl", "filipino"),
    ("fi", "finnish"),
    ("fr", "french"),
    ("gl", "galician"),
    ("ka", "georgian"),
    ("de", "german"),
    ("el", "greek"),
    ("gu", "gujarati"),
    ("he", "hebrew"),
    ("hi", "hindi"),
    ("hu", "hungarian"),
    ("is", "icelandic"),
    ("id", "indonesian"),
    ("ga", "irish"),
    ("it", "italian"),
    ("ja", "japanese"),
    ("kn", "kannada"),
    ("kk", "kazakh"),
    ("km", "khmer"),
    ("ko", "korean"),
    ("lo", "lao"),
    ("lv", "latvian"),
    ("lt", "lithuanian"),
    ("mk", "macedonian"),
    ("ms", "malay"),
    ("ml", "malayalam"),
    ("mt", "maltese"),
    ("mr", "marathi"),
    ("mn", "mongolian"),
    ("ne", "nepali"),
    ("no", "norwegian"),
    ("pa", "punjabi"),
    ("fa", "persian"),
    ("pl", "polish"),
    ("pt", "portuguese"),
    ("pt-br", "portuguese"),
    ("ro", "romanian"),
    ("ru", "russian"),
    ("sr", "serbian"),
    ("si", "sinhala"),
    ("sk", "slovak"),
    ("sl", "slovenian"),
    ("es", "spanish"),
    ("es-419", "spanish"),
    ("sw", "swahili"),
    ("sv", "swedish"),
    ("ta", "tamil"),
    ("te", "telugu"),
    ("th", "thai"),
    ("tr", "turkish"),
    ("uk", "ukrainian"),
    ("ur", "urdu"),
    ("uz", "uzbek"),
    ("vi", "vietnamese"),
    ("cy", "welsh"),
    ("zu", "zulu"),
];

fn lookup(table: &[(&str, &'static str)], key: &str) -> Option<&'static str> {
    table
        .iter()
        .find(|(code, _)| *code == key)
        .map(|(_, value)| *value)
}

/// `normalizeLanguageCode`; empty for blank input.
pub fn normalize(language: &str) -> String {
    let code = language.trim().to_lowercase();
    if code.is_empty() {
        return String::new();
    }
    let normalized_code = code.replace('_', "-");
    let tokenized = normalized_code
        .replace(['-', '.', '/'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let contains_any = |values: &[&str]| values.iter().any(|value| tokenized.contains(value));
    if contains_any(&["portuguese", "portugues"]) {
        return if contains_any(&[
            "brazil",
            "brasil",
            "brazilian",
            "brasileiro",
            "pt br",
            "ptbr",
            "pob",
            "(br)",
        ]) {
            "pt-br".into()
        } else {
            "pt".into()
        };
    }
    if contains_any(&["spanish", "espanol", "español", "castellano"]) {
        let latin = contains_any(&[
            "latin",
            "latino",
            "latinoamerica",
            "latinoamericano",
            "lat am",
            "latam",
            "es 419",
            "es419",
            "la",
            "(419)",
        ]);
        return if latin { "es-419".into() } else { "es".into() };
    }
    if contains_any(&["bahasa indonesia", "indonesian", "indonesia"]) {
        return "id".into();
    }
    if contains_any(&["bahasa malaysia", "bahasa melayu", "malaysian"]) {
        return "ms".into();
    }
    lookup(LANGUAGE_OVERRIDES, &code).map_or(normalized_code, Into::into)
}

fn matches_normalized(language: &str, target: &str) -> bool {
    if target == "pt" {
        return language == "pt";
    }
    if target == "es" {
        return language == "es";
    }
    language == target
        || language.starts_with(&format!("{target}-"))
        || language.starts_with(&format!("{target}_"))
}

/// `matchesLanguageCode`: also tries three-letter subtags after the first (`und-eng`).
pub fn matches_language_code(language: Option<&str>, target: &str) -> bool {
    let Some(language) = language.filter(|it| !it.trim().is_empty()) else {
        return false;
    };
    let target = normalize(target);
    if matches_normalized(&normalize(language), &target) {
        return true;
    }
    let lower = language.trim().to_lowercase().replace('_', "-");
    let subtags: Vec<&str> = lower
        .split(['-', '.', '/', ' '])
        .map(str::trim)
        .filter(|it| !it.is_empty())
        .collect();
    subtags.len() > 1
        && subtags[1..]
            .iter()
            .filter(|subtag| subtag.chars().count() == 3)
            .any(|subtag| matches_normalized(&normalize(subtag), &target))
}

fn haystack(parts: &[Option<&str>]) -> String {
    parts
        .iter()
        .flatten()
        .copied()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// `detectTrackLanguageVariant`: `pt`/`pt-br`, `es`/`es-419` and `ms`/`id` from the track tags.
pub fn detect_variant(language: Option<&str>, name: Option<&str>, track_id: Option<&str>) -> String {
    let base = normalize(language.unwrap_or_default());
    let haystack = haystack(&[name, language, track_id]);
    let any = |tags: &[&str]| tags.iter().any(|tag| haystack.contains(tag));
    match base.as_str() {
        "pt" | "por" => match (any(BRAZILIAN_TAGS), any(EUROPEAN_PT_TAGS)) {
            (true, false) => "pt-br".into(),
            (false, true) => "pt".into(),
            _ => base,
        },
        "es" | "spa" => match (any(LATINO_TAGS), any(CASTILIAN_TAGS)) {
            (true, false) => "es-419".into(),
            (false, true) => "es".into(),
            _ => base,
        },
        "ms" | "msa" | "may" if any(INDONESIAN_TAGS) => "id".into(),
        _ => base,
    }
}

/// `languageCodeToName`.
pub fn language_name(code: &str) -> String {
    let normalized = normalize(code);
    match normalized.as_str() {
        "none" => "none".into(),
        "und" | "unknown" | "unk" => "unknown".into(),
        _ => lookup(LANGUAGE_NAMES, &normalized)
            .or_else(|| lookup(LANGUAGE_NAMES, normalized.split('-').next().unwrap_or_default()))
            .map_or(normalized.clone(), Into::into),
    }
}

/// `languageCodeAppearsInHaystack`: `target` as a whole word.
pub fn code_appears_in(haystack: &str, target: &str) -> bool {
    if target.is_empty() {
        return false;
    }
    let mut from = 0;
    while from <= haystack.len().saturating_sub(target.len()) {
        let Some(found) = haystack[from..].find(target).map(|it| it + from) else {
            return false;
        };
        let before = haystack[..found].chars().next_back();
        let after = haystack[found + target.len()..].chars().next();
        if !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric) {
            return true;
        }
        from = found + haystack[found..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// `trackMatchesLanguage`.
pub fn track_matches_language(
    name: Option<&str>,
    language: Option<&str>,
    track_id: Option<&str>,
    target: &str,
) -> bool {
    if matches_language_code(language, target) {
        return true;
    }
    let target_name = language_name(target);
    let haystack = haystack(&[name, language, track_id]);
    code_appears_in(&haystack, &normalize(target))
        || (!target_name.is_empty() && haystack.contains(&target_name))
}

/// `subtitleHasAnyTag`.
pub fn has_any_tag(
    name: Option<&str>,
    language: Option<&str>,
    track_id: Option<&str>,
    tags: &[&str],
) -> bool {
    let haystack = haystack(&[name, language, track_id]);
    tags.iter().any(|tag| haystack.contains(tag))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_like_upstream() {
        assert_eq!(normalize("pt_BR"), "pt-br");
        assert_eq!(normalize("Portuguese (Brazil)"), "pt-br");
        assert_eq!(normalize("por"), "pt");
        assert_eq!(normalize("Latin American Spanish"), "es-419");
        // Upstream quirk: "castellano" contains "la".
        assert_eq!(normalize("Castellano"), "es-419");
        assert_eq!(normalize("eng"), "en");
        assert_eq!(normalize("fr-CA"), "fr-ca");
        assert_eq!(normalize(" "), "");
    }

    #[test]
    fn matches_codes_variants_and_names() {
        assert!(matches_language_code(Some("eng"), "en"));
        assert!(matches_language_code(Some("en-US"), "en"));
        assert!(!matches_language_code(Some("pt-br"), "pt"));
        assert!(matches_language_code(Some("und-eng"), "en"));
        assert!(!matches_language_code(None, "en"));
        assert!(track_matches_language(Some("English SDH"), None, None, "en"));
        assert!(track_matches_language(
            Some("[en] Forced"),
            Some("und"),
            None,
            "en"
        ));
        assert!(!track_matches_language(Some("German"), Some("und"), None, "fr"));
        // Like upstream, the language name matches as a substring.
        assert!(track_matches_language(Some("Frenchmen"), Some("und"), None, "fr"));
        assert_eq!(
            detect_variant(Some("por"), Some("Portuguese (Brazil)"), None),
            "pt-br"
        );
        assert_eq!(detect_variant(Some("spa"), Some("Spanish (Spain)"), None), "es");
        assert_eq!(language_name("pt-br"), "portuguese");
    }
}
