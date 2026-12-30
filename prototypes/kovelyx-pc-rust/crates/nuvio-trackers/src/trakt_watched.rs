//! `TraktWatchedProjection` (`TraktWatchedSyncAdapter.kt`): the watched movies and episodes as
//! watched items plus the keys of their other ids. The snapshot projection feeds it.

use crate::trakt_sync::models::TraktSyncIds;
use crate::watched::{WatchedItem, watched_item_key};
use indexmap::IndexMap;
use std::collections::{BTreeSet, HashMap};

/// `TraktWatchedProjectionCandidate`.
#[derive(Debug, Clone, PartialEq)]
pub struct TraktWatchedProjectionCandidate {
    pub item: WatchedItem,
    pub content_ids: Vec<String>,
}

/// `TraktWatchedProjection`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TraktWatchedProjection {
    pub items: Vec<WatchedItem>,
    pub extra_watched_keys: BTreeSet<String>,
}

/// `traktWatchedContentIds`: imdb, `tmdb:`, `trakt:`, slug, `tvdb:`, distinct.
pub fn trakt_watched_content_ids(ids: &TraktSyncIds) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |value: String| {
        if !out.contains(&value) {
            out.push(value);
        }
    };
    if let Some(imdb) = ids
        .imdb
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        push(imdb.to_string());
    }
    if let Some(tmdb) = ids.tmdb {
        push(format!("tmdb:{tmdb}"));
    }
    if let Some(trakt) = ids.trakt {
        push(format!("trakt:{trakt}"));
    }
    if let Some(slug) = ids
        .slug
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        push(slug.to_string());
    }
    if let Some(tvdb) = ids.tvdb {
        push(format!("tvdb:{tvdb}"));
    }
    out
}

/// `ambiguousTraktWatchedShowIds`: ids found on more than one show.
pub fn ambiguous_trakt_watched_show_ids(content_ids_by_show: &[Vec<String>]) -> BTreeSet<String> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for ids in content_ids_by_show {
        let unique: BTreeSet<&str> = ids.iter().map(String::as_str).collect();
        for id in unique {
            *counts.entry(id).or_default() += 1;
        }
    }
    counts
        .into_iter()
        .filter(|(_, count)| *count > 1)
        .map(|(id, _)| id.to_string())
        .collect()
}

/// `buildTraktWatchedProjection`: one item per key (newest mark wins), newest first, plus the
/// keys of each candidate's other ids.
pub fn build_trakt_watched_projection(
    candidates: &[TraktWatchedProjectionCandidate],
) -> TraktWatchedProjection {
    let mut by_key: IndexMap<String, &WatchedItem> = IndexMap::new();
    for candidate in candidates {
        let item = &candidate.item;
        let key = watched_item_key(&item.kind, &item.id, item.season, item.episode);
        match by_key.get(&key) {
            Some(existing) if existing.marked_at_epoch_ms >= item.marked_at_epoch_ms => {}
            _ => {
                by_key.insert(key, item);
            }
        }
    }
    let mut items: Vec<WatchedItem> = by_key.into_values().cloned().collect();
    items.sort_by_key(|item| std::cmp::Reverse(item.marked_at_epoch_ms));
    let mut extra_watched_keys = BTreeSet::new();
    for candidate in candidates {
        let item = &candidate.item;
        let stored = watched_item_key(&item.kind, &item.id, item.season, item.episode);
        for content_id in &candidate.content_ids {
            let key = watched_item_key(&item.kind, content_id, item.season, item.episode);
            if key != stored {
                extra_watched_keys.insert(key);
            }
        }
    }
    TraktWatchedProjection {
        items,
        extra_watched_keys,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_ids_follow_the_upstream_order() {
        let all = TraktSyncIds {
            trakt: Some(3),
            slug: Some(" slug ".into()),
            imdb: Some("tt1".into()),
            tmdb: Some(2),
            tvdb: Some(4),
        };
        assert_eq!(
            trakt_watched_content_ids(&all),
            ["tt1", "tmdb:2", "trakt:3", "slug", "tvdb:4"]
        );
        assert!(trakt_watched_content_ids(&TraktSyncIds::default()).is_empty());
    }

    #[test]
    fn projection_keeps_the_newest_duplicate() {
        let older = TraktWatchedProjectionCandidate {
            item: WatchedItem {
                marked_at_epoch_ms: 1,
                ..WatchedItem::new("tt1", "movie", "Old", None, None)
            },
            content_ids: vec!["tt1".into()],
        };
        let newer = TraktWatchedProjectionCandidate {
            item: WatchedItem {
                marked_at_epoch_ms: 2,
                ..WatchedItem::new("tt1", "movie", "New", None, None)
            },
            content_ids: vec!["tt1".into()],
        };
        let projection = build_trakt_watched_projection(&[older, newer]);
        assert_eq!(projection.items.len(), 1);
        assert_eq!(projection.items[0].name, "New");
    }
}
