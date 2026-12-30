//! Simkl as a rating provider (`SimklRatings.kt` at `upstream/Dev` @ `3bc13a527`): the user's
//! rating of a film or show lives on its library entry; `/sync/ratings` sets it and
//! `/sync/ratings/remove` clears it, and an answer without `not_found` items is committed to the
//! stored snapshot.

use serde_json::{Map, Value, json};

use super::models::{SimklLibraryEntry, SimklMediaType, SimklSyncSnapshot};
use super::mutations::{to_simkl_json_object, to_simkl_media};
use crate::tracking::SimklAnimeIdPreference;
use crate::tracking_media::{TrackingMediaKind, TrackingMediaReference};

/// `SimklRatings.supports`: films and shows (not episodes) with an id or a title.
pub fn supports(media: &TrackingMediaReference) -> bool {
    media.episode.is_none() && media.has_resolvable_identity()
}

fn is_movie_reference(media: &TrackingMediaReference) -> bool {
    media.kind == TrackingMediaKind::Movie
        || media
            .catalog
            .as_ref()
            .is_some_and(|catalog| matches!(catalog.content_type.to_lowercase().as_str(), "movie" | "film"))
}

/// `ratingEntry`: the library entry of the same kind matching the catalog id or the media.
pub fn rating_entry<'a>(
    snapshot: &'a SimklSyncSnapshot,
    media: &TrackingMediaReference,
    preference: SimklAnimeIdPreference,
) -> Option<&'a SimklLibraryEntry> {
    let movie = is_movie_reference(media);
    let target = to_simkl_media(media);
    snapshot.entries.iter().find(|entry| {
        entry.is_movie_entry() == movie
            && (media
                .catalog
                .as_ref()
                .is_some_and(|catalog| entry.matches_content_id(&catalog.content_id, preference))
                || entry
                    .media()
                    .is_some_and(|candidate| candidate.matches_target(&target)))
    })
}

/// `rating`: the stored rating, out of 10.
pub fn rating(
    snapshot: &SimklSyncSnapshot,
    media: &TrackingMediaReference,
    preference: SimklAnimeIdPreference,
) -> Option<f64> {
    rating_entry(snapshot, media, preference)
        .and_then(|entry| entry.user_rating)
        .map(f64::from)
}

/// `withRating`: the snapshot with the entry's rating set or cleared; `None` without an entry.
pub fn with_rating(
    snapshot: &SimklSyncSnapshot,
    media: &TrackingMediaReference,
    rating: Option<i32>,
    rated_at: Option<String>,
    preference: SimklAnimeIdPreference,
) -> Option<SimklSyncSnapshot> {
    let entry = rating_entry(snapshot, media, preference)?;
    let index = snapshot
        .entries
        .iter()
        .position(|candidate| std::ptr::eq(candidate, entry))?;
    let mut next = snapshot.clone();
    let target = &mut next.entries[index];
    target.user_rating = rating;
    target.user_rated_at = rated_at.filter(|_| rating.is_some());
    Some(next)
}

/// `buildSimklRatingBody`: anime under `anime` (removals under `shows`), films under `movies`,
/// everything else under `shows`.
pub fn build_rating_body(
    media: &TrackingMediaReference,
    entry: Option<&SimklLibraryEntry>,
    rating: Option<i32>,
) -> String {
    let anime = entry.map(|entry| entry.media_type) == Some(SimklMediaType::Anime)
        || (entry.is_none() && media.kind == TrackingMediaKind::Anime);
    let bucket = if anime {
        if rating.is_none() { "shows" } else { "anime" }
    } else if entry.map(|entry| entry.media_type) == Some(SimklMediaType::Movies)
        || (entry.is_none() && media.kind == TrackingMediaKind::Movie)
    {
        "movies"
    } else {
        "shows"
    };
    let mut item = Map::new();
    if let Some(rating) = rating {
        item.insert("rating".into(), json!(rating));
    }
    if let Some(title) = media.title.as_deref().filter(|title| !title.trim().is_empty()) {
        item.insert("title".into(), json!(title));
    }
    if let Some(year) = media.year {
        item.insert("year".into(), json!(year));
    }
    if let Some(ids) = to_simkl_json_object(&media.ids) {
        item.insert("ids".into(), Value::Object(ids));
    }
    let mut body = Map::new();
    body.insert(bucket.into(), Value::Array(vec![Value::Object(item)]));
    Value::Object(body).to_string()
}

/// `simklNotFoundCount`: the items listed under `not_found`.
pub fn not_found_count(body: &str) -> usize {
    let Ok(Value::Object(payload)) = serde_json::from_str::<Value>(body) else {
        return 0;
    };
    let Some(Value::Object(not_found)) = payload.get("not_found") else {
        return 0;
    };
    not_found
        .values()
        .map(|value| value.as_array().map_or(0, Vec::len))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simkl::models::SimklMedia;
    use crate::tracking_media::{TrackingCatalogReference, TrackingEpisode, TrackingExternalIds};

    fn film(imdb: &str) -> TrackingMediaReference {
        TrackingMediaReference {
            kind: TrackingMediaKind::Movie,
            title: Some("Example Film".into()),
            year: Some(2020),
            ids: TrackingExternalIds {
                imdb: Some(imdb.into()),
                ..TrackingExternalIds::default()
            },
            episode: None,
            catalog: Some(TrackingCatalogReference {
                content_id: imdb.into(),
                content_type: "movie".into(),
                video_id: None,
            }),
            poster_url: None,
        }
    }

    fn rated_entry(imdb: &str, rating: Option<i32>) -> SimklLibraryEntry {
        let mut ids = indexmap::IndexMap::new();
        ids.insert("imdb".to_string(), json!(imdb));
        SimklLibraryEntry {
            media_type: SimklMediaType::Movies,
            user_rating: rating,
            movie: Some(SimklMedia {
                title: Some("Example Film".into()),
                year: Some(2020),
                ids: ids.into_iter().collect(),
                ..SimklMedia::default()
            }),
            ..SimklLibraryEntry::default()
        }
    }

    #[test]
    fn episodes_and_unidentified_media_are_not_rateable() {
        let mut episode = film("tt1");
        episode.kind = TrackingMediaKind::Show;
        episode.episode = Some(TrackingEpisode::default());
        assert!(!supports(&episode));
        let mut anonymous = film("tt1");
        anonymous.ids = TrackingExternalIds::default();
        anonymous.title = None;
        assert!(!supports(&anonymous));
        assert!(supports(&film("tt1")));
    }

    #[test]
    fn reads_and_rewrites_the_matching_entry() {
        let snapshot = SimklSyncSnapshot {
            entries: vec![rated_entry("tt1", Some(7)), rated_entry("tt2", None)],
            ..SimklSyncSnapshot::default()
        };
        let preference = SimklAnimeIdPreference::default();
        assert_eq!(rating(&snapshot, &film("tt1"), preference), Some(7.0));
        assert_eq!(rating(&snapshot, &film("tt2"), preference), None);
        let next = with_rating(&snapshot, &film("tt2"), Some(9), Some("now".into()), preference).unwrap();
        assert_eq!(next.entries[1].user_rating, Some(9));
        assert_eq!(next.entries[1].user_rated_at.as_deref(), Some("now"));
        let cleared = with_rating(&next, &film("tt2"), None, Some("later".into()), preference).unwrap();
        assert_eq!(cleared.entries[1].user_rating, None);
        assert_eq!(cleared.entries[1].user_rated_at, None);
        assert!(with_rating(&snapshot, &film("tt3"), Some(5), None, preference).is_none());
    }

    #[test]
    fn body_buckets_follow_the_entry_and_the_kind() {
        let movie = build_rating_body(&film("tt1"), None, Some(8));
        let value: Value = serde_json::from_str(&movie).unwrap();
        assert_eq!(value["movies"][0]["rating"], json!(8));
        assert_eq!(value["movies"][0]["title"], json!("Example Film"));
        assert_eq!(value["movies"][0]["ids"]["imdb"], json!("tt1"));

        let mut anime = film("tt1");
        anime.kind = TrackingMediaKind::Anime;
        let set: Value = serde_json::from_str(&build_rating_body(&anime, None, Some(6))).unwrap();
        assert!(set.get("anime").is_some());
        let removed: Value = serde_json::from_str(&build_rating_body(&anime, None, None)).unwrap();
        assert!(removed.get("shows").is_some());
        assert!(removed["shows"][0].get("rating").is_none());
    }

    #[test]
    fn counts_not_found_items() {
        assert_eq!(
            not_found_count(r#"{"not_found":{"movies":[{}],"shows":[{},{}]}}"#),
            3
        );
        assert_eq!(not_found_count(r#"{"added":{}}"#), 0);
        assert_eq!(not_found_count("not json"), 0);
    }
}
