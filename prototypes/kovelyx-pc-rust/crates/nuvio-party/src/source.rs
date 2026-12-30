//! `PartySource.matches` (`PartySourceMatch.kt`).

use nuvio_core::StreamItem;

use crate::models::PartySource;

impl PartySource {
    /// Matches a party media source against a stream: info hash (+ optional file index),
    /// otherwise filename, otherwise addon id + stream label.
    pub fn matches(&self, stream: &StreamItem) -> bool {
        let hash = self
            .info_hash
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if let Some(hash) = hash {
            let stream_hash = stream.p2p_info_hash();
            if let Some(stream_hash) = stream_hash
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                let index = self.file_idx;
                let stream_index = stream.p2p_file_idx();
                if hash.eq_ignore_ascii_case(stream_hash)
                    && (index.is_none() || stream_index.is_none() || index == stream_index)
                {
                    return true;
                }
            }
        }
        let filename = self
            .filename
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if let Some(filename) = filename {
            let stream_filename = stream.behavior_hints.filename.clone().or_else(|| {
                stream
                    .client_resolve
                    .as_ref()
                    .and_then(|value| value.filename.clone())
            });
            if let Some(stream_filename) = stream_filename
                && !stream_filename.trim().is_empty()
                && filename.eq_ignore_ascii_case(stream_filename.trim())
            {
                return true;
            }
        }
        let label = self
            .name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if let Some(label) = label {
            return self.addon_id.as_deref() == Some(stream.addon_id.as_str())
                && stream.label().trim().eq_ignore_ascii_case(label);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use nuvio_core::StreamItem;
    use nuvio_core::streams::{StreamBehaviorHints, StreamProxyHeaders};

    use super::*;

    fn stream() -> StreamItem {
        StreamItem {
            name: Some("TB HD".into()),
            addon_id: "addon:example".into(),
            info_hash: Some("ABC123".into()),
            file_idx: Some(2),
            behavior_hints: StreamBehaviorHints {
                filename: Some("Movie.mkv".into()),
                proxy_headers: Some(StreamProxyHeaders {
                    request: Some(BTreeMap::new()),
                    response: None,
                }),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn matches_hash_index_filename_and_label_in_order() {
        let source = PartySource {
            info_hash: Some("abc123".into()),
            file_idx: Some(2),
            ..Default::default()
        };
        assert!(source.matches(&stream()));
        assert!(
            !PartySource {
                file_idx: Some(3),
                ..source.clone()
            }
            .matches(&stream())
        );
        assert!(
            PartySource {
                filename: Some("movie.MKV".into()),
                ..Default::default()
            }
            .matches(&stream())
        );
        assert!(
            PartySource {
                addon_id: Some("addon:example".into()),
                name: Some("tb hd".into()),
                ..Default::default()
            }
            .matches(&stream())
        );
        assert!(
            !PartySource {
                addon_id: Some("addon:other".into()),
                name: Some("tb hd".into()),
                ..Default::default()
            }
            .matches(&stream())
        );
    }
}
