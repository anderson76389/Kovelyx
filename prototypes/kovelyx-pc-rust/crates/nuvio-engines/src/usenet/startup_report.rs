//! Port of `UsenetStartupReport.kt`: the last Usenet startup, read from the report the engine
//! sidecar keeps. What the diagnostics page shows, as NuvioTV's startup cards compute it.
//! Durations are milliseconds; `None` means not measured or not applicable. Overlapping stages
//! are not summed.

use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Prefetch {
    SkippedFewConnections,
    HeadAndTailReady,
    Partial,
    Off,
    NotApplicable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NzbLookup {
    Hit,
    Disabled,
    Miss,
    Expired,
    Invalid,
    DiskError,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NzbWrite {
    Saved,
    Oversized,
    Cancelled,
    Invalid,
    DiskError,
    Busy,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsenetStartupReport {
    pub recorded_at_ms: Option<i64>,
    pub fast_mkv_startup: bool,
    pub fast_nzb_fetch: bool,
    /// From the engine lock to the first frame on screen.
    pub total_ms: Option<f64>,
    pub engine_boot_ms: Option<f64>,
    pub engine_reused: bool,
    pub session_ms: Option<f64>,
    pub handoff_ms: Option<f64>,
    pub player_ms: Option<f64>,
    pub decoder_setup_ms: Option<f64>,
    pub prefetch: Prefetch,
    pub nzb_load_ms: Option<f64>,
    pub selection_ms: Option<f64>,
    pub archive_discovery_ms: Option<f64>,
    pub longest_request_wait_ms: Option<f64>,
    pub head_ready_ms: Option<f64>,
    pub tail_ready_ms: Option<f64>,
    pub first_media_bytes_ms: Option<f64>,
    pub provider_setup_ms: Option<f64>,
    pub first_nntp_metadata_ms: Option<f64>,
    pub nzb_cache_lookup_ms: Option<f64>,
    pub nzb_headers_ms: Option<f64>,
    pub nzb_body_read_ms: Option<f64>,
    pub nzb_parse_ms: Option<f64>,
    pub nzb_index_ms: Option<f64>,
    pub nzb_cache_io_ms: Option<f64>,
    pub nzb_cache_bind_ms: Option<f64>,
    pub nzb_lookup: Option<NzbLookup>,
    pub nzb_write: Option<NzbWrite>,
    /// Shown when the NZB came from the cache or was saved to it.
    pub nzb_bytes: Option<i64>,
    pub article_cache_hits: Option<i64>,
    pub shared_downloads: Option<i64>,
    pub article_downloads: Option<i64>,
    pub cancelled_downloads: Option<i64>,
    pub article_buffer_bytes: Option<f64>,
}

type Object = Map<String, Value>;

static EMPTY: std::sync::LazyLock<Object> = std::sync::LazyLock::new(Object::new);

fn obj<'a>(object: &'a Object, key: &str) -> &'a Object {
    object.get(key).and_then(Value::as_object).unwrap_or(&EMPTY)
}

fn number(object: &Object, key: &str) -> Option<f64> {
    match object.get(key)? {
        Value::Number(value) => value.as_f64().filter(|it| it.is_finite()),
        // `doubleOrNull` of a JSON primitive also reads a quoted number.
        Value::String(text) => text.trim().parse::<f64>().ok().filter(|it| it.is_finite()),
        _ => None,
    }
}

fn long(object: &Object, key: &str) -> Option<i64> {
    match object.get(key)? {
        Value::Number(value) => value
            .as_i64()
            .or_else(|| value.as_f64().filter(|it| it.is_finite()).map(|it| it as i64)),
        Value::String(text) => text.trim().parse::<i64>().ok().or_else(|| {
            text.trim()
                .parse::<f64>()
                .ok()
                .filter(|it| it.is_finite())
                .map(|it| it as i64)
        }),
        _ => None,
    }
}

fn boolean(object: &Object, key: &str) -> Option<bool> {
    match object.get(key)? {
        Value::Bool(value) => Some(*value),
        Value::String(text) => match text.as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn text<'a>(object: &'a Object, key: &str) -> Option<&'a str> {
    match object.get(key)? {
        Value::String(text) => Some(text),
        _ => None,
    }
}

/// `end − start`, or `end` alone without a start; `None` when a mark is missing or the span is
/// negative.
fn span(object: &Object, end: &str, start: Option<&str>) -> Option<f64> {
    let end_ms = number(object, end)?;
    let start_ms = match start {
        None => 0.0,
        Some(key) => number(object, key)?,
    };
    Some(end_ms - start_ms).filter(|it| *it >= 0.0)
}

fn non_negative(value: Option<f64>) -> Option<f64> {
    value.filter(|it| *it >= 0.0)
}

impl UsenetStartupReport {
    /// `None` for an empty or unreadable report.
    pub fn parse(report: &str) -> Option<Self> {
        if report.trim().is_empty() {
            return None;
        }
        let root = match serde_json::from_str::<Value>(report).ok()? {
            Value::Object(root) => root,
            _ => return None,
        };
        let marks = obj(&root, "marksMs");
        let engine = obj(&root, "engine");
        let engine_marks = obj(engine, "marksMs");
        let durations = obj(engine, "durationsMs");
        let fast = boolean(&root, "fastMkvStartup").unwrap_or(false);
        let nzb = engine.get("nzbCache").and_then(Value::as_object);
        let lookup = match nzb.and_then(|it| text(it, "lookup")) {
            Some("hit") => Some(NzbLookup::Hit),
            Some("disabled") => Some(NzbLookup::Disabled),
            Some("miss") => Some(match nzb.and_then(|it| text(it, "reason")) {
                Some("expired") => NzbLookup::Expired,
                Some("invalid") => NzbLookup::Invalid,
                Some("disk_error") => NzbLookup::DiskError,
                _ => NzbLookup::Miss,
            }),
            _ => None,
        };
        let write = match nzb.and_then(|it| text(it, "write")) {
            Some("saved") => Some(NzbWrite::Saved),
            Some("oversized") => Some(NzbWrite::Oversized),
            Some("cancelled") => Some(NzbWrite::Cancelled),
            Some("invalid") => Some(NzbWrite::Invalid),
            Some("disk_error") => Some(NzbWrite::DiskError),
            Some("busy") => Some(NzbWrite::Busy),
            _ => None,
        };
        let longest_request_wait_ms = engine
            .get("ranges")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|element| {
                let range = element.as_object()?;
                let first = number(range, "firstByteMs").filter(|it| *it >= 0.0)?;
                Some(first - number(range, "startMs")?)
            })
            .fold(None, |longest: Option<f64>, wait| {
                Some(longest.map_or(wait, |it| it.max(wait)))
            });
        let store = obj(engine, "store");
        let has = |object: &Object, key: &str| object.contains_key(key);
        Some(Self {
            recorded_at_ms: long(&root, "recordedAtMs").filter(|it| *it > 0),
            fast_mkv_startup: fast,
            fast_nzb_fetch: boolean(&root, "fastNzbFetch").unwrap_or(true),
            total_ms: span(marks, "first_frame", None),
            engine_boot_ms: span(marks, "engine_ready", Some("resolve_lock_acquired")),
            engine_reused: has(marks, "sidecar_reused") || has(marks, "prepared_session_reused"),
            session_ms: span(marks, "session_response", Some("session_request")),
            handoff_ms: span(marks, "prepare", Some("resolved")),
            player_ms: span(marks, "first_frame", Some("prepare")),
            decoder_setup_ms: span(marks, "decoder_init_duration", None),
            prefetch: if has(engine_marks, "warmup_skipped_connection_limit") {
                Prefetch::SkippedFewConnections
            } else if has(engine_marks, "head_article_ready") && has(engine_marks, "tail_article_ready") {
                Prefetch::HeadAndTailReady
            } else if has(engine_marks, "warmup_started") {
                Prefetch::Partial
            } else if !fast {
                Prefetch::Off
            } else {
                Prefetch::NotApplicable
            },
            nzb_load_ms: span(engine_marks, "nzb_loaded", Some("pool_created")),
            selection_ms: span(engine_marks, "content_selected", Some("nzb_loaded")),
            archive_discovery_ms: non_negative(number(engine, "archiveDiscoveryMs")),
            longest_request_wait_ms,
            head_ready_ms: span(engine_marks, "head_article_ready", Some("warmup_started")),
            tail_ready_ms: span(engine_marks, "tail_article_ready", Some("warmup_started")),
            first_media_bytes_ms: span(engine_marks, "first_media_bytes", None),
            provider_setup_ms: span(engine_marks, "pool_created", Some("provider_setup_started")),
            first_nntp_metadata_ms: span(engine_marks, "first_nntp_metadata", Some("first_nntp_request")),
            nzb_cache_lookup_ms: span(
                engine_marks,
                "nzb_cache_lookup_finished",
                Some("nzb_cache_lookup_started"),
            ),
            nzb_headers_ms: span(engine_marks, "nzb_response_headers", Some("nzb_fetch_started")),
            nzb_body_read_ms: non_negative(number(durations, "nzb_body_read")),
            nzb_parse_ms: non_negative(number(durations, "nzb_parse_work")),
            nzb_index_ms: span(engine_marks, "nzb_index_finished", Some("nzb_index_started")),
            nzb_cache_io_ms: non_negative(number(durations, "nzb_cache_io")),
            nzb_cache_bind_ms: span(engine_marks, "nzb_cache_bound", Some("nzb_index_finished")),
            nzb_lookup: lookup,
            nzb_write: write,
            nzb_bytes: nzb
                .filter(|_| lookup == Some(NzbLookup::Hit) || write == Some(NzbWrite::Saved))
                .and_then(|it| long(it, "bytes")),
            article_cache_hits: long(store, "cacheHits"),
            shared_downloads: long(store, "sharedJoins"),
            article_downloads: long(store, "downloads"),
            cancelled_downloads: long(store, "cancellations"),
            article_buffer_bytes: number(engine, "articleSlabsBytes"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_or_unreadable_report_has_nothing_to_show() {
        assert_eq!(UsenetStartupReport::parse(""), None);
        assert_eq!(UsenetStartupReport::parse("  "), None);
        assert_eq!(UsenetStartupReport::parse("{"), None);
        assert_eq!(UsenetStartupReport::parse("[1]"), None);
    }

    #[test]
    fn stages_come_from_the_marks_and_overlaps_are_not_summed() {
        let report = UsenetStartupReport::parse(
            r#"{
              "recordedAtMs": 1700000000000,
              "fastMkvStartup": true,
              "marksMs": {"resolve_lock_acquired": 5, "engine_ready": 125.4, "session_request": 130,
                          "session_response": 900, "resolved": 910, "prepare": 950, "first_frame": 2400,
                          "decoder_init_duration": 42, "sidecar_reused": 0},
              "engine": {
                "marksMs": {"provider_setup_started": 0, "pool_created": 15, "nzb_loaded": 300,
                            "content_selected": 340, "warmup_started": 350, "head_article_ready": 420,
                            "tail_article_ready": 460, "first_media_bytes": 500,
                            "nzb_index_started": 200, "nzb_index_finished": 260, "nzb_cache_bound": 250},
                "durationsMs": {"nzb_body_read": 80, "nzb_parse_work": -1},
                "ranges": [{"startMs": 10, "firstByteMs": 70}, {"startMs": 20, "firstByteMs": 150},
                           {"startMs": 30, "firstByteMs": -1}, {"firstByteMs": 900}],
                "nzbCache": {"lookup": "miss", "reason": "expired", "write": "saved", "bytes": 2097152},
                "store": {"cacheHits": 3, "sharedJoins": 1.0, "downloads": "12", "cancellations": 0},
                "articleSlabsBytes": 5242880
              }
            }"#,
        )
        .unwrap();
        assert_eq!(report.recorded_at_ms, Some(1_700_000_000_000));
        assert!(report.fast_mkv_startup);
        assert!(report.fast_nzb_fetch);
        assert_eq!(report.total_ms, Some(2400.0));
        assert_eq!(report.engine_boot_ms, Some(120.4));
        assert!(report.engine_reused);
        assert_eq!(report.session_ms, Some(770.0));
        assert_eq!(report.handoff_ms, Some(40.0));
        assert_eq!(report.player_ms, Some(1450.0));
        assert_eq!(report.decoder_setup_ms, Some(42.0));
        assert_eq!(report.prefetch, Prefetch::HeadAndTailReady);
        assert_eq!(report.nzb_load_ms, Some(285.0));
        assert_eq!(report.selection_ms, Some(40.0));
        assert_eq!(report.longest_request_wait_ms, Some(130.0));
        assert_eq!(report.head_ready_ms, Some(70.0));
        assert_eq!(report.tail_ready_ms, Some(110.0));
        assert_eq!(report.first_media_bytes_ms, Some(500.0));
        assert_eq!(report.provider_setup_ms, Some(15.0));
        assert_eq!(report.nzb_index_ms, Some(60.0));
        // A negative span or duration is not measured.
        assert_eq!(report.nzb_cache_bind_ms, None);
        assert_eq!(report.nzb_parse_ms, None);
        assert_eq!(report.nzb_body_read_ms, Some(80.0));
        assert_eq!(report.nzb_lookup, Some(NzbLookup::Expired));
        assert_eq!(report.nzb_write, Some(NzbWrite::Saved));
        assert_eq!(report.nzb_bytes, Some(2_097_152));
        assert_eq!(report.article_cache_hits, Some(3));
        assert_eq!(report.shared_downloads, Some(1));
        assert_eq!(report.article_downloads, Some(12));
        assert_eq!(report.cancelled_downloads, Some(0));
        assert_eq!(report.article_buffer_bytes, Some(5_242_880.0));
    }

    #[test]
    fn prefetch_and_cache_states_follow_the_engine_marks() {
        let parse = |json: &str| UsenetStartupReport::parse(json).unwrap();
        assert_eq!(parse("{}").prefetch, Prefetch::Off);
        assert_eq!(
            parse(r#"{"fastMkvStartup": true}"#).prefetch,
            Prefetch::NotApplicable
        );
        assert_eq!(
            parse(r#"{"engine": {"marksMs": {"warmup_skipped_connection_limit": 1, "warmup_started": 2}}}"#)
                .prefetch,
            Prefetch::SkippedFewConnections
        );
        assert_eq!(
            parse(r#"{"engine": {"marksMs": {"warmup_started": 2}}}"#).prefetch,
            Prefetch::Partial
        );
        let hit = parse(r#"{"engine": {"nzbCache": {"lookup": "hit", "bytes": 10}}}"#);
        assert_eq!(hit.nzb_lookup, Some(NzbLookup::Hit));
        assert_eq!(hit.nzb_write, None);
        assert_eq!(hit.nzb_bytes, Some(10));
        let miss = parse(r#"{"engine": {"nzbCache": {"lookup": "miss", "write": "busy", "bytes": 10}}}"#);
        assert_eq!(miss.nzb_lookup, Some(NzbLookup::Miss));
        assert_eq!(miss.nzb_write, Some(NzbWrite::Busy));
        assert_eq!(miss.nzb_bytes, None);
        let none = parse(r#"{"recordedAtMs": 0, "fastNzbFetch": false}"#);
        assert_eq!(none.recorded_at_ms, None);
        assert!(!none.fast_nzb_fetch);
        assert!(!none.engine_reused);
        assert_eq!(none.longest_request_wait_ms, None);
    }
}
