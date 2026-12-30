//! Language code normalization and English labels shared by add-on subtitles and the player.
//!
//! Port of `normalizeLanguageCode`, `languageLabelResForCode` and `getLanguageLabelForCode`
//! (`PlayerLanguagePreferences.kt` at `3bc13a527`), including the complete code/name alias tables
//! and the English `lang_*` labels.

const CODE_ALIASES: &[(&str, &str)] = &[
    ("pt-pt", "pt"),
    ("pt_br", "pt-br"),
    ("pt-br", "pt-br"),
    ("br", "pt-br"),
    ("pob", "pt-br"),
    ("eng", "en"),
    ("spa", "es"),
    ("es-419", "es-419"),
    ("es_419", "es-419"),
    ("es-la", "es-419"),
    ("es-lat", "es-419"),
    ("fra", "fr"),
    ("fre", "fr"),
    ("deu", "de"),
    ("ger", "de"),
    ("ita", "it"),
    ("por", "pt"),
    ("rus", "ru"),
    ("jpn", "ja"),
    ("kor", "ko"),
    ("zho", "zh"),
    ("chi", "zh"),
    ("zht", "zh-tw"),
    ("zhs", "zh-cn"),
    ("chi-tw", "zh-tw"),
    ("chi-cn", "zh-cn"),
    ("zh-tw", "zh-tw"),
    ("zh_tw", "zh-tw"),
    ("zh-cn", "zh-cn"),
    ("zh_cn", "zh-cn"),
    ("ara", "ar"),
    ("hin", "hi"),
    ("nld", "nl"),
    ("dut", "nl"),
    ("pol", "pl"),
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

const NAME_ALIASES: &[(&str, &str)] = &[
    ("afrikaans", "af"),
    ("albanian", "sq"),
    ("amharic", "am"),
    ("arabic", "ar"),
    ("armenian", "hy"),
    ("azerbaijani", "az"),
    ("basque", "eu"),
    ("belarusian", "be"),
    ("bengali", "bn"),
    ("bosnian", "bs"),
    ("bulgarian", "bg"),
    ("burmese", "my"),
    ("catalan", "ca"),
    ("chinese", "zh"),
    ("mandarin", "zh"),
    ("croatian", "hr"),
    ("czech", "cs"),
    ("danish", "da"),
    ("dutch", "nl"),
    ("english", "en"),
    ("estonian", "et"),
    ("filipino", "tl"),
    ("finnish", "fi"),
    ("french", "fr"),
    ("galician", "gl"),
    ("georgian", "ka"),
    ("german", "de"),
    ("greek", "el"),
    ("gujarati", "gu"),
    ("hebrew", "he"),
    ("hindi", "hi"),
    ("hungarian", "hu"),
    ("icelandic", "is"),
    ("indonesian", "id"),
    ("irish", "ga"),
    ("italian", "it"),
    ("japanese", "ja"),
    ("kannada", "kn"),
    ("kazakh", "kk"),
    ("khmer", "km"),
    ("korean", "ko"),
    ("lao", "lo"),
    ("latvian", "lv"),
    ("lithuanian", "lt"),
    ("macedonian", "mk"),
    ("malay", "ms"),
    ("malayalam", "ml"),
    ("maltese", "mt"),
    ("marathi", "mr"),
    ("mongolian", "mn"),
    ("nepali", "ne"),
    ("norwegian", "no"),
    ("persian", "fa"),
    ("polish", "pl"),
    ("punjabi", "pa"),
    ("romanian", "ro"),
    ("russian", "ru"),
    ("serbian", "sr"),
    ("sinhala", "si"),
    ("slovak", "sk"),
    ("slovenian", "sl"),
    ("swahili", "sw"),
    ("swedish", "sv"),
    ("tamil", "ta"),
    ("telugu", "te"),
    ("thai", "th"),
    ("turkish", "tr"),
    ("ukrainian", "uk"),
    ("urdu", "ur"),
    ("uzbek", "uz"),
    ("vietnamese", "vi"),
    ("welsh", "cy"),
    ("zulu", "zu"),
];

const LABELS: &[(&str, &str)] = &[
    ("af", "Afrikaans"),
    ("sq", "Albanian"),
    ("am", "Amharic"),
    ("ar", "Arabic"),
    ("hy", "Armenian"),
    ("az", "Azerbaijani"),
    ("eu", "Basque"),
    ("be", "Belarusian"),
    ("bn", "Bengali"),
    ("bs", "Bosnian"),
    ("bg", "Bulgarian"),
    ("my", "Burmese"),
    ("ca", "Catalan"),
    ("zh", "Chinese"),
    ("zh-cn", "Chinese (Simplified)"),
    ("zh-tw", "Chinese (Traditional)"),
    ("hr", "Croatian"),
    ("cs", "Czech"),
    ("da", "Danish"),
    ("nl", "Dutch"),
    ("en", "English"),
    ("et", "Estonian"),
    ("tl", "Filipino"),
    ("fi", "Finnish"),
    ("fr", "French"),
    ("gl", "Galician"),
    ("ka", "Georgian"),
    ("de", "German"),
    ("el", "Greek"),
    ("gu", "Gujarati"),
    ("he", "Hebrew"),
    ("hi", "Hindi"),
    ("hu", "Hungarian"),
    ("is", "Icelandic"),
    ("id", "Indonesian"),
    ("ga", "Irish"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("kn", "Kannada"),
    ("kk", "Kazakh"),
    ("km", "Khmer"),
    ("ko", "Korean"),
    ("lo", "Lao"),
    ("lv", "Latvian"),
    ("lt", "Lithuanian"),
    ("mk", "Macedonian"),
    ("ms", "Malay"),
    ("ml", "Malayalam"),
    ("mt", "Maltese"),
    ("mr", "Marathi"),
    ("mn", "Mongolian"),
    ("ne", "Nepali"),
    ("no", "Norwegian"),
    ("pa", "Punjabi"),
    ("fa", "Persian"),
    ("pl", "Polish"),
    ("pt", "Portuguese (Portugal)"),
    ("pt-br", "Portuguese (Brazil)"),
    ("ro", "Romanian"),
    ("ru", "Russian"),
    ("sr", "Serbian"),
    ("si", "Sinhala"),
    ("sk", "Slovak"),
    ("sl", "Slovenian"),
    ("es", "Spanish"),
    ("es-419", "Spanish (Latin America)"),
    ("sw", "Swahili"),
    ("sv", "Swedish"),
    ("ta", "Tamil"),
    ("te", "Telugu"),
    ("th", "Thai"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("ur", "Urdu"),
    ("uz", "Uzbek"),
    ("vi", "Vietnamese"),
    ("cy", "Welsh"),
    ("zu", "Zulu"),
];

fn lookup(table: &[(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    table
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, value)| *value)
}

/// Normalizes a track language (`eng`, `pt_BR`, `Portuguese (Brazil)`, ...) to a lowercase
/// code such as `en`, `pt-br` or `es-419`. Returns `None` for blank input.
pub fn normalize_language_code(language: &str) -> Option<String> {
    let raw = language.trim().replace('_', "-").to_lowercase();
    if raw.is_empty() {
        return None;
    }
    let tokenized = raw
        .replace(['-', '.', '/'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let contains_any = |values: &[&str]| values.iter().any(|value| tokenized.contains(value));

    if contains_any(&["portuguese", "portugues"]) {
        let brazilian = contains_any(&[
            "brazil",
            "brasil",
            "brazilian",
            "brasileiro",
            "pt br",
            "ptbr",
            "pob",
            "(br)",
        ]);
        return Some(if brazilian { "pt-br" } else { "pt" }.into());
    }
    if contains_any(&["spanish", "espanol", "castellano"]) {
        let latin = contains_any(&[
            "latin",
            "latino",
            "latinoamerica",
            "latinoamericano",
            "lat am",
            "latam",
            "es 419",
            "es419",
            "(419)",
        ]);
        return Some(if latin { "es-419" } else { "es" }.into());
    }
    if let Some(code) = lookup(CODE_ALIASES, &raw) {
        return Some(code.replace('_', "-").to_lowercase());
    }
    if let Some(code) = lookup(NAME_ALIASES, &tokenized) {
        return Some(code.into());
    }
    if tokenized.contains(' ') {
        let mut names: Vec<_> = NAME_ALIASES.iter().collect();
        names.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        if let Some((_, code)) = names.into_iter().find(|(name, _)| {
            tokenized.starts_with(&format!("{name} "))
                || tokenized.ends_with(&format!(" {name}"))
                || tokenized.contains(&format!(" {name} "))
        }) {
            return Some((*code).into());
        }
    }

    let (primary, suffix) = match raw.split_once('-') {
        Some((primary, suffix)) => (primary, suffix),
        None => (raw.as_str(), ""),
    };
    let primary_alias = lookup(CODE_ALIASES, primary).map(|value| value.replace('_', "-").to_lowercase());
    Some(match (suffix.is_empty(), primary_alias) {
        (true, Some(alias)) => alias,
        (true, None) => primary.into(),
        (false, Some(alias)) if !alias.contains('-') => format!("{alias}-{suffix}"),
        (false, Some(alias)) => alias,
        (false, None) => format!("{primary}-{suffix}"),
    })
}

/// English label for a normalized code, or `None` when the code is not known.
pub fn language_label(code: &str) -> Option<&'static str> {
    let normalized = normalize_language_code(code)?;
    lookup(LABELS, &normalized)
}

/// `getLanguageLabelForCode`: the English fallback for subtitle display labels.
pub fn language_display_label(code: Option<&str>) -> &'static str {
    let trimmed = code.map(str::trim).unwrap_or_default();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        "None"
    } else if trimmed.eq_ignore_ascii_case("forced") {
        "Forced"
    } else if trimmed.eq_ignore_ascii_case("default") {
        "Default (media file)"
    } else if trimmed.eq_ignore_ascii_case("device") {
        "Device language"
    } else if trimmed.eq_ignore_ascii_case("original") {
        "Original language"
    } else {
        language_label(trimmed).unwrap_or("Unknown")
    }
}

/// `COUNTRY_TO_LANGUAGE_MAP` (`PlayerLanguagePreferences.kt:637-...`).
const COUNTRY_TO_LANGUAGE: &[(&str, &str)] = &[
    // ISO 3166-1 alpha-2
    ("jp", "ja"),
    ("kr", "ko"),
    ("cn", "zh"),
    ("tw", "zh"),
    ("fr", "fr"),
    ("de", "de"),
    ("it", "it"),
    ("es", "es"),
    ("pt", "pt"),
    ("br", "pt"),
    ("ru", "ru"),
    ("in", "hi"),
    ("tr", "tr"),
    ("pl", "pl"),
    ("nl", "nl"),
    ("se", "sv"),
    ("no", "no"),
    ("dk", "da"),
    ("fi", "fi"),
    ("th", "th"),
    ("il", "he"),
    ("cz", "cs"),
    ("ro", "ro"),
    ("hu", "hu"),
    ("ua", "uk"),
    ("gr", "el"),
    // ISO 3166-1 alpha-3
    ("jpn", "ja"),
    ("kor", "ko"),
    ("chn", "zh"),
    ("twn", "zh"),
    ("fra", "fr"),
    ("deu", "de"),
    ("ita", "it"),
    ("esp", "es"),
    ("prt", "pt"),
    ("bra", "pt"),
    ("rus", "ru"),
    ("ind", "hi"),
    ("tur", "tr"),
    ("pol", "pl"),
    ("nld", "nl"),
    ("swe", "sv"),
    ("nor", "no"),
    ("dnk", "da"),
    ("fin", "fi"),
    ("tha", "th"),
    ("isr", "he"),
    ("cze", "cs"),
    ("rou", "ro"),
    ("hun", "hu"),
    ("ukr", "uk"),
    ("grc", "el"),
    // Common full names
    ("japan", "ja"),
    ("south korea", "ko"),
    ("korea", "ko"),
    ("china", "zh"),
    ("taiwan", "zh"),
    ("france", "fr"),
    ("germany", "de"),
    ("italy", "it"),
    ("spain", "es"),
    ("portugal", "pt"),
    ("brazil", "pt"),
    ("russia", "ru"),
    ("india", "hi"),
    ("turkey", "tr"),
    ("poland", "pl"),
    ("netherlands", "nl"),
    ("sweden", "sv"),
    ("norway", "no"),
    ("denmark", "da"),
    ("finland", "fi"),
    ("thailand", "th"),
    ("israel", "he"),
    ("romania", "ro"),
    ("hungary", "hu"),
    ("ukraine", "uk"),
    ("greece", "el"),
];

/// `countryToLanguageCode` (`PlayerLanguagePreferences.kt:622-625`).
pub fn country_to_language_code(country: Option<&str>) -> Option<&'static str> {
    let normalized = country?.trim().to_lowercase();
    if normalized.is_empty() {
        return None;
    }
    lookup(COUNTRY_TO_LANGUAGE, &normalized)
}

/// `resolveContentLanguage` (`PlayerLanguagePreferences.kt:631-635`): the meta's language, or
/// the one of its country.
pub fn resolve_content_language(language: Option<&str>, country: Option<&str>) -> Option<String> {
    language
        .and_then(normalize_language_code)
        .or_else(|| country_to_language_code(country).map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    // STR-17: the Reuse Last Link entry keeps the title's content language.
    #[test]
    fn content_language_comes_from_the_language_then_the_country() {
        assert_eq!(
            resolve_content_language(Some("Japanese"), Some("us")),
            Some("ja".into())
        );
        assert_eq!(
            resolve_content_language(Some(" "), Some(" South Korea ")),
            Some("ko".into())
        );
        assert_eq!(resolve_content_language(None, Some("BRA")), Some("pt".into()));
        assert_eq!(resolve_content_language(None, Some("Atlantis")), None);
        assert_eq!(resolve_content_language(None, None), None);
    }

    #[test]
    fn normalizes_the_full_alias_tables() {
        assert_eq!(normalize_language_code("eng").as_deref(), Some("en"));
        assert_eq!(normalize_language_code("tam").as_deref(), Some("ta"));
        assert_eq!(normalize_language_code("Tamil").as_deref(), Some("ta"));
        assert_eq!(normalize_language_code("pt-PT").as_deref(), Some("pt"));
        assert_eq!(normalize_language_code("pt_BR").as_deref(), Some("pt-br"));
        assert_eq!(normalize_language_code("zhs").as_deref(), Some("zh-cn"));
        assert_eq!(normalize_language_code("chi-tw").as_deref(), Some("zh-tw"));
        assert_eq!(normalize_language_code("Mandarin").as_deref(), Some("zh"));
        assert_eq!(normalize_language_code(" Filipino ").as_deref(), Some("tl"));
    }

    #[test]
    fn labels_use_the_upstream_english_table() {
        assert_eq!(language_label("eng"), Some("English"));
        assert_eq!(language_label("tam"), Some("Tamil"));
        assert_eq!(language_label("pt-BR"), Some("Portuguese (Brazil)"));
        assert_eq!(language_label("pt-PT"), Some("Portuguese (Portugal)"));
        assert_eq!(language_label("zh-CN"), Some("Chinese (Simplified)"));
        assert_eq!(language_label("xx"), None);
        assert_eq!(language_display_label(Some("tam")), "Tamil");
        assert_eq!(language_display_label(Some("unknown")), "Unknown");
    }
}
