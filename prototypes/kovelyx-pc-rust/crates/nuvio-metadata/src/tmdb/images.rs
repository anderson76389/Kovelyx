//! `TmdbImages.kt` and `TmdbImageUrls.kt`.

use serde::Deserialize;

use super::settings::normalize_tmdb_language;

const TMDB_W1280_IMAGE_PREFIX: &str = "https://image.tmdb.org/t/p/w1280/";
const TMDB_ORIGINAL_IMAGE_PREFIX: &str = "https://image.tmdb.org/t/p/original/";

/// `originalTmdbImageUrl`: a `w1280` TMDB image at its original size; anything else unchanged.
pub fn original_tmdb_image_url(image_url: &str) -> String {
    match image_url.strip_prefix(TMDB_W1280_IMAGE_PREFIX) {
        Some(path) => format!("{TMDB_ORIGINAL_IMAGE_PREFIX}{path}"),
        None => image_url.to_owned(),
    }
}

/// `tmdbImageLanguages`: the `include_image_language` list for a language.
pub fn tmdb_image_languages(language: &str) -> String {
    let normalized = normalize_tmdb_language(Some(language));
    let base = normalized.split('-').next().unwrap_or_default().to_owned();
    let mut languages: Vec<String> = Vec::new();
    for candidate in [base, normalized, "en".into(), "null".into()] {
        if !languages.contains(&candidate) {
            languages.push(candidate);
        }
    }
    languages.join(",")
}

/// `defaultLanguageRegions` of `TmdbImages.kt`.
fn default_language_region(language: &str) -> Option<&'static str> {
    match language {
        "pt" => Some("PT"),
        "es" => Some("ES"),
        _ => None,
    }
}

/// `TmdbImagesResponse`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct TmdbImagesResponse {
    #[serde(default)]
    pub logos: Vec<TmdbImage>,
    #[serde(default)]
    pub backdrops: Vec<TmdbImage>,
}

/// `TmdbImage`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct TmdbImage {
    #[serde(rename = "file_path", default)]
    pub file_path: Option<String>,
    #[serde(rename = "iso_639_1", default)]
    pub iso_639_1: Option<String>,
    #[serde(rename = "iso_3166_1", default)]
    pub iso_3166_1: Option<String>,
}

/// `selectBestLocalizedImagePath`: the exact language and region first, then the language
/// without a region, the language with another region, English and finally textless artwork.
pub fn select_best_localized_image_path(images: &[TmdbImage], normalized_language: &str) -> Option<String> {
    let language = normalized_language.split('-').next().unwrap_or_default();
    let region = normalized_language
        .split_once('-')
        .map(|(_, region)| region.to_uppercase())
        .filter(|region| region.chars().count() == 2)
        .or_else(|| default_language_region(language).map(str::to_owned));
    let mut usable: Vec<&TmdbImage> = images
        .iter()
        .filter(|image| {
            image
                .file_path
                .as_deref()
                .is_some_and(|path| !path.trim().is_empty())
        })
        .collect();
    let rank = |image: &TmdbImage| {
        let same_language = image.iso_639_1.as_deref() == Some(language);
        [
            same_language && image.iso_3166_1 == region,
            same_language && image.iso_3166_1.is_none(),
            same_language,
            image.iso_639_1.as_deref() == Some("en"),
            image.iso_639_1.is_none(),
        ]
    };
    // `compareByDescending` on each flag; the sort is stable like `sortedWith`.
    usable.sort_by_key(|image| std::cmp::Reverse(rank(image)));
    usable
        .first()
        .and_then(|image| image.file_path.as_deref())
        .map(|path| path.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(path: Option<&str>, language: Option<&str>, region: Option<&str>) -> TmdbImage {
        TmdbImage {
            file_path: path.map(str::to_owned),
            iso_639_1: language.map(str::to_owned),
            iso_3166_1: region.map(str::to_owned),
        }
    }

    #[test]
    fn selected_language_backdrop_takes_priority_over_english_and_textless_artwork() {
        let images: TmdbImagesResponse = serde_json::from_str(
            r#"{"backdrops":[
                {"file_path":"/textless.jpg","iso_639_1":null},
                {"file_path":"/english.jpg","iso_639_1":"en"},
                {"file_path":"/malayalam.jpg","iso_639_1":"ml"}
            ],"logos":[{"file_path":"/logo.png","iso_639_1":"ml"}]}"#,
        )
        .unwrap();
        assert_eq!(
            select_best_localized_image_path(&images.backdrops, "ml").as_deref(),
            Some("/malayalam.jpg")
        );
        assert_eq!(
            select_best_localized_image_path(&images.logos, "ml").as_deref(),
            Some("/logo.png")
        );
    }

    #[test]
    fn regional_artwork_takes_priority_over_other_regions() {
        let images = [
            image(Some("/brazil.jpg"), Some("pt"), Some("BR")),
            image(Some("/portuguese.jpg"), Some("pt"), None),
            image(Some("/portugal.jpg"), Some("pt"), Some("PT")),
        ];
        assert_eq!(
            select_best_localized_image_path(&images, "pt-PT").as_deref(),
            Some("/portugal.jpg")
        );
        assert_eq!(
            select_best_localized_image_path(&images, "pt-BR").as_deref(),
            Some("/brazil.jpg")
        );
        assert_eq!(
            select_best_localized_image_path(&images, "pt").as_deref(),
            Some("/portugal.jpg")
        );
    }

    #[test]
    fn missing_region_falls_back_to_same_language_then_english_then_textless() {
        let images = [
            image(Some("/textless.jpg"), None, None),
            image(Some("/english.jpg"), Some("en"), None),
            image(Some("/brazil.jpg"), Some("pt"), Some("BR")),
            image(Some("/portuguese.jpg"), Some("pt"), None),
        ];
        assert_eq!(
            select_best_localized_image_path(&images, "pt-PT").as_deref(),
            Some("/portuguese.jpg")
        );
        assert_eq!(
            select_best_localized_image_path(&images[..3], "pt-PT").as_deref(),
            Some("/brazil.jpg")
        );
        assert_eq!(
            select_best_localized_image_path(&images[..2], "pt-PT").as_deref(),
            Some("/english.jpg")
        );
        assert_eq!(
            select_best_localized_image_path(&images[..1], "pt-PT").as_deref(),
            Some("/textless.jpg")
        );
    }

    #[test]
    fn unusable_localized_image_does_not_hide_valid_fallback() {
        let images = [
            image(Some(" "), Some("ml"), None),
            image(None, Some("ml"), None),
            image(Some("/english.jpg"), Some("en"), None),
        ];
        assert_eq!(
            select_best_localized_image_path(&images, "ml").as_deref(),
            Some("/english.jpg")
        );
        assert_eq!(select_best_localized_image_path(&[], "ml"), None);
        assert_eq!(select_best_localized_image_path(&images[..2], "ml"), None);
    }

    #[test]
    fn image_language_query_includes_configured_language_and_fallbacks() {
        assert_eq!(tmdb_image_languages("ml"), "ml,en,null");
        assert_eq!(tmdb_image_languages("pt_BR"), "pt,pt-BR,en,null");
        assert_eq!(tmdb_image_languages("es-419"), "es,es-MX,en,null");
        assert_eq!(tmdb_image_languages("en"), "en,null");
    }

    #[test]
    fn only_w1280_images_are_upgraded_to_original() {
        assert_eq!(
            original_tmdb_image_url("https://image.tmdb.org/t/p/w1280/a.jpg"),
            "https://image.tmdb.org/t/p/original/a.jpg"
        );
        assert_eq!(
            original_tmdb_image_url("https://image.tmdb.org/t/p/w500/a.jpg"),
            "https://image.tmdb.org/t/p/w500/a.jpg"
        );
    }
}
