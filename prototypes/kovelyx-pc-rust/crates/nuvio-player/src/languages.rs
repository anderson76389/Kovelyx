//! Language preference targets and option constants from `PlayerLanguagePreferences.kt`.
//!
//! Code/name normalization and English labels live in `nuvio-core::languages` so add-on
//! subtitles and the player share one implementation of `normalizeLanguageCode`.

pub use nuvio_core::languages::{language_display_label, language_label, normalize_language_code};

/// `SubtitleLanguageOption`.
pub mod subtitle_option {
    pub const NONE: &str = "none";
    pub const DEVICE: &str = "device";
    pub const FORCED: &str = "forced";
}

/// `AudioLanguageOption`.
pub mod audio_option {
    pub const DEFAULT: &str = "default";
    pub const DEVICE: &str = "device";
    pub const ORIGINAL: &str = "original";
}

/// Port of `resolvePreferredAudioLanguageTargets`: the audio languages to prefer, in order
/// (`device` expands to `device_languages`, `original` resolves to `content_original_language` or
/// falls back to `device_languages`, `default` keeps only the secondary).
pub fn preferred_audio_targets(
    preferred: &str,
    secondary: Option<&str>,
    device_languages: &[String],
    content_original_language: Option<&str>,
) -> Vec<String> {
    let original = content_original_language
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty());
    let normalize = |language: Option<&str>| -> Option<String> {
        let normalized = normalize_language_code(language?)?;
        match normalized.as_str() {
            audio_option::DEFAULT
            | audio_option::DEVICE
            | subtitle_option::NONE
            | subtitle_option::FORCED => None,
            audio_option::ORIGINAL => original.clone(),
            _ => Some(normalized),
        }
    };
    let primary = normalize_language_code(preferred).unwrap_or_else(|| audio_option::DEVICE.into());
    let mut targets: Vec<String> = match primary.as_str() {
        audio_option::DEFAULT => normalize(secondary).into_iter().collect(),
        audio_option::DEVICE => device_languages
            .iter()
            .filter_map(|it| normalize(Some(it)))
            .chain(normalize(secondary))
            .collect(),
        audio_option::ORIGINAL => match &original {
            Some(lang) => std::iter::once(lang.clone())
                .chain(normalize(secondary))
                .collect(),
            None => device_languages
                .iter()
                .filter_map(|it| normalize(Some(it)))
                .chain(normalize(secondary))
                .collect(),
        },
        _ => normalize(Some(preferred))
            .into_iter()
            .chain(normalize(secondary))
            .collect(),
    };
    let mut seen = std::collections::HashSet::new();
    targets.retain(|it| seen.insert(it.clone()));
    targets
}

/// Port of `resolvePreferredSubtitleLanguageTargets`: the subtitle languages to look for, in
/// order (`device` expands to `device_languages`, `none` keeps only the secondary).
pub fn preferred_subtitle_targets(
    preferred: &str,
    secondary: Option<&str>,
    device_languages: &[String],
) -> Vec<String> {
    let normalize = |language: Option<&str>| {
        normalize_language_code(language?)
            .filter(|it| it != subtitle_option::NONE && it != audio_option::DEFAULT)
    };
    let primary = normalize_language_code(preferred).unwrap_or_else(|| subtitle_option::NONE.into());
    let mut targets: Vec<String> = match primary.as_str() {
        subtitle_option::NONE => normalize(secondary).into_iter().collect(),
        subtitle_option::DEVICE => device_languages
            .iter()
            .filter_map(|it| normalize(Some(it)))
            .chain(normalize(secondary))
            .collect(),
        _ => normalize(Some(preferred))
            .into_iter()
            .chain(normalize(secondary))
            .collect(),
    };
    let mut seen = std::collections::HashSet::new();
    targets.retain(|it| seen.insert(it.clone()));
    targets
}

/// Port of `hasPreferredSubtitleLanguage`: a real language among the targets (`forced` aside).
pub fn has_preferred_subtitle_language(
    preferred: &str,
    secondary: Option<&str>,
    device_languages: &[String],
) -> bool {
    preferred_subtitle_targets(preferred, secondary, device_languages)
        .iter()
        .any(|it| it != subtitle_option::FORCED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_common_codes_and_names() {
        assert_eq!(normalize_language_code("eng").as_deref(), Some("en"));
        assert_eq!(normalize_language_code(" POR ").as_deref(), Some("pt"));
        assert_eq!(normalize_language_code("pt_BR").as_deref(), Some("pt-br"));
        assert_eq!(
            normalize_language_code("Portuguese (Brazil)").as_deref(),
            Some("pt-br")
        );
        assert_eq!(
            normalize_language_code("Latin American Spanish").as_deref(),
            Some("es-419")
        );
        assert_eq!(normalize_language_code("English SDH").as_deref(), Some("en"));
        assert_eq!(normalize_language_code("ger-DE").as_deref(), Some("de-de"));
        assert_eq!(normalize_language_code("und").as_deref(), Some("und"));
        assert_eq!(normalize_language_code("  "), None);
    }

    #[test]
    fn resolves_preferred_subtitle_targets() {
        let device = vec!["pt-PT".to_string()];
        assert!(preferred_subtitle_targets("none", None, &device).is_empty());
        assert_eq!(preferred_subtitle_targets("none", Some("fr"), &device), ["fr"]);
        assert_eq!(
            preferred_subtitle_targets("device", Some("en"), &device),
            ["pt", "en"]
        );
        assert_eq!(preferred_subtitle_targets("eng", Some("en"), &device), ["en"]);
        assert_eq!(preferred_subtitle_targets("forced", None, &device), ["forced"]);
        assert!(!has_preferred_subtitle_language("forced", None, &device));
        assert!(has_preferred_subtitle_language("forced", Some("de"), &device));
    }

    #[test]
    fn resolves_preferred_audio_targets() {
        let device = vec!["pt-PT".to_string(), "en".to_string()];
        assert!(preferred_audio_targets("default", None, &device, None).is_empty());
        assert_eq!(
            preferred_audio_targets("default", Some("ja"), &device, None),
            ["ja"]
        );
        assert_eq!(
            preferred_audio_targets("device", Some("fr"), &device, None),
            ["pt", "en", "fr"]
        );
        assert_eq!(
            preferred_audio_targets("original", Some("en"), &device, Some("ja")),
            ["ja", "en"]
        );
        // Unknown original language falls back to device languages.
        assert_eq!(
            preferred_audio_targets("original", Some("fr"), &device, None),
            ["pt", "en", "fr"]
        );
        assert_eq!(
            preferred_audio_targets("eng", Some("original"), &device, Some("ja")),
            ["en", "ja"]
        );
    }

    #[test]
    fn labels_known_codes() {
        assert_eq!(language_label("eng"), Some("English"));
        assert_eq!(language_label("pt-BR"), Some("Portuguese (Brazil)"));
        assert_eq!(language_label("tam"), Some("Tamil"));
        assert_eq!(language_label("xx"), None);
    }
}
