//! MDBList as a rating provider (`MdbListUserRatings.kt` at `upstream/Dev` @ `3bc13a527`): the
//! snapshot's `ratings` bucket holds the user's ratings; `/sync/ratings` sets one and
//! `/sync/ratings/remove` clears it. The write itself runs through the sync repository (see the
//! shell's `tracking_ratings.rs`); these are its pure parts.

use serde_json::{Map, Value, json};

use super::sync::{MdbListItemType, MdbListRatingRecord, MdbListSyncSnapshot};
use super::writes::{MdbListMutationTarget, mutation_target};
use crate::tracking_media::TrackingMediaReference;

/// `MdbListUserRatings.supports`: media with an id MDBList understands.
pub fn supports(media: &TrackingMediaReference) -> bool {
    super::projection::to_mdblist_ids(&media.ids).is_some()
}

/// `MdbListSyncSnapshot.userRating`.
pub fn user_rating(snapshot: &MdbListSyncSnapshot, reference: &TrackingMediaReference) -> Option<f64> {
    let ratings = snapshot.ratings.as_ref()?;
    let target = mutation_target(snapshot, reference)?;
    ratings
        .iter()
        .find(|record| matches(record, &target))
        .map(|record| record.rating)
}

/// `MdbListRatingRecord.matches`.
pub fn matches(record: &MdbListRatingRecord, target: &MdbListMutationTarget) -> bool {
    record.kind == target.kind
        && record.media.ids.matches(&target.media.ids)
        && (record.kind != MdbListItemType::Episode
            || (record.episode_tmdb_id.is_some() && record.episode_tmdb_id == target.episode_tmdb_id)
            || (record.episode_tvdb_id.is_some() && record.episode_tvdb_id == target.episode_tvdb_id)
            || (record.season == target.season && record.episode == target.episode))
}

fn rating_items(ids: Value, rating: Option<i32>) -> Value {
    let mut item = Map::new();
    item.insert("ids".into(), ids);
    if let Some(rating) = rating {
        item.insert("rating".into(), json!(rating));
    }
    Value::Array(vec![Value::Object(item)])
}

/// `mdbListRatingPayload`: films under `movies`, shows and seasons under `shows`, episodes under
/// `episodes` by their own ids, or nested in their show by number.
pub fn rating_payload(target: &MdbListMutationTarget, rating: Option<i32>) -> String {
    let mut episode_ids = Map::new();
    if let Some(tmdb) = target.episode_tmdb_id {
        episode_ids.insert("tmdb".into(), json!(tmdb));
    }
    if let Some(tvdb) = target.episode_tvdb_id {
        episode_ids.insert("tvdb".into(), json!(tvdb));
    }
    let mut body = Map::new();
    if target.kind == MdbListItemType::Movie {
        body.insert(
            "movies".into(),
            rating_items(target.media.ids.request_ids(), rating),
        );
    } else if target.kind != MdbListItemType::Episode {
        body.insert(
            "shows".into(),
            rating_items(target.media.ids.request_ids(), rating),
        );
    } else if !episode_ids.is_empty() {
        body.insert(
            "episodes".into(),
            rating_items(Value::Object(episode_ids), rating),
        );
    } else {
        let mut episode = Map::new();
        episode.insert("number".into(), json!(target.episode));
        if let Some(rating) = rating {
            episode.insert("rating".into(), json!(rating));
        }
        body.insert(
            "shows".into(),
            json!([{
                "ids": target.media.ids.request_ids(),
                "seasons": [{ "number": target.season, "episodes": [Value::Object(episode)] }],
            }]),
        );
    }
    Value::Object(body).to_string()
}

/// The snapshot's ratings after a successful write: the target's record replaced by the new
/// rating, or removed. `None` when the bucket was never loaded.
pub fn with_rating(
    ratings: Option<&[MdbListRatingRecord]>,
    target: &MdbListMutationTarget,
    rating: Option<i32>,
    rated_at: &str,
) -> Option<Vec<MdbListRatingRecord>> {
    let ratings = ratings?;
    let mut next: Vec<MdbListRatingRecord> = ratings
        .iter()
        .filter(|record| !matches(record, target))
        .cloned()
        .collect();
    if let Some(rating) = rating {
        next.push(MdbListRatingRecord {
            kind: target.kind,
            media: target.media.clone(),
            rating: f64::from(rating),
            rated_at: rated_at.to_string(),
            season: target.season,
            episode: target.episode,
            episode_tmdb_id: target.episode_tmdb_id,
            episode_tvdb_id: target.episode_tvdb_id,
        });
    }
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mdblist::sync::{MdbListIds, MdbListMedia};

    fn target(kind: MdbListItemType) -> MdbListMutationTarget {
        MdbListMutationTarget {
            kind,
            media: MdbListMedia {
                ids: MdbListIds {
                    imdb: Some("tt1".into()),
                    tmdb: Some(10),
                    ..MdbListIds::default()
                },
                ..MdbListMedia::default()
            },
            season: Some(1),
            episode: Some(2),
            episode_title: None,
            episode_tmdb_id: None,
            episode_tvdb_id: None,
            scrobble_coordinates_resolved: true,
        }
    }

    #[test]
    fn episode_changes_do_not_replace_the_show_or_other_episodes() {
        let show = target(MdbListItemType::Show);
        let episode = target(MdbListItemType::Episode);
        let mut other = target(MdbListItemType::Episode);
        other.season = Some(0);
        let mut ratings = Some(Vec::new());
        for (item, score) in [(&show, 9), (&other, 6), (&episode, 5), (&episode, 8)] {
            ratings = with_rating(ratings.as_deref(), item, Some(score), "now");
        }
        let ratings = ratings.unwrap();
        assert_eq!(ratings.len(), 3);
        assert_eq!(
            ratings.iter().find(|row| matches(row, &episode)).unwrap().rating,
            8.0
        );
        let kept = with_rating(Some(&ratings), &episode, None, "now").unwrap();
        assert_eq!(kept.len(), 2);
        assert!(kept.iter().any(|row| matches(row, &show) && row.rating == 9.0));
        assert!(kept.iter().any(|row| matches(row, &other) && row.rating == 6.0));
    }

    #[test]
    fn payload_buckets() {
        let movie: Value =
            serde_json::from_str(&rating_payload(&target(MdbListItemType::Movie), Some(8))).unwrap();
        assert_eq!(movie["movies"][0]["rating"], json!(8));
        assert_eq!(movie["movies"][0]["ids"]["imdb"], json!("tt1"));

        let removed: Value =
            serde_json::from_str(&rating_payload(&target(MdbListItemType::Show), None)).unwrap();
        assert!(removed["shows"][0].get("rating").is_none());

        let nested: Value =
            serde_json::from_str(&rating_payload(&target(MdbListItemType::Episode), Some(5))).unwrap();
        assert_eq!(nested["shows"][0]["seasons"][0]["number"], json!(1));
        assert_eq!(
            nested["shows"][0]["seasons"][0]["episodes"][0]["number"],
            json!(2)
        );
        assert_eq!(
            nested["shows"][0]["seasons"][0]["episodes"][0]["rating"],
            json!(5)
        );

        let mut by_id = target(MdbListItemType::Episode);
        by_id.episode_tmdb_id = Some(99);
        let episode: Value = serde_json::from_str(&rating_payload(&by_id, Some(4))).unwrap();
        assert_eq!(episode["episodes"][0]["ids"]["tmdb"], json!(99));
    }

    #[test]
    fn rating_replaces_or_removes_the_record() {
        let movie = target(MdbListItemType::Movie);
        let rated = with_rating(Some(&[]), &movie, Some(7), "2026-01-01T00:00:00Z").unwrap();
        assert_eq!(rated.len(), 1);
        assert!(matches(&rated[0], &movie));
        let changed = with_rating(Some(&rated), &movie, Some(9), "later").unwrap();
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].rating, 9.0);
        assert!(with_rating(Some(&changed), &movie, None, "x").unwrap().is_empty());
        assert!(with_rating(None, &movie, Some(3), "x").is_none());
    }
}
