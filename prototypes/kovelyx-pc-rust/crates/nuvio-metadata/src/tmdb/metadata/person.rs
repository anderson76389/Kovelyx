//! `TmdbMetadataService.fetchPersonDetail` and its credit mapping (`PersonDetail.kt`).

use std::collections::{HashMap, HashSet};

use nuvio_core::meta::{MetaPreview, PosterShape};
use serde::{Deserialize, Serialize};

use super::{TmdbMetadataService, build_image_url, contains_cjk_or_hangul, resolve_person_name};
use crate::tmdb::settings::{TmdbSettings, normalize_tmdb_language};

/// `PersonDetail`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonDetail {
    pub tmdb_id: i64,
    pub name: String,
    pub biography: Option<String>,
    pub birthday: Option<String>,
    pub deathday: Option<String>,
    pub place_of_birth: Option<String>,
    pub profile_photo: Option<String>,
    pub known_for: Option<String>,
    pub movie_credits: Vec<MetaPreview>,
    pub tv_credits: Vec<MetaPreview>,
}

#[derive(Debug, Default, Deserialize)]
struct TmdbPersonResponse {
    id: Option<i64>,
    name: Option<String>,
    original_name: Option<String>,
    biography: Option<String>,
    birthday: Option<String>,
    deathday: Option<String>,
    place_of_birth: Option<String>,
    profile_path: Option<String>,
    known_for_department: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct TmdbPersonCombinedCreditsResponse {
    #[serde(default)]
    cast: Vec<TmdbPersonCredit>,
    #[serde(default)]
    crew: Vec<TmdbPersonCredit>,
}

/// `TmdbPersonCreditCast` / `TmdbPersonCreditCrew` (the crew rows carry `job` instead of
/// `character` and no genres; neither is needed apart from the talk-show check).
#[derive(Debug, Default, Deserialize)]
struct TmdbPersonCredit {
    #[serde(default)]
    id: i64,
    media_type: Option<String>,
    title: Option<String>,
    name: Option<String>,
    original_title: Option<String>,
    original_name: Option<String>,
    character: Option<String>,
    poster_path: Option<String>,
    backdrop_path: Option<String>,
    overview: Option<String>,
    release_date: Option<String>,
    first_air_date: Option<String>,
    vote_average: Option<f64>,
    popularity: Option<f64>,
    genre_ids: Option<Vec<i64>>,
}

const TMDB_TALK_GENRE_ID: i64 = 10767;

/// `isTalkShowGuestAppearance`: a talk show credit whose character is not a (co-)host.
pub fn is_talk_show_guest_appearance(genre_ids: &[i64], character: Option<&str>) -> bool {
    if !genre_ids.contains(&TMDB_TALK_GENRE_ID) {
        return false;
    }
    !character.is_some_and(contains_host_word)
}

/// `TALK_SHOW_HOST_CHARACTER_REGEX`: `\b(co-?)?host(s|ess)?\b`, case-insensitive.
fn contains_host_word(text: &str) -> bool {
    static HOST: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    HOST.get_or_init(|| regex::Regex::new(r"(?i)\b(co-?)?host(s|ess)?\b").expect("host regex"))
        .is_match(text)
}

/// `shouldPreferCrewCredits`: any department but acting.
fn should_prefer_crew_credits(known_for_department: Option<&str>) -> bool {
    let Some(department) = known_for_department.map(|value| value.trim().to_lowercase()) else {
        return false;
    };
    !department.is_empty() && department != "acting" && department != "actors"
}

/// `selectPreferredCredits`.
fn select_preferred_credits(
    prefer_crew: bool,
    cast: Vec<MetaPreview>,
    crew: Vec<MetaPreview>,
) -> Vec<MetaPreview> {
    if prefer_crew && !crew.is_empty() {
        crew
    } else if !cast.is_empty() {
        cast
    } else {
        crew
    }
}

/// `personCreditsContainCjkTitles`.
fn credits_contain_cjk_titles(credits: Option<&TmdbPersonCombinedCreditsResponse>) -> bool {
    let Some(credits) = credits else { return false };
    credits.cast.iter().chain(&credits.crew).any(|credit| {
        credit
            .title
            .as_deref()
            .or(credit.name.as_deref())
            .is_some_and(contains_cjk_or_hangul)
    })
}

/// `englishCreditTitlesById`: the first non-CJK title or name per credit id.
fn english_credit_titles_by_id(credits: Option<&TmdbPersonCombinedCreditsResponse>) -> HashMap<i64, String> {
    let mut titles = HashMap::new();
    let Some(credits) = credits else { return titles };
    for credit in credits.cast.iter().chain(&credits.crew) {
        let text = [credit.title.as_deref(), credit.name.as_deref()]
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|value| !value.is_empty());
        if let Some(text) = text
            && !contains_cjk_or_hangul(text)
        {
            titles.entry(credit.id).or_insert_with(|| text.to_owned());
        }
    }
    titles
}

/// `mapPersonMovieCreditsFrom*` / `mapPersonTvCreditsFrom*`: posters (or backdrops) of the
/// given media type, by vote average, first occurrence per id. Cast TV credits skip talk-show
/// guest appearances.
fn map_credits(
    credits: &[TmdbPersonCredit],
    tv: bool,
    skip_talk_show_guests: bool,
    language: &str,
    english_titles: &HashMap<i64, String>,
) -> Vec<MetaPreview> {
    let media_type = if tv { "tv" } else { "movie" };
    let mut filtered: Vec<&TmdbPersonCredit> = credits
        .iter()
        .filter(|credit| {
            credit.media_type.as_deref() == Some(media_type)
                && (credit.poster_path.is_some() || credit.backdrop_path.is_some())
                && !(skip_talk_show_guests
                    && is_talk_show_guest_appearance(
                        credit.genre_ids.as_deref().unwrap_or_default(),
                        credit.character.as_deref(),
                    ))
        })
        .collect();
    filtered.sort_by(|a, b| {
        b.vote_average
            .unwrap_or(0.0)
            .partial_cmp(&a.vote_average.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut seen = HashSet::new();
    filtered
        .into_iter()
        .filter_map(|credit| {
            if !seen.insert(credit.id) {
                return None;
            }
            let (localized, original) = if tv {
                (
                    credit.name.as_deref().or(credit.title.as_deref()),
                    credit
                        .original_name
                        .as_deref()
                        .or(credit.original_title.as_deref()),
                )
            } else {
                (
                    credit.title.as_deref().or(credit.name.as_deref()),
                    credit
                        .original_title
                        .as_deref()
                        .or(credit.original_name.as_deref()),
                )
            };
            let title = resolve_person_name(
                localized,
                original,
                english_titles.get(&credit.id).map(String::as_str),
                language,
            )?;
            let poster = build_image_url(credit.poster_path.as_deref(), "w500")
                .or_else(|| build_image_url(credit.backdrop_path.as_deref(), "w780"))?;
            let date = if tv {
                &credit.first_air_date
            } else {
                &credit.release_date
            };
            Some(MetaPreview {
                id: format!("tmdb:{}", credit.id),
                kind: if tv { "series" } else { "movie" }.to_owned(),
                name: title,
                poster: Some(poster),
                banner: build_image_url(credit.backdrop_path.as_deref(), "w780"),
                logo: None,
                poster_shape: PosterShape::default(),
                description: credit.overview.clone().filter(|value| !value.trim().is_empty()),
                release_info: date.as_ref().map(|value| value.chars().take(4).collect()),
                raw_release_date: date.clone(),
                popularity: credit.popularity,
                ..MetaPreview::default()
            })
        })
        .collect()
}

impl TmdbMetadataService {
    /// `fetchPersonDetail`: the person and their combined credits in the TMDB language, with
    /// the English person/credits as fallbacks for a missing biography and CJK names or titles.
    /// `None` when TMDB is off, the person is missing or a request fails. Cached per person,
    /// crew preference and language.
    pub async fn fetch_person_detail(
        &self,
        settings: &TmdbSettings,
        api_key: &str,
        person_id: i64,
        prefer_crew_credits: Option<bool>,
    ) -> Option<PersonDetail> {
        if !settings.enabled {
            return None;
        }
        let language = normalize_tmdb_language(Some(&settings.language));
        let cache_key = format!(
            "{person_id}:{}:{language}",
            prefer_crew_credits.map_or_else(|| "auto".to_owned(), |value| value.to_string())
        );
        if let Some(cached) = self.person_cache.lock().expect("tmdb cache").get(&cache_key) {
            return Some(cached.clone());
        }

        let person_endpoint = format!("person/{person_id}");
        let credits_endpoint = format!("person/{person_id}/combined_credits");
        let query = [("language", language.as_str())];
        let (person, credits) = futures::join!(
            self.fetch::<TmdbPersonResponse>(api_key, &person_endpoint, &query),
            self.fetch::<TmdbPersonCombinedCreditsResponse>(api_key, &credits_endpoint, &query),
        );
        let person = person?;

        let is_cjk_language =
            language.starts_with("ja") || language.starts_with("ko") || language.starts_with("zh");
        let should_fetch_english_person = language != "en"
            && (person
                .biography
                .as_deref()
                .is_none_or(|value| value.trim().is_empty())
                || (!is_cjk_language
                    && person.name.as_deref().is_some_and(contains_cjk_or_hangul)
                    && person.original_name.as_deref().is_none_or(contains_cjk_or_hangul)));
        let should_fetch_english_credits =
            language != "en" && !is_cjk_language && credits_contain_cjk_titles(credits.as_ref());

        let (english_person, english_credits) = futures::join!(
            async {
                if should_fetch_english_person {
                    self.fetch::<TmdbPersonResponse>(api_key, &person_endpoint, &[("language", "en")])
                        .await
                } else {
                    None
                }
            },
            async {
                if should_fetch_english_credits {
                    self.fetch::<TmdbPersonCombinedCreditsResponse>(
                        api_key,
                        &credits_endpoint,
                        &[("language", "en")],
                    )
                    .await
                } else {
                    None
                }
            },
        );
        let english_titles = english_credit_titles_by_id(english_credits.as_ref());

        let biography = if person
            .biography
            .as_deref()
            .is_none_or(|value| value.trim().is_empty())
            && language != "en"
        {
            english_person
                .as_ref()
                .and_then(|english| english.biography.clone())
        } else {
            person.biography.clone()
        }
        .filter(|value| !value.trim().is_empty());

        let prefer_crew = prefer_crew_credits
            .unwrap_or_else(|| should_prefer_crew_credits(person.known_for_department.as_deref()));
        let credits = credits.unwrap_or_default();
        let cast_movies = map_credits(&credits.cast, false, false, &language, &english_titles);
        let crew_movies = map_credits(&credits.crew, false, false, &language, &english_titles);
        let cast_tv = map_credits(&credits.cast, true, true, &language, &english_titles);
        let crew_tv = map_credits(&credits.crew, true, false, &language, &english_titles);

        let non_blank = |value: &Option<String>| value.clone().filter(|text| !text.trim().is_empty());
        let detail = PersonDetail {
            tmdb_id: person.id.unwrap_or(person_id),
            name: resolve_person_name(
                person.name.as_deref(),
                person.original_name.as_deref(),
                english_person
                    .as_ref()
                    .and_then(|english| english.name.as_deref()),
                &language,
            )
            .unwrap_or_else(|| "Unknown".to_owned()),
            biography,
            birthday: non_blank(&person.birthday),
            deathday: non_blank(&person.deathday),
            place_of_birth: non_blank(&person.place_of_birth),
            profile_photo: build_image_url(person.profile_path.as_deref(), "w500"),
            known_for: non_blank(&person.known_for_department),
            movie_credits: select_preferred_credits(prefer_crew, cast_movies, crew_movies),
            tv_credits: select_preferred_credits(prefer_crew, cast_tv, crew_tv),
        };
        self.person_cache
            .lock()
            .expect("tmdb cache")
            .insert(cache_key, detail.clone());
        Some(detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn talk_show_guest_appearances_skip_hosts() {
        assert!(is_talk_show_guest_appearance(&[10767], Some("Self - Guest")));
        assert!(is_talk_show_guest_appearance(&[10767], None));
        assert!(!is_talk_show_guest_appearance(&[10767], Some("Self - Host")));
        assert!(!is_talk_show_guest_appearance(&[10767], Some("Co-Host")));
        assert!(!is_talk_show_guest_appearance(&[10767], Some("cohosts")));
        assert!(!is_talk_show_guest_appearance(&[10767], Some("Hostess")));
        assert!(is_talk_show_guest_appearance(&[10767], Some("Ghostwriter")));
        assert!(is_talk_show_guest_appearance(&[10767], Some("Hosting")));
        assert!(!is_talk_show_guest_appearance(&[18], Some("Guest")));
    }

    #[test]
    fn crew_preference_follows_the_department() {
        assert!(!should_prefer_crew_credits(None));
        assert!(!should_prefer_crew_credits(Some(" Acting ")));
        assert!(!should_prefer_crew_credits(Some("")));
        assert!(should_prefer_crew_credits(Some("Directing")));
    }
}
