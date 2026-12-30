//! `TmdbAgeRatings.kt`.

/// `languageDefaultRegions`.
const LANGUAGE_DEFAULT_REGIONS: &[(&str, &str)] = &[
    ("ar", "SA"),
    ("bg", "BG"),
    ("bs", "BA"),
    ("cs", "CZ"),
    ("da", "DK"),
    ("de", "DE"),
    ("el", "GR"),
    ("es", "ES"),
    ("et", "EE"),
    ("fi", "FI"),
    ("fr", "FR"),
    ("he", "IL"),
    ("hi", "IN"),
    ("hr", "HR"),
    ("hu", "HU"),
    ("id", "ID"),
    ("it", "IT"),
    ("ja", "JP"),
    ("ko", "KR"),
    ("lt", "LT"),
    ("lv", "LV"),
    ("nb", "NO"),
    ("nl", "NL"),
    ("no", "NO"),
    ("pl", "PL"),
    ("pt", "PT"),
    ("ro", "RO"),
    ("ru", "RU"),
    ("sk", "SK"),
    ("sl", "SI"),
    ("sr", "RS"),
    ("sv", "SE"),
    ("th", "TH"),
    ("tr", "TR"),
    ("uk", "UA"),
    ("ur", "PK"),
    ("vi", "VN"),
    ("zh", "CN"),
];

/// `preferredAgeRatingRegions`: the language's region (explicit or default), then US and GB.
pub fn preferred_age_rating_regions(normalized_language: &str) -> Vec<String> {
    let language = normalized_language
        .split('-')
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let region = normalized_language
        .split_once('-')
        .map(|(_, region)| region.to_uppercase())
        .filter(|region| region.chars().count() == 2)
        .or_else(|| {
            LANGUAGE_DEFAULT_REGIONS
                .iter()
                .find(|(code, _)| *code == language)
                .map(|(_, region)| (*region).to_owned())
        });
    let mut regions: Vec<String> = Vec::new();
    for candidate in region.into_iter().chain(["US".to_owned(), "GB".to_owned()]) {
        if !regions.contains(&candidate) {
            regions.push(candidate);
        }
    }
    regions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regions(language: &str) -> Vec<String> {
        preferred_age_rating_regions(language)
    }

    #[test]
    fn language_only_locales_prefer_local_ratings() {
        assert_eq!(regions("fr"), ["FR", "US", "GB"]);
        assert_eq!(regions("de"), ["DE", "US", "GB"]);
        assert_eq!(regions("pt"), ["PT", "US", "GB"]);
        assert_eq!(regions("nb"), ["NO", "US", "GB"]);
    }

    #[test]
    fn explicit_region_overrides_language_default() {
        assert_eq!(regions("fr-CA"), ["CA", "US", "GB"]);
        assert_eq!(regions("pt-BR"), ["BR", "US", "GB"]);
    }

    #[test]
    fn region_fallbacks_are_not_duplicated() {
        assert_eq!(regions("en-GB"), ["GB", "US"]);
        assert_eq!(regions("en-US"), ["US", "GB"]);
    }

    #[test]
    fn unknown_language_keeps_existing_fallbacks() {
        assert_eq!(regions("xx"), ["US", "GB"]);
        assert_eq!(regions(""), ["US", "GB"]);
    }
}
