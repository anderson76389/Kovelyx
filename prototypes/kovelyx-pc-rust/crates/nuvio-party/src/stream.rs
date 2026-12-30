//! `PartyStream.toStreamItem`, shareable-URL guard and ClearKey normalization.

use nuvio_core::StreamItem;
use nuvio_core::streams::{StreamBehaviorHints, StreamProxyHeaders};

use crate::models::PartyStream;

/// `isShareableStreamUrl` (`PartyModels.kt:81-83`): public http(s) URLs only; local/private
/// loopback hosts and non-web schemes are rejected. Private LAN hosts such as `192.168.x.x`
/// are allowed by the upstream regex.
pub fn is_shareable_stream_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let rest = if let Some(rest) = lower.strip_prefix("https://") {
        rest
    } else if let Some(rest) = lower.strip_prefix("http://") {
        rest
    } else {
        return false;
    };
    let host = rest
        .split(|character: char| character == '/' || character.is_whitespace())
        .next()
        .unwrap_or("");
    if host.is_empty() {
        return false;
    }
    !(host.starts_with("localhost")
        || host.starts_with("127.")
        || host.starts_with("0.0.0.0")
        || host.starts_with("[::1]"))
}

/// The host's share guard (`currentPartyStream`, `PlayerScreenRuntimeParty.kt:209-213`), made
/// stricter for security (SEC-02, deliberate deviation): upstream only refuses a media-server
/// stream that signs in through its headers, but Jellyfin/Emby put the account token in the URL
/// (`api_key`), so every member would receive it. This refuses any media-server stream and any
/// URL whose query carries a credential parameter. Plain LAN and public URLs are still shared.
pub fn can_share_stream(url: &str, from_media_server: bool) -> bool {
    !from_media_server
        && is_shareable_stream_url(url)
        && !nuvio_core::media_source::url_carries_credential(url)
}

/// `toStreamClearKeys` (`StreamClearKeys.kt:16-44`): normalize `kid:key` pairs to lowercase
/// hex. Secrets: never log the result.
pub fn normalize_stream_clear_keys(raw: &str) -> Option<String> {
    nuvio_core::streams::normalize_stream_clear_keys(raw)
}

impl PartyStream {
    /// `PartyStream.toStreamItem` (`PartyModels.kt:62-78`).
    pub fn to_stream_item(&self) -> StreamItem {
        let has_headers = !self.headers.is_empty() || !self.response_headers.is_empty();
        let proxy_headers = has_headers.then(|| StreamProxyHeaders {
            request: (!self.headers.is_empty()).then(|| self.headers.clone()),
            response: (!self.response_headers.is_empty()).then(|| self.response_headers.clone()),
        });
        StreamItem {
            name: self.name.clone(),
            description: self.description.clone(),
            url: Some(self.url.clone()),
            addon_name: self.addon_name.clone(),
            addon_id: self.addon_id.clone(),
            addon_logo: self.addon_logo.clone(),
            stream_type: self.stream_type.clone(),
            behavior_hints: StreamBehaviorHints {
                binge_group: self.binge_group.clone(),
                video_size: self.video_size,
                filename: self.filename.clone(),
                proxy_headers,
                clear_keys: self.clear_keys.as_deref().and_then(normalize_stream_clear_keys),
                ..Default::default()
            },
            badges: self.badges.clone(),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use nuvio_core::StreamBadge;

    use super::*;

    fn stream() -> PartyStream {
        PartyStream {
            media_key: "movie|tt1||".into(),
            url: "https://cdn.example.com/movie.mkv".into(),
            headers: BTreeMap::from([("Referer".into(), "https://example.com".into())]),
            response_headers: BTreeMap::from([("Content-Type".into(), "video/x-matroska".into())]),
            name: Some("TB HD".into()),
            description: Some("Movie 2017\n1.5 GB".into()),
            addon_name: "Synthetic Addon".into(),
            addon_id: "addon:example".into(),
            addon_logo: Some("https://example.com/logo.png".into()),
            filename: Some("movie.mkv".into()),
            video_size: Some(1_500_000_000),
            binge_group: Some("example|720p".into()),
            badges: vec![StreamBadge {
                name: "HDR".into(),
                image_url: "https://example.com/hdr.png".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn remote_links_can_be_shared() {
        assert!(is_shareable_stream_url("https://cdn.example.com/movie.mkv"));
        assert!(is_shareable_stream_url("http://192.168.1.20:8096/video"));
    }

    #[test]
    fn local_and_non_web_links_cannot_be_shared() {
        assert!(!is_shareable_stream_url("http://127.0.0.1:11470/stream"));
        assert!(!is_shareable_stream_url("http://localhost:8080/video"));
        assert!(!is_shareable_stream_url("http://[::1]:8080/video"));
        assert!(!is_shareable_stream_url("http://0.0.0.0/video"));
        assert!(!is_shareable_stream_url("file:///data/movie.mkv"));
        assert!(!is_shareable_stream_url("magnet:?xt=urn:btih:abc"));
    }

    #[test]
    fn host_shares_plain_lan_and_public_streams() {
        assert!(can_share_stream("https://cdn.example.com/movie.mkv", false));
        assert!(can_share_stream(
            "http://192.168.1.20:8080/movie.mkv?quality=1080p",
            false
        ));
        assert!(can_share_stream(
            "https://addon.example.com/resolve/abc/movie.mkv?token=signed-cdn-link",
            false
        ));
    }

    #[test]
    fn host_never_shares_media_server_credentials() {
        // Jellyfin/Emby direct play and transcode, Plex, and other signed query parameters.
        for url in [
            "http://192.168.1.20:8096/Videos/item1/stream?static=true&mediaSourceId=ms1&api_key=secret",
            "https://media.example.com/jellyfin/videos/item1/master.m3u8?MediaSourceId=ms1&ApiKey=secret",
            "http://192.168.1.20:32400/library/parts/5/123/file.mkv?X-Plex-Token=secret",
            "http://emby.local:8096/Videos/item1/stream?X-Emby-Token=secret",
            "http://emby.local:8096/Videos/item1/stream?x-mediabrowser-token=secret",
            "https://api.example.com/file.mkv?access_token=secret",
        ] {
            assert!(!can_share_stream(url, false), "{url}");
            assert!(!can_share_stream(url, true), "{url}");
        }
        // A media-server stream is never shared, even when its URL carries no token (Plex signs
        // through headers; upstream refused only that case).
        assert!(!can_share_stream(
            "http://192.168.1.20:32400/library/parts/5/123/file.mkv?X-Plex-Session-Identifier=abc",
            true
        ));
        assert!(!can_share_stream("https://cdn.example.com/movie.mkv", true));
        // The upstream guard still applies.
        assert!(!can_share_stream("http://127.0.0.1:11470/stream", false));
    }

    #[test]
    fn shared_stream_keeps_card_details_and_headers() {
        let item = stream().to_stream_item();
        assert_eq!(
            item.playable_direct_url(),
            Some("https://cdn.example.com/movie.mkv")
        );
        assert_eq!(item.label(), "TB HD");
        assert_eq!(item.description.as_deref(), Some("Movie 2017\n1.5 GB"));
        assert_eq!(item.addon_name, "Synthetic Addon");
        assert_eq!(item.addon_logo.as_deref(), Some("https://example.com/logo.png"));
        assert_eq!(item.behavior_hints.video_size, Some(1_500_000_000));
        assert_eq!(item.behavior_hints.filename.as_deref(), Some("movie.mkv"));
        assert_eq!(
            item.behavior_hints
                .proxy_headers
                .as_ref()
                .and_then(|headers| headers.request.as_ref()),
            Some(&BTreeMap::from([(
                "Referer".into(),
                "https://example.com".into()
            )]))
        );
        assert_eq!(item.badges.first().map(|badge| badge.name.as_str()), Some("HDR"));
        assert!(!item.is_torrent());
    }

    #[test]
    fn guests_get_the_host_clear_keys() {
        let keys = "00112233445566778899aabbccddeeff:ffeeddccbbaa99887766554433221100";
        let shared = PartyStream {
            clear_keys: Some(keys.into()),
            ..stream()
        };
        let payload = serde_json::to_value(&shared).unwrap();
        assert!(payload.get("clear_keys").is_some());
        let decoded: PartyStream = serde_json::from_value(payload).unwrap();
        assert_eq!(
            decoded.to_stream_item().behavior_hints.clear_keys.as_deref(),
            Some(keys)
        );
    }

    #[test]
    fn shared_stream_survives_the_wire() {
        let shared = stream();
        let encoded = serde_json::to_string(&shared).unwrap();
        let decoded: PartyStream = serde_json::from_str(&encoded).unwrap();
        assert_eq!(shared, decoded);
    }

    #[test]
    fn clear_key_normalization_accepts_hex_base64_and_drops_invalid_pairs() {
        let expected = "00112233445566778899aabbccddeeff:ffeeddccbbaa99887766554433221100";
        assert_eq!(normalize_stream_clear_keys(expected).as_deref(), Some(expected));
        let base64 = "ABEiM0RVZneImaq7zN3u_w";
        assert_eq!(
            normalize_stream_clear_keys(&format!("{base64}:{base64}")).as_deref(),
            Some("00112233445566778899aabbccddeeff:00112233445566778899aabbccddeeff")
        );
        assert_eq!(normalize_stream_clear_keys("bad:bad"), None);
    }
}
