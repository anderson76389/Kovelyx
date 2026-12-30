//! Another link of a source whose own ran out (`refresh_expired_link`): the search is made again,
//! and what it finds of the same source is resolved anew.
use super::Data;
use nuvio_core::{
    meta::MetaDetails,
    streams::{StreamItem, has_likely_expiring_playback_credentials},
};
use nuvio_engines::debrid::{DebridSettings, direct_resolver::DirectDebridPlaybackResolver};
use std::{sync::Arc, time::Duration};

/// How long the sources are waited for.
const PATIENCE: Duration = Duration::from_secs(15);

fn same(one: Option<&str>, other: Option<&str>) -> bool {
    one.is_some_and(|one| {
        !one.trim().is_empty() && other.is_some_and(|other| other.eq_ignore_ascii_case(one))
    })
}

/// `findCredentialRefreshCandidate`: what is most like `lost`, from the same addon.
fn alike(
    rows: &[Arc<StreamItem>],
    lost: &StreamItem,
    url: &str,
    debrid: &DebridSettings,
) -> Option<StreamItem> {
    let usable = |row: &&StreamItem| {
        let of_addon = match lost.addon_id.trim().is_empty() {
            true => row.addon_name == lost.addon_name,
            false => row.addon_id == lost.addon_id,
        };
        let fresh = row.playable_direct_url().is_some_and(|other| other != url);
        of_addon
            && (fresh
                || row.debrid_resolved
                || DirectDebridPlaybackResolver::should_resolve_to_playable_stream(debrid, row))
    };
    let score = |row: &StreamItem| {
        let hints = (&row.behavior_hints, &lost.behavior_hints);
        let expires = row
            .playable_direct_url()
            .is_some_and(has_likely_expiring_playback_credentials);
        [
            (same(lost.info_hash.as_deref(), row.info_hash.as_deref()), 60),
            (row.label() == lost.label(), 40),
            (same(hints.1.filename.as_deref(), hints.0.filename.as_deref()), 30),
            (
                same(hints.1.binge_group.as_deref(), hints.0.binge_group.as_deref()),
                20,
            ),
            (expires, 5),
        ]
        .into_iter()
        .map(|(is, points)| if is { points } else { 0 })
        .sum::<i32>()
    };
    let mut best: Option<(i32, &StreamItem)> = None;
    for row in rows.iter().map(|row| &**row).filter(usable) {
        let score = score(row);
        // The first of equals.
        if best.is_none_or(|(most, _)| score > most) {
            best = Some((score, row));
        }
    }
    best.map(|(_, row)| row.clone())
}

impl Data {
    pub(crate) async fn fresh_link(
        &self,
        title: &Arc<MetaDetails>,
        video: &str,
        lost: &StreamItem,
        url: &str,
    ) -> Option<StreamItem> {
        let debrid = self.debrid_settings();
        let find = async {
            let mut search = self.search_streams(title, video, true).await.ok()?;
            loop {
                let (rows, settled) = {
                    let state = search.borrow_and_update();
                    (state.rows(), state.settled())
                };
                let found = alike(&rows, lost, url, &debrid);
                if found.is_some() || settled || search.changed().await.is_err() {
                    return found;
                }
            }
        };
        let mut found = tokio::time::timeout(PATIENCE, find).await.ok()??;
        if std::mem::take(&mut found.debrid_resolved) {
            found.url = None;
        }
        let episode = title.videos.iter().find(|episode| episode.id == video);
        let (season, number) = (episode.and_then(|e| e.season), episode.and_then(|e| e.episode));
        let found = self.resolve_debrid_again(&found, season, number).await.ok()?;
        let fresh = found.playable_direct_url().is_some_and(|fresh| fresh != url);
        fresh.then_some(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_source_is_found_among_the_new_ones() {
        let row = |addon: &str, name: &str, file: &str, url: &str| StreamItem {
            addon_id: addon.into(),
            name: Some(name.into()),
            url: Some(url.into()),
            behavior_hints: nuvio_core::streams::StreamBehaviorHints {
                filename: Some(file.into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let gone = "https://a.invalid/1?token=old";
        let lost = row("one", "1080p", "Film.mkv", gone);
        let rows = [
            row("two", "1080p", "Film.mkv", "https://b.invalid/1"),
            row("one", "720p", "Small.mkv", "https://a.invalid/2"),
            row("one", "1080p", "Film.mkv", "https://a.invalid/1?token=new"),
            row("one", "1080p", "Film.mkv", gone),
        ];
        let debrid = DebridSettings::default();
        let rows = rows.map(Arc::new);
        let found = |rows: &[Arc<StreamItem>]| alike(rows, &lost, gone, &debrid).and_then(|row| row.url);
        assert_eq!(found(&rows).as_deref(), Some("https://a.invalid/1?token=new"));
        // Nothing alike is better than nothing of the addon, as in the release.
        assert_eq!(found(&rows[..2]).as_deref(), Some("https://a.invalid/2"));
        assert_eq!(found(&rows[..1]), None);
        assert_eq!(found(&rows[3..]), None, "the one that failed");
    }
}
