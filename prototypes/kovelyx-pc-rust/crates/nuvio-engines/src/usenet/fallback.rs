//! Port of `UsenetFallback.kt` (`UsenetFallbackSession`, `UsenetFallbackMessages`) and the
//! `prepareWithFallback` / `exhaustedMessage` parts of `UsenetPlayback.kt`: automatic Usenet
//! fallback for one selection.
//!
//! The shell has no string resources, so a session reports *why* a release failed as a
//! [`FallbackReason`] (a resource key or a short text) and the UI words it.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use nuvio_core::streams::StreamItem;
use nuvio_core::ui_text::marker;
use nuvio_net::log_releases::release_label;
use serde::Serialize;

use super::error::{UsenetFailureScope, UsenetPlaybackError};
use super::urls::redact_urls;

const BUDGET_MS: i64 = 120_000;
const FIRST_ALLOWANCE_MS: i64 = 60_000;
const NEXT_ALLOWANCE_MS: i64 = 30_000;

/// `messages.budgetExhausted` / `messages.timedOut`, as `ui_text` markers.
pub const BUDGET_EXHAUSTED_KEY: &str = "usenet_preparation_budget_exhausted";
pub const TIMED_OUT_KEY: &str = "usenet_preparation_timed_out";

/// `UsenetFallbackMessages.reason`: a few words on why a release failed, for the next attempt's
/// message (`usenet_trying_next_reason`). `key` is a string resource; otherwise `text` is the
/// first line of the failure without URLs, which may itself hold `ui_text` markers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FallbackReason {
    pub key: Option<String>,
    pub text: Option<String>,
}

impl FallbackReason {
    fn key(key: &str) -> Self {
        Self {
            key: Some(key.to_owned()),
            text: None,
        }
    }

    /// `messages.playbackFailed`: the playing release failed after it opened.
    pub fn playback_failed() -> Self {
        Self::key("usenet_reason_playback_failed")
    }
}

/// `UsenetFallbackMessages.reasons`: a few words per engine failure kind (X-Usenet-Failure).
fn reason_key(failure: &str) -> Option<&'static str> {
    Some(match failure {
        "missing-article" => "usenet_reason_missing_article",
        "hole-limit" => "usenet_reason_hole_limit",
        "invalid-article" => "usenet_reason_invalid_article",
        "provider-authentication" => "usenet_reason_provider_authentication",
        "provider-quota" => "usenet_reason_provider_quota",
        "provider" => "usenet_reason_provider",
        "blank-content" => "usenet_reason_blank_content",
        _ => return None,
    })
}

/// `UsenetFallbackMessages.reason`: the engine's kind when it sent a known one, else the first
/// line of the message without URLs.
pub fn reason(error: &UsenetPlaybackError) -> Option<FallbackReason> {
    if let Some(key) = error.failure.as_deref().and_then(reason_key) {
        return Some(FallbackReason::key(key));
    }
    let first = error.message.lines().next().unwrap_or_default().trim();
    if first == marker(TIMED_OUT_KEY) {
        return Some(FallbackReason::key("usenet_reason_timed_out"));
    }
    (!first.is_empty()).then(|| FallbackReason {
        key: None,
        text: Some(redact_urls(first).chars().take(80).collect()),
    })
}

/// Presentation (addon, badges, title) must not turn a copy of a release into a new attempt.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FallbackKey {
    source: String,
    file_index: Option<i32>,
    selector: Option<String>,
    headers: BTreeMap<String, String>,
    servers: Vec<String>,
}

fn sorted_servers(stream: &StreamItem) -> Vec<String> {
    let mut servers = stream.nzb_servers.clone();
    servers.sort();
    servers
}

fn fallback_key(stream: &StreamItem) -> FallbackKey {
    let headers = stream
        .behavior_hints
        .proxy_headers
        .as_ref()
        .and_then(|headers| headers.request.clone())
        .unwrap_or_default();
    let blank = |value: &Option<String>| value.as_deref().is_none_or(|it| it.trim().is_empty());
    if !blank(&stream.nzb_url) {
        FallbackKey {
            source: format!("nzb:{}", stream.nzb_url.as_deref().unwrap_or_default()),
            file_index: stream.file_idx,
            selector: stream.file_must_include.clone(),
            headers,
            servers: sorted_servers(stream),
        }
    } else if !blank(&stream.url) {
        FallbackKey {
            source: stream.url.clone().unwrap_or_default(),
            file_index: None,
            selector: None,
            headers,
            servers: Vec::new(),
        }
    } else {
        FallbackKey {
            source: format!(
                "torrent:{}",
                stream.info_hash.as_deref().unwrap_or_default().to_lowercase()
            ),
            file_index: stream.file_idx,
            selector: stream.behavior_hints.filename.clone(),
            headers: BTreeMap::new(),
            servers: Vec::new(),
        }
    }
}

fn can_auto_fallback(stream: &StreamItem) -> bool {
    let blank = |value: &Option<String>| value.as_deref().is_none_or(|it| it.trim().is_empty());
    stream.is_usenet() && blank(&stream.external_url) && blank(&stream.yt_id)
}

/// Whether the release is one fallback may skip to: on, a Usenet release, and not known to fail.
pub type IsUnplayable = Arc<dyn Fn(&StreamItem) -> bool + Send + Sync>;

/// `UsenetFallbackSession`: a finite snapshot of the shown order after the selected release,
/// holding Usenet releases only. It never wraps and never retries a release that failed. Torrent
/// and other selections never fall back.
pub struct UsenetFallbackSession {
    selected_is_usenet: bool,
    playback_url: Option<String>,
    max_attempts: i32,
    now_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
    is_enabled: Arc<dyn Fn() -> bool + Send + Sync>,
    is_unplayable: IsUnplayable,
    attempted: HashSet<FallbackKey>,
    remaining: VecDeque<StreamItem>,
    preparation_spent_ms: i64,
    engine_failed: bool,
    failed_providers: HashSet<Vec<String>>,
    /// The last failure as the engine or the app worded it.
    pub last_failure: Option<UsenetPlaybackError>,
    /// Why the last release failed, in a few words, for the next attempt's message.
    pub last_failure_reason: Option<FallbackReason>,
    pub attempts: i32,
    /// The release being prepared or played.
    pub current: StreamItem,
}

impl UsenetFallbackSession {
    pub fn new(
        selected: StreamItem,
        ordered_streams: &[StreamItem],
        max_attempts: i32,
        now_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
        is_enabled: Arc<dyn Fn() -> bool + Send + Sync>,
        is_unplayable: IsUnplayable,
    ) -> Self {
        let key = fallback_key(&selected);
        let index = ordered_streams
            .iter()
            .position(|stream| *stream == selected)
            .or_else(|| {
                ordered_streams
                    .iter()
                    .position(|stream| fallback_key(stream) == key)
            });
        let remaining = ordered_streams
            .iter()
            .skip(index.map_or(0, |index| index + 1))
            .cloned()
            .collect();
        let mut attempted = HashSet::new();
        attempted.insert(key);
        Self {
            selected_is_usenet: selected.is_usenet(),
            playback_url: None,
            max_attempts,
            now_ms,
            is_enabled,
            is_unplayable,
            attempted,
            remaining,
            preparation_spent_ms: 0,
            engine_failed: false,
            failed_providers: HashSet::new(),
            last_failure: None,
            last_failure_reason: None,
            attempts: 0,
            current: selected,
        }
    }

    pub fn enabled(&self) -> bool {
        self.selected_is_usenet && (self.is_enabled)()
    }

    pub fn budget_exhausted(&self) -> bool {
        self.preparation_spent_ms >= BUDGET_MS
    }

    fn max(&self) -> i32 {
        self.max_attempts.clamp(0, 50)
    }

    fn eligible(&self, stream: &StreamItem) -> bool {
        can_auto_fallback(stream)
            && !self.attempted.contains(&fallback_key(stream))
            && !self.failed_providers.contains(&sorted_servers(stream))
            && !(self.is_unplayable)(stream)
    }

    pub fn can_advance(&self) -> bool {
        self.enabled()
            && !self.engine_failed
            && !self.budget_exhausted()
            && self.attempts < self.max()
            && self.remaining.iter().any(|stream| self.eligible(stream))
    }

    pub fn next_release(&mut self) -> Option<StreamItem> {
        if !self.can_advance() {
            return None;
        }
        while self.attempts < self.max() {
            let candidate = self.remaining.pop_front()?;
            if !self.eligible(&candidate) {
                continue;
            }
            self.attempted.insert(fallback_key(&candidate));
            self.attempts += 1;
            self.current = candidate.clone();
            return Some(candidate);
        }
        None
    }

    /// `stream` plays now; its engine URL is the one this session may replace.
    pub fn resolved(&mut self, stream: &StreamItem) {
        self.attempted.insert(fallback_key(stream));
        self.playback_url = stream.url.clone();
    }

    /// Whether `url` is the playback this session opened.
    pub fn owns_playback(&self, url: Option<&str>) -> bool {
        self.selected_is_usenet
            && url.is_some_and(|url| !url.trim().is_empty())
            && url.map(str::to_owned) == self.playback_url
    }

    pub fn can_fallback_from(&self, url: Option<&str>) -> bool {
        self.owns_playback(url) && self.can_advance()
    }

    /// The playing release failed after it opened: the next attempt says so, not an older reason.
    pub fn playback_failed(&mut self) {
        self.last_failure_reason = Some(FallbackReason::playback_failed());
    }

    fn record_failure(&mut self, stream: &StreamItem, error: &UsenetPlaybackError) {
        self.last_failure = Some(error.clone());
        self.last_failure_reason = reason(error);
        match error.scope {
            UsenetFailureScope::Engine => self.engine_failed = true,
            UsenetFailureScope::Provider => {
                self.failed_providers.insert(sorted_servers(stream));
            }
            UsenetFailureScope::Source => {}
        }
    }

    /// `prepareCandidate`: preparation time adds up across attempts and leaves out time spent
    /// watching. The selected release gets 60 s when fallback is on and each replacement 30 s,
    /// within two minutes in all. With fallback off, the single release keeps the whole two
    /// minutes.
    pub async fn prepare_candidate<F>(
        &mut self,
        stream: &StreamItem,
        resolve: F,
    ) -> Result<StreamItem, UsenetPlaybackError>
    where
        F: Future<Output = Result<StreamItem, UsenetPlaybackError>>,
    {
        let allowance = (BUDGET_MS - self.preparation_spent_ms).min(if !self.enabled() {
            BUDGET_MS
        } else if self.attempts == 0 {
            FIRST_ALLOWANCE_MS
        } else {
            NEXT_ALLOWANCE_MS
        });
        if allowance <= 0 {
            return Err(source_error(marker(BUDGET_EXHAUSTED_KEY)));
        }
        let start = (self.now_ms)();
        let label = format!("attempt={} {}", self.attempts, release_label(stream));
        log::info!(
            "start {label} allowanceMs={allowance} spentMs={}",
            self.preparation_spent_ms
        );
        let result = match tokio::time::timeout(Duration::from_millis(allowance as u64), resolve).await {
            Ok(result) => result,
            Err(_) => Err(source_error(marker(TIMED_OUT_KEY))),
        };
        let elapsed = ((self.now_ms)() - start).max(0);
        self.preparation_spent_ms += elapsed;
        match result {
            Ok(prepared) => {
                log::info!("ready {label} ms={elapsed}");
                Ok(prepared)
            }
            Err(error) => {
                log::info!(
                    "failed {label} ms={elapsed} kind={} error={}",
                    error.failure.as_deref().unwrap_or("-"),
                    redact_urls(&error.message)
                );
                self.record_failure(stream, &error);
                Err(error)
            }
        }
    }

    /// `resolveNext`: prepares the following releases until one opens. `on_attempt` receives each
    /// attempt's number and the last failure's reason before its release is prepared.
    pub async fn resolve_next<R, Fut>(
        &mut self,
        mut on_attempt: impl FnMut(i32, Option<FallbackReason>),
        mut resolve: R,
    ) -> Option<StreamItem>
    where
        R: FnMut(StreamItem) -> Fut,
        Fut: Future<Output = Result<StreamItem, UsenetPlaybackError>>,
    {
        loop {
            let candidate = self.next_release()?;
            on_attempt(self.attempts, self.last_failure_reason.clone());
            let future = resolve(candidate.clone());
            if let Ok(result) = self.prepare_candidate(&candidate, future).await {
                if !self.enabled() {
                    return None;
                }
                self.resolved(&result);
                return Some(result);
            }
            // Recorded by prepare_candidate; the next distinct release is tried within the budget.
        }
    }
}

fn source_error(message: String) -> UsenetPlaybackError {
    UsenetPlaybackError {
        message,
        failure: None,
        scope: UsenetFailureScope::Source,
    }
}

/// What `prepareWithFallback` ends with when nothing opened: the error of the selected release
/// when fallback could not go on, or `exhausted` with the last failure (`exhaustedMessage`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsenetFallbackFailure {
    #[serde(flatten)]
    pub error: UsenetPlaybackError,
    /// `UsenetFallbackExhaustedException`: fallback tried every release it could.
    pub exhausted: bool,
    pub last_failure: Option<UsenetPlaybackError>,
    pub budget_exhausted: bool,
}

/// `UsenetPlayback.prepareWithFallback`: opens `stream`, and when it fails, the following
/// releases of `session` until one opens. `on_next_attempt` receives each following attempt's
/// number and why the release before failed. The opened release is `session.current`.
pub async fn prepare_with_fallback<R, Fut>(
    session: &mut UsenetFallbackSession,
    stream: &StreamItem,
    on_next_attempt: impl FnMut(i32, Option<FallbackReason>),
    mut resolve: R,
) -> Result<StreamItem, UsenetFallbackFailure>
where
    R: FnMut(StreamItem) -> Fut,
    Fut: Future<Output = Result<StreamItem, UsenetPlaybackError>>,
{
    let first = resolve(stream.clone());
    let prepared = match session.prepare_candidate(stream, first).await {
        Ok(prepared) => prepared,
        Err(error) => {
            if !session.can_advance() {
                return Err(UsenetFallbackFailure {
                    error,
                    exhausted: false,
                    last_failure: None,
                    budget_exhausted: false,
                });
            }
            match session.resolve_next(on_next_attempt, resolve).await {
                Some(prepared) => prepared,
                None => {
                    return Err(UsenetFallbackFailure {
                        error,
                        exhausted: true,
                        last_failure: session.last_failure.clone(),
                        budget_exhausted: session.budget_exhausted(),
                    });
                }
            }
        }
    };
    session.resolved(&prepared);
    Ok(prepared)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicI64, Ordering};

    use super::*;

    fn release(id: &str, servers: &[&str]) -> StreamItem {
        StreamItem {
            name: Some(id.into()),
            nzb_url: Some(format!("http://indexer.test/{id}.nzb")),
            nzb_servers: servers.iter().map(|it| (*it).to_owned()).collect(),
            addon_id: "builtin:usenet".into(),
            ..Default::default()
        }
    }

    fn session(
        selected: &StreamItem,
        shown: &[StreamItem],
        enabled: bool,
        clock: Arc<AtomicI64>,
    ) -> UsenetFallbackSession {
        UsenetFallbackSession::new(
            selected.clone(),
            shown,
            5,
            Arc::new(move || clock.load(Ordering::Acquire)),
            Arc::new(move || enabled),
            Arc::new(|stream: &StreamItem| stream.name.as_deref() == Some("known-bad")),
        )
    }

    fn failure(kind: &str, scope: UsenetFailureScope) -> UsenetPlaybackError {
        UsenetPlaybackError {
            message: format!("failed http://indexer.test/x?apikey=K {kind}"),
            failure: Some(kind.into()),
            scope,
        }
    }

    fn opened(stream: &StreamItem) -> StreamItem {
        StreamItem {
            url: Some(format!(
                "http://127.0.0.1:1/stream/{}",
                stream.name.as_deref().unwrap_or_default()
            )),
            nzb_url: None,
            ..stream.clone()
        }
    }

    #[tokio::test]
    async fn the_next_shown_releases_open_when_the_selected_one_fails() {
        let a = release("a", &["s1"]);
        let shown = vec![
            release("before", &["s1"]),
            a.clone(),
            release("known-bad", &["s1"]),
            StreamItem {
                url: Some("http://direct.test/video.mkv".into()),
                ..Default::default()
            },
            release("b", &["s1"]),
            release("c", &["s1"]),
        ];
        let mut session = session(&a, &shown, true, Arc::new(AtomicI64::new(0)));
        let tried = Mutex::new(Vec::new());
        let reasons = Mutex::new(Vec::new());
        let prepared = prepare_with_fallback(
            &mut session,
            &a,
            |attempt, reason| reasons.lock().unwrap().push((attempt, reason)),
            |candidate: StreamItem| {
                let name = candidate.name.clone().unwrap_or_default();
                tried.lock().unwrap().push(name.clone());
                async move {
                    if name == "c" {
                        Ok(opened(&candidate))
                    } else {
                        Err(failure("missing-article", UsenetFailureScope::Source))
                    }
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(*tried.lock().unwrap(), ["a", "b", "c"]);
        assert_eq!(prepared.url.as_deref(), Some("http://127.0.0.1:1/stream/c"));
        assert_eq!(session.current.name.as_deref(), Some("c"));
        assert!(session.owns_playback(prepared.url.as_deref()));
        let reasons = reasons.lock().unwrap();
        assert_eq!(reasons.len(), 2);
        assert_eq!(reasons[0].0, 1);
        assert_eq!(
            reasons[0].1,
            Some(FallbackReason {
                key: Some("usenet_reason_missing_article".into()),
                text: None
            })
        );
    }

    #[tokio::test]
    async fn without_fallback_or_after_an_engine_failure_the_first_error_stands() {
        let a = release("a", &["s1"]);
        let shown = vec![a.clone(), release("b", &["s1"])];
        let mut off = session(&a, &shown, false, Arc::new(AtomicI64::new(0)));
        let result = prepare_with_fallback(
            &mut off,
            &a,
            |_, _| {},
            |_| async { Err(failure("missing-article", UsenetFailureScope::Source)) },
        )
        .await
        .unwrap_err();
        assert!(!result.exhausted);
        assert_eq!(result.error.failure.as_deref(), Some("missing-article"));

        let mut engine = session(&a, &shown, true, Arc::new(AtomicI64::new(0)));
        let result = prepare_with_fallback(
            &mut engine,
            &a,
            |_, _| {},
            |_| async { Err(failure("engine", UsenetFailureScope::Engine)) },
        )
        .await
        .unwrap_err();
        assert!(!result.exhausted);
    }

    #[tokio::test]
    async fn a_provider_failure_skips_releases_on_the_same_providers_and_exhaustion_is_reported() {
        let a = release("a", &["s1"]);
        let shown = vec![a.clone(), release("b", &["s1"]), release("c", &["s2"])];
        let mut session = session(&a, &shown, true, Arc::new(AtomicI64::new(0)));
        let tried = Mutex::new(Vec::new());
        let result = prepare_with_fallback(
            &mut session,
            &a,
            |_, _| {},
            |candidate: StreamItem| {
                tried
                    .lock()
                    .unwrap()
                    .push(candidate.name.clone().unwrap_or_default());
                async { Err(failure("provider-quota", UsenetFailureScope::Provider)) }
            },
        )
        .await
        .unwrap_err();
        assert_eq!(*tried.lock().unwrap(), ["a", "c"]);
        assert!(result.exhausted);
        assert_eq!(
            result.last_failure.as_ref().and_then(|it| it.failure.as_deref()),
            Some("provider-quota")
        );
        assert!(!result.budget_exhausted);
    }

    #[tokio::test]
    async fn the_time_budget_is_shared_by_every_attempt() {
        let clock = Arc::new(AtomicI64::new(0));
        let a = release("a", &["s1"]);
        let shown = vec![
            a.clone(),
            release("b", &["s1"]),
            release("c", &["s1"]),
            release("d", &["s1"]),
        ];
        let mut session = session(&a, &shown, true, clock.clone());
        let tried = Mutex::new(Vec::new());
        let result = prepare_with_fallback(
            &mut session,
            &a,
            |_, _| {},
            |candidate: StreamItem| {
                tried
                    .lock()
                    .unwrap()
                    .push(candidate.name.clone().unwrap_or_default());
                let clock = clock.clone();
                async move {
                    // Each attempt takes 50 s of preparation.
                    clock.fetch_add(50_000, Ordering::AcqRel);
                    Err(failure("missing-article", UsenetFailureScope::Source))
                }
            },
        )
        .await
        .unwrap_err();
        assert_eq!(*tried.lock().unwrap(), ["a", "b", "c"]);
        assert!(result.exhausted);
        assert!(result.budget_exhausted);
    }

    #[test]
    fn reasons_name_the_kind_or_keep_a_short_message_without_urls() {
        assert_eq!(
            reason(&failure("hole-limit", UsenetFailureScope::Source)),
            Some(FallbackReason::key("usenet_reason_hole_limit"))
        );
        let other = UsenetPlaybackError {
            message: "Could not reach http://user:pw@host.test/path?x=1\nmore".into(),
            failure: None,
            scope: UsenetFailureScope::Source,
        };
        assert_eq!(
            reason(&other).and_then(|it| it.text),
            Some("Could not reach http://host.test/…".to_owned())
        );
        assert_eq!(
            reason(&source_error(marker(TIMED_OUT_KEY))),
            Some(FallbackReason::key("usenet_reason_timed_out"))
        );
        assert_eq!(reason(&source_error(String::new())), None);
    }
}
