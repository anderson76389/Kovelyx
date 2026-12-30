mod activity;
mod cancel;
pub mod charset;
mod consistency;
mod fallback;
mod index_cache;
mod mkv;
mod mp4;
mod mp4_tables;
mod pipeline;
mod reference;
mod retime;
mod select;
mod source;
mod target;
mod text_retimer;

pub use cancel::CancelToken;
pub use fallback::{
    AppliedListener, AutoSyncMpvAudioFallback, AutoSyncSubtitleCandidate, AutoSyncSyncedRun,
    AutoSyncSyncedSubtitle, LIBMPV_AUTOSYNC_FILE_PREFIX, LogFn, MpvSpotAudioSyncFallback,
    MpvSpotAudioSyncHost, SettingsFn, SubtitleFetcher, SubtitleHeadersFn, create_desktop_audio_sync_fallback,
};
pub use index_cache::prefetch as prefetch_embedded_index;
pub use pipeline::{
    AnalysisOutcome, CandidateProvider, ResolvedTimeline, TimelineRequest, find_timeline_retime,
};
pub use target::{SubtitleSyncCue, parse_cues as parse_subtitle_cues, subtitle_file_extension};

/// `AutomaticSubtitleSync.MAX_SUBTITLE_RESPONSE_BYTES`.
const MAX_SUBTITLE_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const HTTP_429_RETRY_DELAY_MS: u64 = 900;
const SUBTITLE_DOWNLOAD_TIMEOUT_MS: u64 = 15_000;

/// `AutomaticSubtitleSync.downloadSubtitleBody` on the shared `nuvio_net::HttpClient`:
/// `AutoSyncSubtitleHttp.get` semantics (drop caller Accept-Encoding, merge Accept */* under
/// caller headers, read at most MAX_SUBTITLE_RESPONSE_BYTES + one-byte probe, decode with
/// charset detection, append RAW_TRUNCATION_SUFFIX) and `validatedSubtitleBody` order, with a
/// single 429 retry after 900 ms and a 15 s timeout over each request.
pub async fn download_subtitle_body(
    client: &nuvio_net::HttpClient,
    url: &str,
    headers: &[(String, String)],
    language_hint: Option<&str>,
) -> Result<String, String> {
    let request_headers: Vec<(String, String)> = std::iter::once(("Accept".to_string(), "*/*".to_string()))
        .chain(
            headers
                .iter()
                .filter(|(name, _)| !name.eq_ignore_ascii_case("Accept-Encoding"))
                .cloned(),
        )
        .collect();
    let mut response = request_subtitle_once(client, url, &request_headers).await?;
    if response.status == 429 {
        tokio::time::sleep(std::time::Duration::from_millis(HTTP_429_RETRY_DELAY_MS)).await;
        response = request_subtitle_once(client, url, &request_headers).await?;
    }
    let mut body = charset::decode(&response.bytes, language_hint);
    if response.truncated {
        body.push_str(nuvio_net::RAW_TRUNCATION_SUFFIX);
    }
    if !(200..=299).contains(&response.status) {
        return Err(format!("subtitle HTTP {}", response.status));
    }
    if body.ends_with(nuvio_net::RAW_TRUNCATION_SUFFIX) {
        return Err(format!(
            "subtitle response exceeded {MAX_SUBTITLE_RESPONSE_BYTES} bytes"
        ));
    }
    if body.trim().is_empty() {
        return Err("empty subtitle response".to_string());
    }
    Ok(body)
}

async fn request_subtitle_once(
    client: &nuvio_net::HttpClient,
    url: &str,
    headers: &[(String, String)],
) -> Result<nuvio_net::RawBytesResponse, String> {
    let timeout = std::time::Duration::from_millis(SUBTITLE_DOWNLOAD_TIMEOUT_MS);
    match tokio::time::timeout(
        timeout,
        client.request_raw_bytes("GET", url, headers, "", MAX_SUBTITLE_RESPONSE_BYTES, None),
    )
    .await
    {
        Ok(result) => result.map_err(|error| error.to_string()),
        Err(_) => Err(format!(
            "subtitle request timed out after {SUBTITLE_DOWNLOAD_TIMEOUT_MS}ms"
        )),
    }
}

type Span = (i64, i64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    InProgress,
    Synced,
    NotNeeded,
    NoFit,
    NoReference,
    Failed,
}

impl Status {
    pub fn fields(self) -> (&'static str, &'static str) {
        match self {
            Self::InProgress => ("in_progress", "In progress"),
            Self::Synced => ("synced", "Synced"),
            Self::NotNeeded => ("not_needed", "Not needed"),
            Self::NoFit => ("no_fit", "May not match"),
            Self::NoReference => ("no_reference", "No embedded subtitles"),
            Self::Failed => ("failed", "Failed"),
        }
    }
}

/// `AutoSyncPreferencesRepository` state with the `AutoSyncPreferencesDesktop` keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preferences {
    /// Auto Sync Subtitle (`preferredSubtitleAutoSyncOnStart`).
    pub enabled: bool,
    /// Thorough search (`aggressiveMode`); Quick when false.
    pub aggressive: bool,
    /// Keep the original timing up to this correction; 0 is Off.
    pub tolerance_ms: i32,
}

impl Preferences {
    pub const ENABLED_KEY: &str = "preferred_subtitle_auto_sync_on_start";
    pub const AGGRESSIVE_KEY: &str = "auto_sync_aggressive_mode";
    pub const TOLERANCE_KEY: &str = "auto_sync_tolerance_ms";
    pub const TOLERANCE_OPTIONS_MS: [i32; 6] = [0, 100, 200, 300, 400, 500];

    /// Stored values, falling back to the upstream defaults (on, Thorough, 300 ms).
    pub fn from_stored(enabled: Option<&str>, aggressive: Option<&str>, tolerance: Option<&str>) -> Self {
        let flag = |value: Option<&str>| {
            value
                .and_then(|it| it.trim().parse::<bool>().ok())
                .unwrap_or(true)
        };
        Self {
            enabled: flag(enabled),
            aggressive: flag(aggressive),
            tolerance_ms: tolerance
                .and_then(|it| it.trim().parse().ok())
                .filter(|it| Self::TOLERANCE_OPTIONS_MS.contains(it))
                .unwrap_or(300),
        }
    }
}

impl Default for Preferences {
    fn default() -> Self {
        Self::from_stored(None, None, None)
    }
}

/// Port of `AutoSyncCandidateScope`: which add-on subtitles a run may choose from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Startup: every same-language candidate, the selected one included.
    StartupSearch,
    /// A subtitle the user picked: only that one.
    SelectedOnly,
    /// A selection restored from an earlier episode: keep it if it fits, else search like
    /// [`Scope::StartupSearch`].
    SelectedThenSearch,
}

/// Aligns one add-on subtitle to the embedded subtitle timing of `source` (`SelectedOnly`).
#[allow(clippy::too_many_arguments)]
pub fn align_source(
    source: &str,
    headers: &[(String, String)],
    bytes: &[u8],
    preferences: Preferences,
    runtime: &tokio::runtime::Handle,
) -> (Status, Option<Vec<u8>>) {
    let tolerance_ms = preferences.tolerance_ms;
    let (status, output) = align_candidates(
        source,
        headers,
        &[bytes],
        0,
        Scope::SelectedOnly,
        preferences,
        None,
        runtime,
        || tolerance_ms,
    );
    (status, output.map(|it| it.1))
}

/// Runs AutoSync over `candidates` (same-language add-on subtitle bodies, empty when they
/// could not be downloaded) for the subtitle at `selected`. A rewritten subtitle comes back with
/// its candidate index, which differs from `selected` when another candidate fits instead.
#[derive(Debug)]
pub struct AlignOutcome {
    pub status: Status,
    pub replacement: Option<(usize, Vec<u8>)>,
    /// The selected/candidate subtitle resolved, but retiming or writing its copy failed;
    /// upstream marks FAILED without trying the audio fallback in this case.
    pub retime_failed: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn align_candidates(
    source: &str,
    headers: &[(String, String)],
    candidates: &[&[u8]],
    selected: usize,
    scope: Scope,
    preferences: Preferences,
    language_hint: Option<&str>,
    runtime: &tokio::runtime::Handle,
    tolerance_ms: impl FnOnce() -> i32,
) -> (Status, Option<(usize, Vec<u8>)>) {
    let outcome = align_candidates_outcome(
        source,
        headers,
        candidates,
        selected,
        scope,
        preferences,
        language_hint,
        runtime,
        tolerance_ms,
    );
    (outcome.status, outcome.replacement)
}

#[allow(clippy::too_many_arguments)]
pub fn align_candidates_outcome(
    source: &str,
    headers: &[(String, String)],
    candidates: &[&[u8]],
    selected: usize,
    scope: Scope,
    preferences: Preferences,
    language_hint: Option<&str>,
    runtime: &tokio::runtime::Handle,
    tolerance_ms: impl FnOnce() -> i32,
) -> AlignOutcome {
    // `AutoSyncSubtitleHttp.get`: bodies without a declared charset are detected from their bytes
    // (`SubtitleCharsetDetector.decode`) so legacy encodings are not read as empty.
    // `MAX_SUBTITLE_RESPONSE_BYTES`: a larger body is unavailable to AutoSync.
    let decoded: Vec<String> = candidates
        .iter()
        .map(|bytes| {
            if bytes.len() > MAX_SUBTITLE_RESPONSE_BYTES {
                String::new()
            } else {
                charset::decode(bytes, language_hint)
            }
        })
        .collect();
    let texts: Vec<&str> = decoded.iter().map(String::as_str).collect();
    align_candidate_texts(
        source,
        headers,
        &texts,
        selected,
        scope,
        preferences,
        runtime,
        tolerance_ms,
    )
}

/// [`align_candidates_outcome`] over bodies already decoded by [`download_subtitle_body`]
/// (`AutomaticSubtitleSync.downloadSubtitleBody`), so they are not decoded a second time.
#[allow(clippy::too_many_arguments)]
pub fn align_candidate_texts(
    source: &str,
    headers: &[(String, String)],
    candidates: &[&str],
    selected: usize,
    scope: Scope,
    preferences: Preferences,
    runtime: &tokio::runtime::Handle,
    tolerance_ms: impl FnOnce() -> i32,
) -> AlignOutcome {
    let (texts, timelines) = analyse(candidates);
    // `SUBTITLE_UNAVAILABLE`: `AutomaticSubtitleSync` reports a subtitle it cannot load or time
    // before looking at the embedded reference, so it is `Failed` even without a reference.
    if timelines.iter().all(Vec::is_empty) {
        return AlignOutcome {
            status: Status::Failed,
            replacement: None,
            retime_failed: false,
        };
    }
    // Any reference that cannot be loaded or indexed (`NO_USABLE_REFERENCE`) is reported as
    // `NoReference` upstream; only the selected subtitle being unavailable is `Failed`. The index
    // and its prepared references come from the caches (`EmbeddedSubtitleTimelineLoader.load`,
    // `prepareIndexedReferences`).
    let Some(timeline) = index_cache::load(source, headers, runtime) else {
        return AlignOutcome {
            status: Status::NoReference,
            replacement: None,
            retime_failed: false,
        };
    };
    let prepared = index_cache::prepared(&timeline);
    align_prepared(
        &texts,
        &timelines,
        selected,
        scope,
        &prepared,
        preferences,
        tolerance_ms,
    )
}

/// [`has_usable_subtitle`] over bodies already decoded by [`download_subtitle_body`].
pub fn has_usable_subtitle_text(candidates: &[&str]) -> bool {
    let (_, timelines) = analyse(candidates);
    timelines.iter().any(|timeline| !timeline.is_empty())
}

/// The subtitle of a `findTimelineRetime` result with its timeline applied
/// (`AutoSyncSubtitleTextRetimer.retime(body, timeline)`); `None` when its format cannot be
/// retimed.
pub fn retime_resolved(resolved: &ResolvedTimeline) -> Option<String> {
    let mapper = text_retimer::Mapper::new(
        &resolved.target,
        &resolved.timeline.cues,
        resolved.timeline.alignment_scale,
        resolved.timeline.alignment_intercept_ms,
    );
    text_retimer::retime(&target::clean(&resolved.subtitle_body), &mapper)
}

/// Extension of an AutoSync copy, from its content (`AutoSyncMpvCoordinator.kt:231-235`).
pub fn retimed_extension(text: &str) -> &'static str {
    if text.trim_start().starts_with("WEBVTT") {
        "vtt"
    } else if text.to_ascii_lowercase().contains("[events]") {
        "ass"
    } else {
        "srt"
    }
}

/// True when at least one candidate subtitle has a usable timed timeline (not unavailable).
pub fn has_usable_subtitle(candidates: &[&[u8]], language_hint: Option<&str>) -> bool {
    let decoded: Vec<String> = candidates
        .iter()
        .map(|bytes| {
            if bytes.len() > MAX_SUBTITLE_RESPONSE_BYTES {
                String::new()
            } else {
                charset::decode(bytes, language_hint)
            }
        })
        .collect();
    let texts: Vec<&str> = decoded.iter().map(String::as_str).collect();
    let (_, timelines) = analyse(&texts);
    timelines.iter().any(|timeline| !timeline.is_empty())
}

/// Cleaned candidate texts and their analysed timelines: ASS dialogue only, sorted, exact
/// duplicates removed. TTML is analysed for matching like upstream; only its retime fails.
fn analyse(candidates: &[&str]) -> (Vec<String>, Vec<Vec<Span>>) {
    let texts: Vec<String> = candidates.iter().map(|text| target::clean(text)).collect();
    let timelines: Vec<Vec<Span>> = texts.iter().map(|text| target::timeline(text)).collect();
    (texts, timelines)
}

#[cfg(test)]
fn align_tracks(
    candidates: &[&str],
    selected: usize,
    scope: Scope,
    tracks: Vec<reference::Track>,
    preferences: Preferences,
) -> (Status, Option<(usize, Vec<u8>)>) {
    let (texts, timelines) = analyse(candidates);
    let outcome = align_analysed(&texts, &timelines, selected, scope, tracks, preferences, || {
        preferences.tolerance_ms
    });
    (outcome.status, outcome.replacement)
}

#[cfg(test)]
fn align_analysed(
    texts: &[String],
    timelines: &[Vec<Span>],
    selected: usize,
    scope: Scope,
    tracks: Vec<reference::Track>,
    preferences: Preferences,
    tolerance_ms: impl FnOnce() -> i32,
) -> AlignOutcome {
    let (references, fallback) = reference::prepare(tracks);
    let activities = index_cache::activity_map(&references, &fallback);
    let prepared = index_cache::Prepared {
        references,
        fallback,
        activities,
    };
    align_prepared(
        texts,
        timelines,
        selected,
        scope,
        &prepared,
        preferences,
        tolerance_ms,
    )
}

fn align_prepared(
    texts: &[String],
    timelines: &[Vec<Span>],
    selected: usize,
    scope: Scope,
    prepared: &index_cache::Prepared,
    preferences: Preferences,
    tolerance_ms: impl FnOnce() -> i32,
) -> AlignOutcome {
    let (references, fallback) = (&prepared.references, &prepared.fallback);
    if references.is_empty() && fallback.is_empty() {
        return AlignOutcome {
            status: Status::NoReference,
            replacement: None,
            retime_failed: false,
        };
    }
    // The selected subtitle joins the pool last, as one timing candidate among the others.
    let startup: Vec<usize> = (0..texts.len())
        .filter(|&index| index != selected)
        .chain([selected])
        .collect();
    let pools = match scope {
        Scope::StartupSearch => vec![startup],
        Scope::SelectedOnly => vec![vec![selected]],
        Scope::SelectedThenSearch => vec![vec![selected], startup],
    };
    let mut status = Status::Failed;
    let mut found = None;
    for pool in pools {
        let targets: Vec<Vec<Span>> = pool
            .iter()
            .map(|&index| timelines.get(index).cloned().unwrap_or_default())
            .collect();
        if targets.iter().all(Vec::is_empty) {
            status = Status::Failed;
            continue;
        }
        let position = pool.iter().position(|&index| index == selected).unwrap_or(0);
        match select::best_candidate(
            &targets,
            position,
            references,
            fallback,
            &prepared.activities,
            preferences.aggressive,
        ) {
            select::Outcome::Found(index, timeline) => {
                found = Some((pool[index], *timeline));
                break;
            }
            select::Outcome::NoFit => status = Status::NoFit,
            select::Outcome::Inconclusive => status = Status::Failed,
        }
    }
    let Some((chosen, result)) = found else {
        return AlignOutcome {
            status,
            replacement: None,
            retime_failed: false,
        };
    };
    let sorted = &timelines[chosen];
    // Tolerance Off (0) applies every confident correction; another candidate always applies.
    let tolerance = f64::from(tolerance_ms());
    if tolerance > 0.0 && chosen == selected && result.max_alignment_shift_ms(sorted) <= tolerance {
        return AlignOutcome {
            status: Status::NotNeeded,
            replacement: None,
            retime_failed: false,
        };
    }
    let mapper = text_retimer::Mapper::new(
        sorted,
        &result.cues,
        result.alignment_scale,
        result.alignment_intercept_ms,
    );
    match text_retimer::retime(&texts[chosen], &mapper) {
        Some(output) => AlignOutcome {
            status: Status::Synced,
            replacement: Some((chosen, output.into_bytes())),
            retime_failed: false,
        },
        None => AlignOutcome {
            status: Status::Failed,
            replacement: None,
            retime_failed: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use activity::tests::dialogue;

    fn align(text: &str, tracks: Vec<reference::Track>) -> (Status, Option<Vec<u8>>) {
        let (status, output) = align_tracks(&[text], 0, Scope::SelectedOnly, tracks, Preferences::default());
        (status, output.map(|it| it.1))
    }

    fn stamp(time: i64) -> String {
        format!(
            "{:02}:{:02}:{:02},{:03}",
            time / 3_600_000,
            time / 60_000 % 60,
            time / 1000 % 60,
            time % 1000
        )
    }

    fn srt(cues: &[Span], newline: &str) -> String {
        cues.iter()
            .enumerate()
            .map(|(index, &(start, end))| {
                format!(
                    "{}{newline}{} --> {}{newline}<i>Line</i>{newline}{newline}",
                    index + 1,
                    stamp(start),
                    stamp(end)
                )
            })
            .collect()
    }

    fn track(key: &str, cues: &[Span]) -> reference::Track {
        reference::Track {
            key: key.into(),
            label: "English".into(),
            cues: cues.to_vec(),
            ..Default::default()
        }
    }

    fn shift(cues: &[Span], offset: i64) -> Vec<Span> {
        cues.iter()
            .map(|&(start, end)| (start + offset, end + offset))
            .collect()
    }

    /// TTML candidates are matched (`AutomaticSubtitleSync.kt:1587-1599`) and fail only when the
    /// copy is written (`AutoSyncSubtitleTextRetimer.kt:23`).
    #[test]
    fn ttml_candidates_match_and_fail_only_at_retime() {
        let reference = dialogue(300, 21);
        let ttml = format!(
            "<?xml version=\"1.0\"?><tt xmlns=\"http://www.w3.org/ns/ttml\"><body><div>{}</div></body></tt>",
            shift(&reference, 1_870)
                .iter()
                .map(|&(start, end)| format!("<p begin=\"{}ms\" end=\"{}ms\">Line</p>", start, end))
                .collect::<String>()
        );
        assert!(has_usable_subtitle_text(&[&ttml]));
        let (texts, timelines) = analyse(&[&ttml]);
        let outcome = align_analysed(
            &texts,
            &timelines,
            0,
            Scope::SelectedOnly,
            vec![track("mkv-cues:2", &reference)],
            Preferences::default(),
            || 0,
        );
        assert_eq!(outcome.status, Status::Failed);
        assert!(outcome.replacement.is_none());
        assert!(
            outcome.retime_failed,
            "the match is found, the copy cannot be written"
        );
    }

    #[test]
    fn delay_preserves_markup_and_line_endings() {
        let reference = dialogue(300, 21);
        let text = srt(&shift(&reference, 1_870), "\r\n");
        let (state, bytes) = align(&text, vec![track("mkv-cues:2", &reference)]);
        assert_eq!(state, Status::Synced);
        let output = String::from_utf8(bytes.unwrap()).unwrap();
        // Like upstream `cleanText`, the rewritten file uses LF line endings.
        assert_eq!(output, srt(&reference, "\n"));
    }

    #[test]
    fn small_corrections_are_not_needed_and_unrelated_timing_does_not_fit() {
        let reference = dialogue(300, 21);
        let text = srt(&shift(&reference, 200), "\n");
        assert_eq!(
            align(&text, vec![track("a", &reference)]),
            (Status::NotNeeded, None)
        );
        let unrelated = srt(&dialogue(300, 77), "\n");
        assert_eq!(
            align(&unrelated, vec![track("a", &reference)]),
            (Status::NoFit, None)
        );
        assert_eq!(align(&text, Vec::new()), (Status::NoReference, None));
        let off = Preferences {
            tolerance_ms: 0,
            ..Preferences::default()
        };
        assert_eq!(
            align_tracks(
                &[&text],
                0,
                Scope::SelectedOnly,
                vec![track("a", &reference)],
                off
            )
            .0,
            Status::Synced
        );
        assert_eq!(
            Preferences::from_stored(Some("false"), Some("false"), Some("250")),
            Preferences {
                enabled: false,
                aggressive: false,
                tolerance_ms: 300
            }
        );
    }

    #[test]
    fn split_lines_still_align() {
        let reference = dialogue(300, 21);
        let mut target = shift(&reference, 1_870);
        let (start, end) = target[40];
        target.splice(
            40..41,
            [(start, (start + end) / 2 - 40), ((start + end) / 2, end)],
        );
        let (state, bytes) = align(&srt(&target, "\n"), vec![track("a", &reference)]);
        assert_eq!(state, Status::Synced);
        let output = String::from_utf8(bytes.unwrap()).unwrap();
        assert!(output.starts_with(&format!(
            "1\n{} --> {}",
            stamp(reference[0].0),
            stamp(reference[0].1)
        )));
    }

    #[test]
    fn frame_rate_drift_is_corrected() {
        let reference = dialogue(400, 31);
        let ratio = 25.0 / 23.976;
        let target: Vec<Span> = reference
            .iter()
            .map(|&(start, end)| {
                (
                    (start as f64 / ratio) as i64 + 900,
                    (end as f64 / ratio) as i64 + 900,
                )
            })
            .collect();
        let sorted = target.clone();
        let result =
            retime::retime(&reference, &sorted, &Default::default(), false, None, false).expect("drift fit");
        assert!(
            (result.alignment_scale - ratio).abs() < 0.002,
            "{}",
            result.alignment_scale
        );
        for index in [0, 200, 399] {
            assert!((result.cues[index].0 - reference[index].0).abs() <= 60, "{index}");
        }
        assert_eq!(
            align(&srt(&target, "\n"), vec![track("a", &reference)]).0,
            Status::Synced
        );
    }

    #[test]
    fn later_ranked_reference_is_tried_when_the_first_does_not_fit() {
        let reference = dialogue(300, 21);
        let other = dialogue(320, 5);
        let text = srt(&shift(&reference, 1_870), "\n");
        let (state, _) = align(
            &text,
            vec![track("mkv-cues:3", &other), track("mkv-cues:4", &reference)],
        );
        assert_eq!(state, Status::Synced);
    }

    #[test]
    fn ass_targets_align_on_dialogue_and_keep_signs_relative() {
        let reference = dialogue(300, 61);
        let ass_time = |ms: i64| {
            format!(
                "{}:{:02}:{:02}.{:02}",
                ms / 3_600_000,
                ms / 60_000 % 60,
                ms / 1000 % 60,
                ms % 1000 / 10
            )
        };
        let mut text = String::from(
            "[Script Info]\nScriptType: v4.00+\n\n[V4+ Styles]\nFormat: Name, Fontname, Alignment\nStyle: Default,Arial,2\nStyle: Signs,Arial,8\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        );
        for &(start, end) in &reference {
            let (start, end) = ((start + 2_000) / 10 * 10, (end + 2_000) / 10 * 10);
            text += &format!(
                "Dialogue: 0,{},{},Default,,0,0,0,,{{\\i1}}Line\n",
                ass_time(start),
                ass_time(end)
            );
        }
        for index in 0..40 {
            let at = reference[index * 7].0 + 2_000 + 150;
            text += &format!(
                "Dialogue: 0,{},{},Signs,,0,0,0,,{{\\pos(10,10)}}Sign\n",
                ass_time(at / 10 * 10),
                ass_time(at / 10 * 10 + 3_000)
            );
        }
        let (state, bytes) = align(&text, vec![track("a", &reference)]);
        assert_eq!(state, Status::Synced);
        let output = String::from_utf8(bytes.unwrap()).unwrap();
        let first = reference[0];
        let line = output.lines().find(|line| line.contains("Default,,")).unwrap();
        let start = line["Dialogue: 0,".len()..].split(',').next().unwrap();
        let start = crate::subtitle_cues::timestamp(start).unwrap();
        assert!((start - first.0).abs() <= 20, "{line} vs {first:?}");
        assert!(output.contains("Signs,,0,0,0,,{\\pos(10,10)}Sign"));
        assert!(output.starts_with("[Script Info]\nScriptType: v4.00+"));
    }

    #[test]
    fn startup_search_replaces_a_subtitle_that_does_not_fit() {
        let reference = dialogue(300, 21);
        let unrelated = srt(&dialogue(300, 77), "\n");
        let late = srt(&shift(&reference, 1_870), "\n");
        let tracks = || vec![track("a", &reference)];
        let candidates = [late.as_str(), unrelated.as_str()];
        let (status, output) = align_tracks(
            &candidates,
            1,
            Scope::StartupSearch,
            tracks(),
            Preferences::default(),
        );
        assert_eq!(status, Status::Synced);
        let (index, bytes) = output.expect("replacement");
        assert_eq!(index, 0);
        assert_eq!(String::from_utf8(bytes).unwrap(), srt(&reference, "\n"));
        // A user pick is only checked, never replaced.
        let (status, output) = align_tracks(
            &candidates,
            1,
            Scope::SelectedOnly,
            tracks(),
            Preferences::default(),
        );
        assert_ne!(status, Status::Synced);
        assert!(output.is_none());
        // A restored pick that fits is kept; one that does not is replaced.
        let (status, output) = align_tracks(
            &candidates,
            0,
            Scope::SelectedThenSearch,
            tracks(),
            Preferences::default(),
        );
        assert_eq!((status, output.map(|it| it.0)), (Status::Synced, Some(0)));
        let (status, output) = align_tracks(
            &candidates,
            1,
            Scope::SelectedThenSearch,
            tracks(),
            Preferences::default(),
        );
        assert_eq!((status, output.map(|it| it.0)), (Status::Synced, Some(0)));
    }

    #[test]
    fn shifted_copies_share_one_family_and_the_earliest_member_wins() {
        let reference = dialogue(300, 21);
        let first = srt(&shift(&reference, 2_500), "\n");
        let second = srt(&shift(&reference, 1_870), "\n");
        let (status, output) = align_tracks(
            &[first.as_str(), second.as_str()],
            1,
            Scope::StartupSearch,
            vec![track("a", &reference)],
            Preferences::default(),
        );
        assert_eq!(status, Status::Synced);
        let (index, bytes) = output.expect("replacement");
        assert_eq!(index, 0);
        assert_eq!(String::from_utf8(bytes).unwrap(), srt(&reference, "\n"));
    }

    #[test]
    fn unavailable_candidates_are_skipped() {
        let reference = dialogue(300, 21);
        let late = srt(&shift(&reference, 1_870), "\n");
        let (status, output) = align_tracks(
            &["", late.as_str()],
            0,
            Scope::StartupSearch,
            vec![track("a", &reference)],
            Preferences::default(),
        );
        assert_eq!((status, output.map(|it| it.0)), (Status::Synced, Some(1)));
        assert_eq!(
            align_tracks(
                &[""],
                0,
                Scope::SelectedOnly,
                vec![track("a", &reference)],
                Preferences::default()
            ),
            (Status::Failed, None)
        );
    }

    #[test]
    fn tolerance_is_read_when_resolution_finishes() {
        let reference = dialogue(300, 21);
        let text = srt(&shift(&reference, 1_000), "\n");
        let (texts, timelines) = analyse(&[text.as_str()]);
        let calls = std::cell::Cell::new(0);
        let preferences = Preferences {
            tolerance_ms: 0,
            ..Preferences::default()
        };
        let outcome = align_analysed(
            &texts,
            &timelines,
            0,
            Scope::SelectedOnly,
            vec![track("a", &reference)],
            preferences,
            || {
                calls.set(calls.get() + 1);
                2_000
            },
        );
        assert_eq!(outcome.status, Status::NotNeeded);
        assert_eq!(calls.get(), 1);
    }
}

#[cfg(test)]
mod subtitle_download_tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    type Server = (
        String,
        Arc<Mutex<Vec<HashMap<String, String>>>>,
        std::thread::JoinHandle<()>,
    );

    fn spawn_server(responses: Vec<(u16, Vec<u8>)>) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let out = captured.clone();
        let handle = std::thread::spawn(move || {
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    let read = stream.read(&mut buf).unwrap();
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buf[..read]);
                }
                let text = String::from_utf8_lossy(&request);
                let mut headers = HashMap::new();
                for line in text.lines().skip(1) {
                    if let Some((name, value)) = line.split_once(':') {
                        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
                    }
                    if line.is_empty() {
                        break;
                    }
                }
                out.lock().unwrap().push(headers);
                let reason = if status == 200 { "OK" } else { "ERR" };
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        (format!("http://{address}/sub.srt"), captured, handle)
    }

    #[test]
    fn charset_and_truncation_helpers_remain_linked() {
        assert_eq!(nuvio_net::RAW_TRUNCATION_SUFFIX, "\n...[truncated]");
    }

    #[tokio::test]
    async fn download_retries_429_and_drops_accept_encoding() {
        let (url, captured, handle) = spawn_server(vec![
            (429, b"slow down".to_vec()),
            (200, b"1\n00:00:01,000 --> 00:00:02,000\nHi\n".to_vec()),
        ]);
        let client = nuvio_net::HttpClient::new(Default::default()).unwrap();
        let body = download_subtitle_body(
            &client,
            &url,
            &[
                (
                    "Accept-Encoding".to_string(),
                    "caller-should-not-forward".to_string(),
                ),
                ("X-Test".to_string(), "yes".to_string()),
            ],
            None,
        )
        .await
        .unwrap();
        assert!(body.contains("Hi"));
        handle.join().unwrap();
        let headers = captured.lock().unwrap();
        assert_eq!(headers.len(), 2);
        assert_eq!(headers[0].get("accept").map(String::as_str), Some("*/*"));
        assert_ne!(
            headers[0].get("accept-encoding").map(String::as_str),
            Some("caller-should-not-forward"),
            "caller Accept-Encoding must be filtered out"
        );
        assert_eq!(headers[0].get("x-test").map(String::as_str), Some("yes"));
    }

    /// `AutoSyncMpvCoordinator.writeRetimedSubtitle` (`AutoSyncMpvCoordinator.kt:231-235`).
    #[test]
    fn retimed_extension_follows_the_content() {
        assert_eq!(
            retimed_extension("\u{feff}WEBVTT\n\n00:01.000 --> 00:02.000\nHi"),
            "srt"
        );
        assert_eq!(
            retimed_extension("  WEBVTT\n\n00:01.000 --> 00:02.000\nHi"),
            "vtt"
        );
        assert_eq!(
            retimed_extension("[Script Info]\n\n[events]\nFormat: Start, End"),
            "ass"
        );
        assert_eq!(retimed_extension("1\n00:00:01,000 --> 00:00:02,000\nHi"), "srt");
    }

    /// AutoSync bodies come from `downloadSubtitleBody` already decoded; the text variants give
    /// the same availability as the byte variants without decoding twice.
    #[tokio::test]
    async fn autosync_bodies_use_download_subtitle_body_text() {
        let srt = "1\n00:00:01,000 --> 00:00:02,000\nOl\u{e1}\n\n2\n00:00:03,000 --> 00:00:04,000\nAdeus\n";
        let (url, _captured, handle) = spawn_server(vec![(200, srt.as_bytes().to_vec())]);
        let client = nuvio_net::HttpClient::new(Default::default()).unwrap();
        let body = download_subtitle_body(&client, &url, &[], Some("pt"))
            .await
            .unwrap();
        handle.join().unwrap();
        assert_eq!(body, srt);
        assert!(has_usable_subtitle_text(&[&body]));
        assert_eq!(
            has_usable_subtitle_text(&[&body]),
            has_usable_subtitle(&[body.as_bytes()], Some("pt"))
        );
        assert!(!has_usable_subtitle_text(&["PK\u{3}\u{4} not a subtitle"]));
    }

    #[tokio::test]
    async fn download_rejects_oversize_and_blank_bodies() {
        let (oversize_url, _captured, handle) =
            spawn_server(vec![(200, vec![b'a'; MAX_SUBTITLE_RESPONSE_BYTES + 1])]);
        let client = nuvio_net::HttpClient::new(Default::default()).unwrap();
        let error = download_subtitle_body(&client, &oversize_url, &[], None)
            .await
            .unwrap_err();
        assert!(error.contains("exceeded"), "{error}");
        handle.join().unwrap();

        let (blank_url, _captured, handle) = spawn_server(vec![(200, Vec::new())]);
        let error = download_subtitle_body(&client, &blank_url, &[], None)
            .await
            .unwrap_err();
        assert_eq!(error, "empty subtitle response");
        handle.join().unwrap();
    }
}
