//! `StreamLinkCacheRepository` (Reuse Last Link): the link a title last played from opens again for
//! as long as the profile's setting says.
use super::{Data, now};
use nuvio_core::{
    meta::MetaDetails,
    stream_auto_play::cache::{
        CachedStreamLink, PersistedBingeGroup, binge_group_keys, content_key, stream_link_key, valid_entry,
    },
    streams::{StreamBehaviorHints, StreamItem, StreamProxyHeaders},
};
use nuvio_storage::profile_setting_key;
use nuvio_trackers::progress::StreamResumeState;

/// What `StreamsPanel` reads from the stored progress when it opens.
pub(crate) struct ResumePoint {
    pub(crate) at: StreamResumeState,
    /// The addon it last played from: its results are the ones shown first.
    pub(crate) provider: Option<String>,
}

impl Data {
    fn link_key(&self, meta: &MetaDetails, video: &str) -> String {
        let episode = meta.videos.iter().find(|e| e.id == video);
        let content = content_key(
            &meta.kind,
            video,
            Some(&meta.id),
            episode.and_then(|e| e.season),
            episode.and_then(|e| e.episode),
        );
        profile_setting_key(&stream_link_key(&content), self.profile)
    }

    /// `getValid`: an entry that is too old or unreadable is removed.
    pub(crate) fn last_link(&self, meta: &MetaDetails, video: &str) -> Option<StreamItem> {
        let settings = self.stream_policy().ok()?;
        let hours = i64::from(settings.reuse_last_link_cache_hours);
        if !settings.reuse_last_link_enabled || hours <= 0 {
            return None;
        }
        let key = self.link_key(meta, video);
        let raw = self.db.get_setting(&key).ok()??;
        let entry = valid_entry(&raw, hours * 60 * 60 * 1000, now());
        if entry.is_none() {
            let _ = self.db.remove_setting(&key);
        }
        match entry {
            Some(kept) if kept.nzb_url.is_some() => self.kept_usenet(meta, video, kept),
            entry => entry.map(restore),
        }
    }

    pub(crate) fn keep_link(&self, meta: &MetaDetails, video: &str, mut link: CachedStreamLink) {
        if !self
            .stream_policy()
            .is_ok_and(|settings| settings.reuse_last_link_enabled)
        {
            return;
        }
        link.cached_at_ms = now();
        if let Ok(text) = link.to_storage_json() {
            let _ = self.db.set_setting(&self.link_key(meta, video), &text);
        }
    }

    pub(crate) fn forget_link(&self, meta: &MetaDetails, video: &str) {
        let _ = self.db.remove_setting(&self.link_key(meta, video));
    }

    /// `BingeGroupCacheRepository`: the kind of release a series last played.
    pub(super) fn binge_group(&self, title: &str) -> Option<PersistedBingeGroup> {
        let [group, filename, info_hash] = binge_group_keys(title).map(|key| {
            self.db
                .get_setting(&profile_setting_key(&key, self.profile))
                .ok()?
        });
        Some(PersistedBingeGroup {
            binge_group: group?,
            filename,
            info_hash,
        })
    }

    pub(crate) fn keep_binge_group(&self, title: &str, row: &StreamItem) {
        let Some(group) = row.behavior_hints.binge_group.as_deref() else {
            return;
        };
        let values = [
            Some(group),
            row.behavior_hints.filename.as_deref(),
            row.info_hash.as_deref(),
        ];
        for (key, value) in binge_group_keys(title).into_iter().zip(values) {
            let key = profile_setting_key(&key, self.profile);
            let _ = match value.filter(|value| !value.trim().is_empty()) {
                Some(value) => self.db.set_setting(&key, value),
                None => self.db.remove_setting(&key),
            };
        }
    }

    pub(crate) fn resume_point(&self, meta: &MetaDetails, video: &str) -> Option<ResumePoint> {
        let episode = meta.videos.iter().find(|e| e.id == video);
        let entry = nuvio_trackers::identity::resolve_progress_for_video(
            &self.shown_progress().ok()?,
            video,
            Some(&meta.id),
            episode.and_then(|e| e.season),
            episode.and_then(|e| e.episode),
        );
        Some(ResumePoint {
            at: nuvio_trackers::progress::resolve_stream_resume_state(entry.as_ref(), None, None, false),
            provider: entry.and_then(|entry| entry.provider_addon_id),
        })
    }
}

/// The entry for a result that is ready to play. `None` for what cannot be opened again from a
/// link: a media server's stream and a built-in Usenet release.
pub(super) fn entry(row: &StreamItem) -> Option<CachedStreamLink> {
    if row.addon_id.starts_with("server:") || row.server_target.is_some() || row.nzb_url.is_some() {
        return None;
    }
    let url = super::network_source(row).unwrap_or_default().to_owned();
    let info_hash = row.p2p_info_hash();
    if url.is_empty() && info_hash.is_none() {
        return None;
    }
    let hints = &row.behavior_hints;
    let headers = hints.proxy_headers.clone().filter(|_| !url.is_empty());
    let (request, response) = headers.map_or((None, None), |h| (h.request, h.response));
    Some(CachedStreamLink {
        stream_name: row.label().to_owned(),
        addon_name: row.addon_name.clone(),
        addon_id: row.addon_id.clone(),
        request_headers: request.unwrap_or_default(),
        response_headers: response.unwrap_or_default(),
        filename: hints.filename.clone(),
        video_hash: hints.video_hash.clone(),
        video_size: hints.video_size,
        info_hash,
        file_idx: row.p2p_file_idx(),
        sources: if url.is_empty() {
            row.sources.clone()
        } else {
            Vec::new()
        },
        binge_group: hints.binge_group.clone(),
        stream_type: row.stream_type.clone(),
        addon_logo: row.addon_logo.clone(),
        stream_description: row.description.clone(),
        url,
        ..Default::default()
    })
}

fn restore(link: CachedStreamLink) -> StreamItem {
    let direct = !link.url.trim().is_empty();
    let headers = |map: std::collections::BTreeMap<String, String>| (!map.is_empty()).then_some(map);
    StreamItem {
        name: Some(link.stream_name),
        description: link.stream_description,
        url: direct.then_some(link.url),
        // With both, the result would be taken for a torrent that still needs its link.
        info_hash: link.info_hash.filter(|_| !direct),
        file_idx: link.file_idx.filter(|_| !direct),
        sources: link.sources,
        addon_name: link.addon_name,
        addon_id: link.addon_id,
        addon_logo: link.addon_logo,
        stream_type: link.stream_type,
        behavior_hints: StreamBehaviorHints {
            binge_group: link.binge_group,
            video_hash: link.video_hash,
            video_size: link.video_size,
            filename: link.filename,
            clear_keys: link.clear_keys.filter(|_| direct),
            proxy_headers: direct.then(|| StreamProxyHeaders {
                request: headers(link.request_headers),
                response: headers(link.response_headers),
            }),
            ..Default::default()
        },
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_link_opens_as_the_result_it_came_from() {
        let row = StreamItem {
            name: Some("1080p".into()),
            url: Some("https://media.invalid/a.mkv".into()),
            addon_name: "Fixture".into(),
            addon_id: "addon:fixture:https://addon.invalid/manifest.json".into(),
            behavior_hints: StreamBehaviorHints {
                filename: Some("a.mkv".into()),
                proxy_headers: Some(StreamProxyHeaders {
                    request: Some([("Referer".to_owned(), "https://site.invalid/".to_owned())].into()),
                    response: None,
                }),
                ..Default::default()
            },
            ..Default::default()
        };
        let again = restore(entry(&row).unwrap());
        assert_eq!(super::super::network_source(&again), row.url.as_deref());
        assert_eq!(again.request_headers(), row.request_headers());
        assert_eq!(again.addon_id, row.addon_id);

        let torrent = StreamItem {
            info_hash: Some("0123456789abcdef0123456789abcdef01234567".into()),
            file_idx: Some(2),
            addon_name: "Fixture".into(),
            ..Default::default()
        };
        let again = restore(entry(&torrent).unwrap());
        assert!(again.url.is_none() && again.needs_local_debrid_resolve());
        assert_eq!(again.p2p_file_idx(), Some(2));

        let server = StreamItem {
            addon_id: "server:fixture".into(),
            ..row.clone()
        };
        assert!(
            entry(&server).is_none(),
            "a media server's link ends with its session"
        );
        assert!(entry(&StreamItem::default()).is_none());
    }
}
