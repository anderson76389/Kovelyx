//! Stream parser, ported 1:1 from `StreamParser.kt`.

use std::collections::BTreeMap;

use nuvio_core::streams::{
    StreamBehaviorHints, StreamClientResolve, StreamClientResolveParsed, StreamClientResolveRaw,
    StreamClientResolveStream, StreamItem, StreamProxyHeaders, StreamSubtitle,
    normalize_stream_clear_keys_value, normalize_stream_type,
};
use serde_json::{Map, Value};

use crate::AddonError;
use crate::json::{array, boolean, int, long, string, string_list};

/// `StreamParser.parse`: `{ "streams": [...] }` to the playable streams of one addon.
pub fn parse_streams(
    payload: &str,
    addon_name: &str,
    addon_id: &str,
    addon_logo: Option<&str>,
) -> Result<Vec<StreamItem>, AddonError> {
    let value: serde_json::Value =
        serde_json::from_str(payload).map_err(|error| AddonError::Json(error.to_string()))?;
    let root = value
        .as_object()
        .ok_or_else(|| AddonError::Streams("Expected a JSON object".into()))?;
    Ok(array(root, "streams")
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|stream| parse_stream(stream, addon_name, addon_id, addon_logo))
        .collect())
}

/// One entry of `streams`, also used for the streams embedded in a meta video.
pub(crate) fn parse_stream(
    stream: &Map<String, Value>,
    addon_name: &str,
    addon_id: &str,
    addon_logo: Option<&str>,
) -> Option<StreamItem> {
    let url = string(stream, "url");
    let info_hash = string(stream, "infoHash");
    let external_url = string(stream, "externalUrl");
    let yt_id = crate::json::text(stream, "ytId");
    let client_resolve = stream
        .get("clientResolve")
        .and_then(Value::as_object)
        .map(client_resolve);
    let nzb_url = crate::json::text(stream, "nzbUrl");
    // A stream must point somewhere.
    if url.is_none()
        && info_hash.is_none()
        && external_url.is_none()
        && yt_id.is_none()
        && client_resolve.is_none()
        && nzb_url.is_none()
    {
        return None;
    }
    let hints = stream.get("behaviorHints").and_then(Value::as_object);
    let proxy_headers = hints
        .and_then(|hints| hints.get("proxyHeaders"))
        .and_then(Value::as_object)
        .map(proxy_headers);
    let title = string(stream, "title");
    Some(StreamItem {
        name: string(stream, "name"),
        description: string(stream, "description").or_else(|| title.clone()),
        title,
        url,
        info_hash,
        file_idx: int(stream, "fileIdx"),
        external_url,
        yt_id,
        sources: string_list(stream, "sources"),
        source_name: None,
        addon_name: addon_name.to_string(),
        addon_id: addon_id.to_string(),
        addon_logo: addon_logo.map(str::to_string),
        stream_type: normalize_stream_type(string(stream, "type").as_deref()),
        behavior_hints: StreamBehaviorHints {
            binge_group: hints.and_then(|hints| string(hints, "bingeGroup")),
            not_web_ready: hints
                .and_then(|hints| boolean(hints, "notWebReady"))
                .unwrap_or(false)
                || proxy_headers.is_some(),
            video_hash: hints.and_then(|hints| string(hints, "videoHash")),
            video_size: hints.and_then(|hints| long(hints, "videoSize")),
            filename: hints.and_then(|hints| string(hints, "filename")),
            proxy_headers,
            clear_keys: normalize_stream_clear_keys_value(hints.and_then(|hints| hints.get("clearKeys"))),
        },
        external_subtitles: subtitles(stream),
        badges: Vec::new(),
        nzb_url,
        nzb_servers: string_list(stream, "servers"),
        file_must_include: string(stream, "fileMustInclude"),
        published_at: None,
        usenet_season: None,
        usenet_episode: None,
        client_resolve,
        debrid_cache_status: None,
        debrid_resolved: false,
        server_target: None,
    })
}

fn object<'a>(map: &'a Map<String, Value>, name: &str) -> Option<&'a Map<String, Value>> {
    map.get(name).and_then(Value::as_object)
}

/// `intList`: `jsonPrimitive.intOrNull` entries.
fn int_list(map: &Map<String, Value>, name: &str) -> Vec<i32> {
    array(map, name)
        .iter()
        .filter_map(|value| value.as_i64().and_then(|value| i32::try_from(value).ok()))
        .collect()
}

/// `toClientResolve`.
fn client_resolve(map: &Map<String, Value>) -> StreamClientResolve {
    StreamClientResolve {
        kind: string(map, "type"),
        info_hash: string(map, "infoHash"),
        file_idx: int(map, "fileIdx"),
        magnet_uri: string(map, "magnetUri"),
        sources: string_list(map, "sources"),
        torrent_name: string(map, "torrentName"),
        filename: string(map, "filename"),
        media_type: string(map, "mediaType"),
        media_id: string(map, "mediaId"),
        media_only_id: string(map, "mediaOnlyId"),
        title: string(map, "title"),
        season: int(map, "season"),
        episode: int(map, "episode"),
        service: string(map, "service"),
        service_index: int(map, "serviceIndex"),
        service_extension: string(map, "serviceExtension"),
        is_cached: boolean(map, "isCached"),
        stream: object(map, "stream").map(|stream| StreamClientResolveStream {
            raw: object(stream, "raw").map(client_resolve_raw),
        }),
    }
}

/// `toClientResolveRaw`.
fn client_resolve_raw(map: &Map<String, Value>) -> StreamClientResolveRaw {
    StreamClientResolveRaw {
        torrent_name: string(map, "torrentName"),
        filename: string(map, "filename"),
        size: long(map, "size"),
        folder_size: long(map, "folderSize"),
        tracker: string(map, "tracker"),
        indexer: string(map, "indexer"),
        network: string(map, "network"),
        parsed: object(map, "parsed").map(client_resolve_parsed),
    }
}

/// `toClientResolveParsed`.
fn client_resolve_parsed(map: &Map<String, Value>) -> StreamClientResolveParsed {
    StreamClientResolveParsed {
        raw_title: string(map, "raw_title"),
        parsed_title: string(map, "parsed_title"),
        year: int(map, "year"),
        resolution: string(map, "resolution"),
        seasons: int_list(map, "seasons"),
        episodes: int_list(map, "episodes"),
        quality: string(map, "quality"),
        hdr: string_list(map, "hdr"),
        codec: string(map, "codec"),
        audio: string_list(map, "audio"),
        channels: string_list(map, "channels"),
        languages: string_list(map, "languages"),
        group: string(map, "group"),
        network: string(map, "network"),
        edition: string(map, "edition"),
        duration: long(map, "duration"),
        bit_depth: string(map, "bit_depth"),
        extended: boolean(map, "extended"),
        theatrical: boolean(map, "theatrical"),
        remastered: boolean(map, "remastered"),
        unrated: boolean(map, "unrated"),
    }
}

fn proxy_headers(proxy: &Map<String, Value>) -> StreamProxyHeaders {
    StreamProxyHeaders {
        request: proxy.get("request").and_then(Value::as_object).map(string_map),
        response: proxy.get("response").and_then(Value::as_object).map(string_map),
    }
}

fn string_map(map: &Map<String, Value>) -> BTreeMap<String, String> {
    map.iter()
        .filter_map(|(key, value)| match value {
            Value::String(value) => Some((key.clone(), value.clone())),
            _ => None,
        })
        .collect()
}

fn subtitles(stream: &Map<String, Value>) -> Vec<StreamSubtitle> {
    array(stream, "subtitles")
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|subtitle| {
            let url = crate::json::text(subtitle, "url")?;
            Some(StreamSubtitle {
                url,
                language: crate::json::text(subtitle, "lang")
                    .or_else(|| crate::json::text(subtitle, "language"))
                    .unwrap_or_else(|| "und".to_string()),
                name: crate::json::text(subtitle, "label").or_else(|| crate::json::text(subtitle, "name")),
                headers: None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sources_hints_and_subtitles() {
        let payload = r#"{
            "streams": [
                {
                    "name": "1080p",
                    "title": "Release A",
                    "url": "https://cdn.invalid/a.mkv",
                    "behaviorHints": {
                        "bingeGroup": "g1",
                        "videoSize": 1500000000,
                        "filename": "a.mkv",
                        "proxyHeaders": {"request": {"Referer": "https://site.invalid/"}}
                    },
                    "subtitles": [
                        {"url": "https://s.invalid/pt.srt", "lang": "pt-PT", "label": "Portuguese"},
                        {"language": "en"}
                    ]
                },
                {"infoHash": "abc", "fileIdx": 2, "sources": ["tracker:https://t.invalid/announce"]},
                {"externalUrl": "https://site.invalid/watch", "ytId": "dQw4w9WgXcQ"},
                {"name": "nothing"}
            ]
        }"#;
        let streams = parse_streams(payload, "Example", "org.example", Some("logo.png")).unwrap();
        assert_eq!(streams.len(), 3);
        assert_eq!(streams[0].description.as_deref(), Some("Release A"));
        assert_eq!(streams[0].behavior_hints.binge_group.as_deref(), Some("g1"));
        assert_eq!(streams[0].behavior_hints.video_size, Some(1_500_000_000));
        // proxyHeaders alone marks the stream as not web ready.
        assert!(streams[0].behavior_hints.not_web_ready);
        assert_eq!(
            streams[0].request_headers(),
            vec![("Referer".to_string(), "https://site.invalid/".to_string())]
        );
        // A subtitle without a URL is dropped; `language` is accepted instead of `lang`.
        assert_eq!(streams[0].external_subtitles.len(), 1);
        assert_eq!(streams[0].external_subtitles[0].language, "pt-PT");
        assert_eq!(streams[0].addon_name, "Example");
        assert_eq!(streams[0].addon_logo.as_deref(), Some("logo.png"));
        assert!(streams[1].is_torrent());
        assert_eq!(streams[1].file_idx, Some(2));
        assert_eq!(streams[1].sources.len(), 1);
        assert_eq!(streams[2].external_open_url(), Some("https://site.invalid/watch"));
        assert_eq!(streams[2].yt_id.as_deref(), Some("dQw4w9WgXcQ"));
    }

    #[test]
    fn rejects_non_objects() {
        assert!(parse_streams("[]", "a", "b", None).is_err());
        assert!(parse_streams("{}", "a", "b", None).unwrap().is_empty());
        assert!(parse_streams("{", "a", "b", None).is_err());
    }

    #[test]
    fn parses_clear_keys_object_array_and_string_shapes() {
        let kid = "00112233445566778899aabbccddeeff";
        let key = "ffeeddccbbaa99887766554433221100";
        let payload = format!(
            r#"{{
                "streams": [
                    {{"url": "https://cdn.invalid/1.mpd", "behaviorHints": {{"clearKeys": {{"{kid_upper}": "{key}"}}}}}},
                    {{"url": "https://cdn.invalid/2.mpd", "behaviorHints": {{"clearKeys": [
                        {{"kid": "ABEiM0RVZneImaq7zN3u_w", "k": "_-7dzLuqmYh3ZlVEMyIRAA"}},
                        {{"kid": "broken", "k": "{key}"}}
                    ]}}}},
                    {{"url": "https://cdn.invalid/3.mpd", "behaviorHints": {{"clearKeys": "00112233-4455-6677-8899-aabbccddeeff:/+7dzLuqmYh3ZlVEMyIRAA=="}}}},
                    {{"url": "https://cdn.invalid/4.mp4"}}
                ]
            }}"#,
            kid_upper = kid.to_uppercase()
        );
        let streams = parse_streams(&payload, "Example", "org.example", None).unwrap();
        let expected = format!("{kid}:{key}");
        assert_eq!(
            streams
                .iter()
                .map(|stream| stream.behavior_hints.clear_keys.clone())
                .collect::<Vec<_>>(),
            vec![
                Some(expected.clone()),
                Some(expected.clone()),
                Some(expected),
                None
            ]
        );
    }
}
