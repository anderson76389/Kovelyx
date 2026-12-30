//! The playback error text for a failed libmpv load: `MpvErrorLog.kt`,
//! `PlaybackErrorExplanations.kt` and `NativePlayerErrors.kt` (desktop).

use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};

const MPV_ERROR_LOG_LINES: usize = 6;
const MPV_LOG_LEVEL_ERROR: i32 = 20;
const MPV_LOG_LEVEL_WARN: i32 = 30;
const MPV_LOG_LEVEL_INFO: i32 = 40;

fn ci(pattern: &str) -> Regex {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .build()
        .expect("mpv error regex")
}

static HTTP_ERROR: LazyLock<Regex> = LazyLock::new(|| ci(r"HTTP error (\d{3})(?:\s+(.+))?"));
static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https?://\S+").unwrap());
static DEPRECATION: LazyLock<Regex> = LazyLock::new(|| ci("was replaced with|is deprecated"));
static FFMPEG_ADDR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*@\s*0x[0-9a-fA-F]+").unwrap());
static PREFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[[^\]]+]\s*").unwrap());
static DIAGNOSTIC: LazyLock<Regex> = LazyLock::new(|| {
    ci("codec|decoder|hwdec|mediacodec|hwaccel|profile|pix_fmt|pixel format|unsupported|not supported")
});
static INFO_CAUSE: LazyLock<Regex> = LazyLock::new(|| {
    ci("^VO:|^AO:|selected video codec|selected audio codec|using hardware decoding|falling back to software")
});
static OUTPUT_CAUSE: LazyLock<Regex> = LazyLock::new(|| {
    ci(concat!(
        "video chain|audio chain|swapchain|cannot convert|could not initialize|failed to initialize|failed \\(re\\)creating|hw format|no video|no sound|no audio|",
        "connection refused|timed out|timeout|handshake|invalid data|unknown format|recognize file format|protocol not found|i/o error|input/output error|",
        "decoding frame|certificate|moov atom|ebml|avformat_open_input|initcheck|name resolution|unreachable|permission denied|video conversion"
    ))
});

/// `MpvErrorLog`: the log lines behind a failed load.
#[derive(Debug, Default)]
pub struct MpvErrorLog {
    log_line: Option<String>,
}

impl MpvErrorLog {
    pub fn clear(&mut self) {
        self.log_line = None;
    }

    pub fn on_log(&mut self, prefix: &str, level: i32, text: &str) {
        let is_http = HTTP_ERROR.is_match(text);
        if level > MPV_LOG_LEVEL_INFO || DEPRECATION.is_match(text) {
            return;
        }
        let is_info = level > MPV_LOG_LEVEL_WARN;
        if is_info && !info_line_is_useful(text) {
            return;
        }
        if !is_info && level > MPV_LOG_LEVEL_ERROR && !is_http && !warn_line_is_useful(prefix, text) {
            return;
        }
        let body: String = URL.replace_all(text, "").trim().chars().take(300).collect();
        if body.is_empty() {
            return;
        }
        let line = if prefix.trim().is_empty() {
            body
        } else {
            format!("[{}] {body}", prefix.trim())
        };
        self.log_line = Some(remember_mpv_error_log(self.log_line.as_deref(), &line));
    }

    pub fn log_line(&self) -> Option<&str> {
        self.log_line.as_deref()
    }
}

/// `mpvHttpStatusCode`.
pub fn mpv_http_status_code(log_line: Option<&str>) -> Option<i32> {
    HTTP_ERROR
        .captures(log_line?)?
        .get(1)?
        .as_str()
        .parse()
        .ok()
        .filter(|code| (100..=599).contains(code))
}

fn contains_ci(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

/// `rememberMpvErrorLog`.
pub fn remember_mpv_error_log(current: Option<&str>, line: &str) -> String {
    let mut lines: Vec<String> = current
        .map(|current| {
            current
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let is_hook = contains_ci(line, "ytdl_hook");
    let has_player_http = lines
        .iter()
        .any(|it| HTTP_ERROR.is_match(it) && !contains_ci(it, "ytdl_hook"));
    if is_hook && has_player_http {
        return current.unwrap_or_default().to_owned();
    } else if HTTP_ERROR.is_match(line) {
        lines.retain(|it| !HTTP_ERROR.is_match(it));
        lines.insert(0, line.to_owned());
    } else if !lines.iter().any(|it| it.eq_ignore_ascii_case(line)) {
        lines.push(line.to_owned());
    }
    let http: Vec<&String> = lines.iter().filter(|it| HTTP_ERROR.is_match(it)).collect();
    let pinned: Vec<&String> = lines
        .iter()
        .filter(|it| log_text_is_cause(it) && !HTTP_ERROR.is_match(it))
        .take(MPV_ERROR_LOG_LINES)
        .collect();
    let other: Vec<&String> = lines
        .iter()
        .filter(|it| !HTTP_ERROR.is_match(it) && !log_text_is_cause(it) && !contains_ci(it, "ytdl_hook"))
        .collect();
    let hook: Vec<&String> = lines.iter().filter(|it| contains_ci(it, "ytdl_hook")).collect();
    let room = MPV_ERROR_LOG_LINES.saturating_sub(pinned.len());
    let detail: Vec<&String> = if !http.is_empty() || !pinned.is_empty() || !other.is_empty() {
        pinned
            .into_iter()
            .chain(other[other.len().saturating_sub(room)..].iter().copied())
            .collect()
    } else {
        hook[hook.len().saturating_sub(MPV_ERROR_LOG_LINES)..].to_vec()
    };
    http.into_iter()
        .chain(detail)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n")
}

/// `mpvErrorMessage`.
pub fn mpv_error_message(
    file_error: Option<&str>,
    log_line: Option<&str>,
    codec_context: Option<&str>,
    fallback: &str,
    http_explanation: &str,
    status_explanation: &str,
) -> String {
    let http_code = mpv_http_status_code(log_line);
    let detail = if http_code.is_none() {
        let joined = [log_line.filter(|line| !line.trim().is_empty()), codec_context]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n");
        (!joined.trim().is_empty()).then_some(joined)
    } else {
        log_line.map(str::to_owned)
    };
    mpv_direct_error_message(
        file_error,
        detail.as_deref(),
        fallback,
        if http_code.is_some() { http_explanation } else { "" },
        if http_code.is_none() {
            status_explanation
        } else {
            ""
        },
    )
}

fn dedup_ci(values: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.to_lowercase()))
        .collect()
}

/// `mpvDirectErrorMessage`.
pub fn mpv_direct_error_message(
    file_error: Option<&str>,
    log_line: Option<&str>,
    fallback: &str,
    http_explanation: &str,
    status_explanation: &str,
) -> String {
    let lines: Vec<&str> = log_line
        .map(|log| {
            log.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let http = lines.iter().find_map(|line| HTTP_ERROR.captures(line));
    let details: Vec<String> = lines.iter().filter_map(|line| display_detail(line)).collect();
    let file = file_error.map(str::trim).filter(|file| !file.is_empty());
    if let Some(http) = http {
        let code = &http[1];
        let reason = http.get(2).and_then(|reason| {
            let reason = URL.replace_all(reason.as_str(), "");
            let reason = reason.trim().trim_end_matches(['?', ':', '-']).to_owned();
            (!reason.is_empty() && !reason.contains("://")).then_some(reason)
        });
        let specific = dedup_ci(details.into_iter().filter(|it| !detail_is_generic(it)).collect());
        let mut out = String::new();
        let explanation = http_explanation.trim();
        if !explanation.is_empty() {
            out.push_str(explanation);
            out.push_str("\n\n");
        }
        out.push_str(&format!("HTTP {code}"));
        if let Some(reason) = reason {
            out.push(' ');
            out.push_str(&reason);
        }
        if let Some(file) = file {
            out.push_str(&format!(" [{file}]"));
        }
        for line in specific.iter().take(MPV_ERROR_LOG_LINES) {
            if let Some(file) = file
                && (contains_ci(line, file) || contains_ci(file, line))
            {
                continue;
            }
            out.push('\n');
            out.push_str(line);
        }
        return out;
    }
    let unique = dedup_ci(details);
    let specific: Vec<String> = unique
        .iter()
        .filter(|it| !detail_is_wrapper(it))
        .cloned()
        .collect();
    let chosen_source = if !specific.is_empty() {
        specific
    } else {
        let not_generic: Vec<String> = unique
            .iter()
            .filter(|it| !detail_is_generic(it))
            .cloned()
            .collect();
        if not_generic.is_empty() {
            unique
        } else {
            not_generic
        }
    };
    let mut chosen: Vec<String> = chosen_source.into_iter().take(MPV_ERROR_LOG_LINES).collect();
    if chosen.is_empty() {
        return prepend_status_explanation(status_explanation, file.unwrap_or(fallback), fallback);
    }
    if let Some(file) = file
        && !chosen
            .iter()
            .any(|it| it.eq_ignore_ascii_case(file) || contains_ci(it, file))
    {
        if file_error_heads_cause(file) {
            chosen.insert(0, file.to_owned());
        } else {
            chosen[0] = format!("{} [{file}]", chosen[0]);
        }
    }
    prepend_status_explanation(status_explanation, &chosen.join("\n"), fallback)
}

fn display_detail(line: &str) -> Option<String> {
    if HTTP_ERROR.is_match(line) || contains_ci(line, "ytdl_hook") {
        return None;
    }
    let stripped = URL.replace_all(line, "");
    let stripped = PREFIX.replace(&stripped, "");
    let stripped = FFMPEG_ADDR.replace_all(&stripped, "");
    let stripped = stripped
        .trim()
        .trim_end_matches(['?', ':', '-'])
        .trim()
        .to_owned();
    (!stripped.is_empty() && !stripped.contains("://")).then_some(stripped)
}

fn warn_line_is_useful(prefix: &str, text: &str) -> bool {
    !contains_ci(prefix, "ytdl_hook") && log_text_is_cause(text)
}

fn log_text_is_cause(text: &str) -> bool {
    DIAGNOSTIC.is_match(text) || OUTPUT_CAUSE.is_match(text) || info_line_is_useful(text)
}

fn info_line_is_useful(text: &str) -> bool {
    INFO_CAUSE.is_match(text.trim())
}

fn detail_is_generic(detail: &str) -> bool {
    detail.eq_ignore_ascii_case("Failed to open") || detail.eq_ignore_ascii_case("loading failed")
}

fn detail_is_wrapper(detail: &str) -> bool {
    detail_is_generic(detail)
        || [
            "Could not initialize video chain.",
            "Could not initialize video chain",
            "Video: no video",
            "Could not open/initialize audio device -> no sound.",
            "Could not open/initialize audio device -> no sound",
        ]
        .iter()
        .any(|wrapper| detail.eq_ignore_ascii_case(wrapper))
}

fn file_error_heads_cause(file_error: &str) -> bool {
    [
        "loading failed",
        "audio output initialization failed",
        "video output initialization failed",
        "unrecognized file format",
        "no audio or video data played",
        "not supported",
        "something happened",
    ]
    .iter()
    .any(|cause| file_error.eq_ignore_ascii_case(cause))
}

/// `MpvNonHttpExplanationKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NonHttpExplanationKind {
    InvalidContent,
    UnsupportedFormat,
    OpenFailed,
}

/// `mpvNonHttpExplanationKind`.
pub fn non_http_explanation_kind(file_error: Option<&str>, log_line: Option<&str>) -> NonHttpExplanationKind {
    let file = file_error
        .map(|file| file.trim().to_lowercase())
        .unwrap_or_default();
    let log = log_line.map(str::to_lowercase).unwrap_or_default();
    if file == "unrecognized file format"
        || file == "no audio or video data played"
        || log.contains("unrecognized file format")
    {
        return NonHttpExplanationKind::InvalidContent;
    }
    if file == "audio output initialization failed"
        || file == "video output initialization failed"
        || file == "not supported"
        || log.contains("codec")
        || log.contains("decoder")
        || log.contains("hwdec")
    {
        return NonHttpExplanationKind::UnsupportedFormat;
    }
    NonHttpExplanationKind::OpenFailed
}

/// `prependMpvStatusExplanation`.
pub fn prepend_status_explanation(status_explanation: &str, technical: &str, fallback: &str) -> String {
    let explanation = status_explanation.trim();
    let detail = technical.trim();
    if explanation.is_empty() {
        return detail.to_owned();
    }
    if detail.is_empty() || detail.eq_ignore_ascii_case(fallback) {
        return explanation.to_owned();
    }
    format!("{explanation}\n\n{detail}")
}

/// The localized texts of `PlaybackErrorExplanations` and `player_unable_to_play_stream`, by
/// i18n key. `Default` holds the English resources, used when a key is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackErrorTexts {
    pub unable_to_play: String,
    pub stream_expired: String,
    pub stream_removed: String,
    pub stream_rate_limited: String,
    pub stream_unavailable: String,
    pub stream_blocked: String,
    /// `player_error_source_invalid_content` (`[%1$s]` template).
    pub source_invalid_content: String,
    /// `player_error_unsupported_format` (`[%1$s]` template).
    pub unsupported_format: String,
}

impl PlaybackErrorTexts {
    /// The i18n keys, with the English resources.
    pub const KEYS: [(&'static str, &'static str); 8] = [
        ("player_unable_to_play_stream", "Unable to play this stream."),
        (
            "player_error_stream_expired",
            "The stream link has expired. Try a different source.",
        ),
        (
            "player_error_stream_removed",
            "The stream link has expired or been removed. Try a different source.",
        ),
        (
            "player_error_stream_rate_limited",
            "Too many requests to the stream source. Wait a moment and try again.",
        ),
        (
            "player_error_stream_unavailable",
            "The stream server is currently unavailable. Try a different source.",
        ),
        (
            "player_error_stream_blocked",
            "The stream source is blocked or restricted. Try a different source.",
        ),
        (
            "player_error_source_invalid_content",
            "Source error: The stream source returned invalid or unplayable content. The link may have expired or the server returned an error page instead of video.\n\nTry a different source. [%1$s]",
        ),
        (
            "player_error_unsupported_format",
            "This stream uses a format your device may not support. Try a different source. [%1$s]",
        ),
    ];

    /// The texts resolved by `lookup` (a missing or blank key keeps its English resource).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let text = |index: usize| {
            let (key, english) = Self::KEYS[index];
            lookup(key)
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| english.to_owned())
        };
        Self {
            unable_to_play: text(0),
            stream_expired: text(1),
            stream_removed: text(2),
            stream_rate_limited: text(3),
            stream_unavailable: text(4),
            stream_blocked: text(5),
            source_invalid_content: text(6),
            unsupported_format: text(7),
        }
    }
}

impl Default for PlaybackErrorTexts {
    fn default() -> Self {
        Self::from_lookup(|_| None)
    }
}

/// `httpStatusExplanationText`: the plain-language reason for an HTTP status, or empty.
pub fn http_status_explanation(code: i32, texts: &PlaybackErrorTexts) -> String {
    match code {
        401 | 410 => texts.stream_expired.clone(),
        404 => texts.stream_removed.clone(),
        429 => texts.stream_rate_limited.clone(),
        500..=599 => texts.stream_unavailable.clone(),
        400..=499 => texts.stream_blocked.clone(),
        _ => String::new(),
    }
}

/// `mpvNonHttpExplanationText`: `getString(…, "")`, then `trim().removeSuffix("[]").trim()`.
pub fn non_http_explanation_text(
    file_error: Option<&str>,
    log_line: Option<&str>,
    texts: &PlaybackErrorTexts,
) -> String {
    let raw = match non_http_explanation_kind(file_error, log_line) {
        NonHttpExplanationKind::InvalidContent => texts.source_invalid_content.replace("%1$s", ""),
        NonHttpExplanationKind::UnsupportedFormat => texts.unsupported_format.replace("%1$s", ""),
        NonHttpExplanationKind::OpenFailed => texts.stream_unavailable.clone(),
    };
    let trimmed = raw.trim();
    trimmed.strip_suffix("[]").unwrap_or(trimmed).trim().to_owned()
}

/// `mpvErrorText`.
pub fn mpv_error_text(code: i32) -> String {
    match code {
        -13 => "loading failed".into(),
        -14 => "audio output initialization failed".into(),
        -15 => "video output initialization failed".into(),
        -16 => "no audio or video data played".into(),
        -17 => "unrecognized file format".into(),
        -18 => "not supported".into(),
        -19 => "operation not implemented".into(),
        -20 => "something happened".into(),
        _ => format!("mpv error {code}"),
    }
}

/// `mpvEndFileErrorMessage`, with the localized texts of the session.
pub fn mpv_end_file_error_message(
    error_code: i32,
    log_line: Option<&str>,
    texts: &PlaybackErrorTexts,
) -> String {
    let file_error = mpv_error_text(error_code);
    let http_code = mpv_http_status_code(log_line);
    mpv_error_message(
        Some(&file_error),
        log_line,
        None,
        &texts.unable_to_play,
        &http_code
            .map(|code| http_status_explanation(code, texts))
            .unwrap_or_default(),
        &if http_code.is_none() {
            non_http_explanation_text(Some(&file_error), log_line, texts)
        } else {
            String::new()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_loading_failed_for_error_thirteen() {
        assert_eq!(mpv_error_text(-13), "loading failed");
        assert_eq!(mpv_error_text(-99), "mpv error -99");
    }

    #[test]
    fn end_file_error_shows_http_status_from_mpv_log() {
        let mut log = MpvErrorLog::default();
        log.on_log("ffmpeg", 20, "https: HTTP error 403 Forbidden\n");
        log.on_log(
            "stream",
            20,
            "Failed to open https://cdn.example.com/video.m3u8.\n",
        );
        let message = mpv_end_file_error_message(-13, log.log_line(), &PlaybackErrorTexts::default());
        assert_eq!(mpv_http_status_code(log.log_line()), Some(403));
        assert!(message.contains("HTTP 403 Forbidden"), "{message}");
        assert!(!message.contains("cdn.example.com"), "{message}");
    }

    #[test]
    fn end_file_error_ignores_deprecation_warning_and_ytdl_http_line() {
        let mut log = MpvErrorLog::default();
        log.on_log(
            "cplayer",
            30,
            "Warning: option --vd-lavc-software-fallback was replaced with --hwdec-software-fallback and might be removed in the future.\n",
        );
        log.on_log("ffmpeg", 30, "https: HTTP error 502 Bad Gateway\n");
        log.on_log(
            "stream",
            20,
            "Failed to open https://direct.example/direct/abc.\n",
        );
        log.on_log(
            "ytdl_hook",
            20,
            "ERROR: [generic] Unable to download webpage: HTTP Error 502: Bad Gateway (caused by <HTTPError 502: Bad Gateway>)\n",
        );
        log.on_log("ytdl_hook", 20, "youtube-dl failed: unexpected error occurred\n");
        let message = mpv_end_file_error_message(-13, log.log_line(), &PlaybackErrorTexts::default());
        assert!(
            message.contains("HTTP 502 Bad Gateway [loading failed]"),
            "{message}"
        );
        assert!(!message.contains("software-fallback"), "{message}");
        assert!(!message.to_lowercase().contains("ytdl"), "{message}");
    }

    #[test]
    fn non_http_failures_get_a_plain_reason() {
        let message = mpv_end_file_error_message(-17, None, &PlaybackErrorTexts::default());
        assert!(message.starts_with("Source error:"), "{message}");
        assert!(message.ends_with("unrecognized file format"), "{message}");
    }

    #[test]
    fn explanations_use_the_localized_texts() {
        let texts = PlaybackErrorTexts::from_lookup(|key| match key {
            "player_unable_to_play_stream" => Some("Não é possível reproduzir esta fonte.".into()),
            "player_error_stream_blocked" => Some("A fonte está bloqueada.".into()),
            "player_error_unsupported_format" => Some("Formato não suportado. [%1$s]".into()),
            "player_error_stream_expired" => Some("  ".into()),
            _ => None,
        });
        assert_eq!(http_status_explanation(403, &texts), "A fonte está bloqueada.");
        assert_eq!(
            http_status_explanation(410, &texts),
            "The stream link has expired. Try a different source."
        );
        assert_eq!(http_status_explanation(302, &texts), "");
        assert_eq!(
            non_http_explanation_text(Some("not supported"), None, &texts),
            "Formato não suportado."
        );
        let mut log = MpvErrorLog::default();
        log.on_log("ffmpeg", 20, "https: HTTP error 403 Forbidden\n");
        let message = mpv_end_file_error_message(-13, log.log_line(), &texts);
        assert!(message.starts_with("A fonte está bloqueada."), "{message}");
        assert_eq!(texts.unable_to_play, "Não é possível reproduzir esta fonte.");
    }

    #[test]
    fn english_texts_match_the_previous_literals() {
        let texts = PlaybackErrorTexts::default();
        assert_eq!(
            non_http_explanation_text(Some("unrecognized file format"), None, &texts),
            "Source error: The stream source returned invalid or unplayable content. The link may have expired or the server returned an error page instead of video.\n\nTry a different source."
        );
        assert_eq!(
            non_http_explanation_text(Some("not supported"), None, &texts),
            "This stream uses a format your device may not support. Try a different source."
        );
        assert_eq!(
            non_http_explanation_text(Some("loading failed"), None, &texts),
            "The stream server is currently unavailable. Try a different source."
        );
    }
}
