//! `TraktRatingsTest.kt`, with the exact requests of every write.

use std::sync::atomic::Ordering::SeqCst;

use super::super::models::TraktSyncRating;
use super::super::test_support::*;
use super::*;
use crate::tracking_media::build_tracking_media_reference;
use crate::trakt_episode_mapping::EpisodeMappingEntry;

fn movie_rating(rating: i32) -> TraktSyncRating {
    TraktSyncRating {
        kind: TraktRatingType::Movie,
        media: a_movie().media,
        rating,
        ..TraktSyncRating::default()
    }
}

async fn seeded(ratings: Vec<TraktSyncRating>) -> Harness {
    let mut snapshot = synced_snapshot(Vec::new(), Vec::new());
    snapshot.ratings = Some(ratings.into());
    let harness = Harness::seeded(&snapshot);
    harness.sync.await_loaded().await;
    harness
}

fn reference(kind: &str, id: &str) -> TrackingMediaReference {
    build_tracking_media_reference(kind, id, None, Some("Title"), None, None, None, None)
}

/// An episode the addon lists as 2x1 and Trakt as 1x25.
fn anime_episode() -> TrackingMediaReference {
    build_tracking_media_reference(
        "series",
        "tt1000004",
        Some("kitsu:45857:1"),
        Some("An Anime"),
        None,
        Some(2),
        Some(1),
        None,
    )
}

async fn trakt_number() -> TraktEpisodeResolution {
    TraktEpisodeResolution::Mapped(EpisodeMappingEntry {
        season: 1,
        episode: 25,
        ..EpisodeMappingEntry::default()
    })
}

async fn unknown() -> TraktEpisodeResolution {
    TraktEpisodeResolution::Unavailable
}

#[tokio::test]
async fn a_stored_rating_is_read_by_any_id_and_by_type() {
    let show = TraktSyncRating {
        kind: TraktRatingType::Show,
        media: media(ids(None, Some(278), Some(1)), Some("Some Show")),
        rating: 3,
        ..TraktSyncRating::default()
    };
    let harness = seeded(vec![movie_rating(9), show]).await;
    let episodes = TraktRatingEpisodes::default();
    let read = |kind: &str, id: &str| episodes.rating(&harness.sync, &reference(kind, id));
    assert_eq!(read("movie", "tt1000003"), StoredRating::Known(Some(9.0)));
    assert_eq!(read("movie", "tmdb:278"), StoredRating::Known(Some(9.0)));
    assert_eq!(read("series", "tmdb:278"), StoredRating::Known(Some(3.0)));
    assert_eq!(read("movie", "tt7"), StoredRating::Known(None));
}

#[tokio::test]
async fn an_anime_episode_rating_is_read_in_the_addon_numbering() {
    let harness = seeded(vec![TraktSyncRating {
        kind: TraktRatingType::Episode,
        media: media(ids(Some("tt1000004"), None, Some(4)), None),
        rating: 8,
        season: Some(1),
        number: Some(25),
        ..TraktSyncRating::default()
    }])
    .await;
    let episodes = TraktRatingEpisodes::default();
    assert_eq!(
        episodes.rating(&harness.sync, &anime_episode()),
        StoredRating::EpisodeUnknown
    );
    assert!(episodes.resolve(1, &anime_episode(), trakt_number).await);
    assert_eq!(
        episodes.rating(&harness.sync, &anime_episode()),
        StoredRating::Known(Some(8.0))
    );
}

#[tokio::test]
async fn rating_an_anime_episode_writes_the_trakt_number_and_applies_locally() {
    let harness = seeded(Vec::new()).await;
    let http = RecordingHttp::answering(
        201,
        r#"{"added":{"movies":0,"shows":0,"seasons":0,"episodes":1},"not_found":{"movies":[],"shows":[],"seasons":[],"episodes":[]}}"#,
    );
    let episodes = TraktRatingEpisodes::default();
    assert!(
        episodes
            .rate(&harness.sync, &http, &anime_episode(), Some(7), trakt_number)
            .await
    );
    assert_eq!(
        http.log(),
        [concat!(
            r#"POST /sync/ratings {"shows":[{"ids":{"imdb":"tt1000004"},"#,
            r#""seasons":[{"number":1,"episodes":[{"number":25,"rating":7}]}]}]}"#
        )]
    );
    assert_eq!(
        episodes.rating(&harness.sync, &anime_episode()),
        StoredRating::Known(Some(7.0))
    );
}

#[tokio::test]
async fn an_episode_whose_trakt_number_is_unknown_is_not_rated() {
    let harness = seeded(Vec::new()).await;
    let http = RecordingHttp::answering(201, "{}");
    let episodes = TraktRatingEpisodes::default();
    assert!(
        !episodes
            .rate(&harness.sync, &http, &anime_episode(), Some(7), unknown)
            .await
    );
    assert!(http.log().is_empty());
}

#[tokio::test]
async fn a_rating_that_trakt_refuses_is_not_kept() {
    let harness = seeded(vec![movie_rating(9)]).await;
    let episodes = TraktRatingEpisodes::default();
    let movie = reference("movie", "tt1000003");
    let show = reference("series", "tt1000001");
    let http = RecordingHttp::answering(
        201,
        r#"{"added":{"movies":0},"not_found":{"movies":[{"ids":{"imdb":"tt1000003"}}]}}"#,
    );
    let rate = |media, value| episodes.rate(&harness.sync, &http, media, Some(value), unknown);
    assert!(!rate(&movie, 5).await);
    *http.answer.lock().unwrap() = (502, String::new());
    assert!(!rate(&show, 3).await);
    http.connected.store(false, SeqCst);
    assert!(!rate(&movie, 5).await);
    assert_eq!(
        http.log(),
        [
            r#"POST /sync/ratings {"movies":[{"ids":{"imdb":"tt1000003"},"rating":5}]}"#,
            r#"POST /sync/ratings {"shows":[{"ids":{"imdb":"tt1000001"},"rating":3}]}"#,
        ]
    );
    assert_eq!(
        episodes.rating(&harness.sync, &movie),
        StoredRating::Known(Some(9.0))
    );
}

#[tokio::test]
async fn removing_a_rating_clears_it() {
    let harness = seeded(vec![movie_rating(9)]).await;
    let http = RecordingHttp::answering(200, r#"{"deleted":{"movies":1}}"#);
    let episodes = TraktRatingEpisodes::default();
    let movie = reference("movie", "tt1000003");
    assert!(episodes.rate(&harness.sync, &http, &movie, None, unknown).await);
    assert_eq!(
        http.log(),
        [r#"POST /sync/ratings/remove {"movies":[{"ids":{"imdb":"tt1000003"}}]}"#]
    );
    assert_eq!(episodes.rating(&harness.sync, &movie), StoredRating::Known(None));
    assert!(supports(&movie));
    assert!(!supports(&reference("movie", "kitsu:5")));
}
