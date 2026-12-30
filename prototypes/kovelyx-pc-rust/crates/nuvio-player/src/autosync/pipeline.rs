//! Port of `AutomaticSubtitleSync.findTimelineRetime` (`AutomaticSubtitleSync.kt:225-1150`) for
//! mpv players (indexed references only, `allowLiveReference = false`): the embedded index loads
//! while same-language candidates are prefetched, the candidate provider is polled while it is
//! still filling, candidates are admitted as they load and (family, reference) pairs run two at
//! a time until the early-stop rule or the end of the work.

use super::cancel::{self, CancelToken};
use super::index_cache::{self, IndexedTimeline};
use super::reference::Track;
use super::retime::Retimed;
use super::select::{Outcome, PairJob, Search};
use super::{AutoSyncSubtitleCandidate, Span, Status, download_subtitle_body, mkv, mp4, source, target};
use crate::subtitle_matching;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use tokio::task::AbortHandle;

/// `AutomaticSubtitleSync` scheduling constants (`AutomaticSubtitleSync.kt:37-40, 66-67`).
const MIN_SELECTED_CUES: usize = 1;
const MAX_PARALLEL_ALTERNATIVE_DOWNLOADS: usize = 6;
const MAX_PARALLEL_ALTERNATIVE_PARSES: usize = 2;
const MAX_PARALLEL_ALTERNATIVE_MATCHES: usize = 2;
const FALLBACK_CANDIDATE_POLL_MS: u64 = 250;
const FALLBACK_CANDIDATE_WAIT_MS: u64 = 10_000;

/// The live list of add-on subtitles (`alternativeSubtitlesProvider`).
pub type CandidateProvider = Arc<dyn Fn() -> Vec<AutoSyncSubtitleCandidate> + Send + Sync>;

/// Port of `AutoSyncAnalysisOutcome`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnalysisOutcome {
    SubtitleUnavailable,
    NoSubtitleTracks,
    NoUsableReference,
    /// The selected subtitle clearly fits none of the video's references.
    NoFit,
    /// No confident match, but nothing shows that the selected subtitle does not fit.
    Inconclusive,
}

impl AnalysisOutcome {
    /// Port of `toFailureState` (`AutoSyncSyncedLabel.kt:56-66`).
    pub fn failure_state(outcome: Option<Self>) -> Status {
        match outcome {
            Some(Self::NoFit) => Status::NoFit,
            Some(Self::NoSubtitleTracks | Self::NoUsableReference) => Status::NoReference,
            Some(Self::SubtitleUnavailable | Self::Inconclusive) | None => Status::Failed,
        }
    }
}

/// One `findTimelineRetime` call.
pub struct TimelineRequest {
    pub source: String,
    pub source_headers: Vec<(String, String)>,
    pub selected_url: String,
    pub selected_headers: Vec<(String, String)>,
    pub preferred_language: Option<String>,
    pub alternatives: Vec<AutoSyncSubtitleCandidate>,
    pub provider: Option<CandidateProvider>,
    pub aggressive: bool,
}

/// Port of `AutoSyncResolvedTimeline`.
pub struct ResolvedTimeline {
    pub subtitle_url: String,
    pub subtitle_headers: Vec<(String, String)>,
    pub subtitle_body: String,
    pub(super) target: Vec<Span>,
    pub(super) timeline: Retimed,
}

impl ResolvedTimeline {
    /// Port of `AutoSyncTimelineRetimeResult.maxAlignmentShiftMs`.
    pub fn max_alignment_shift_ms(&self) -> f64 {
        self.timeline.max_alignment_shift_ms(&self.target)
    }
}

/// `LoadedSubtitle`: the dialogue timeline used for matching and the raw body for the copy.
#[derive(Clone)]
struct Loaded {
    cues: Vec<Span>,
    raw: String,
}

enum Event {
    Index(Option<IndexedTimeline>),
    Loaded(String, Option<Loaded>),
    Pair(u64, Option<Retimed>),
}

/// A subtitle load: still running, or its result.
enum Load {
    Pending(AbortHandle),
    Done(Option<Loaded>),
}

impl Load {
    fn is_done(&self) -> bool {
        matches!(self, Self::Done(_))
    }
}

/// `parse(text, sourceUrl)` + `normalizeExternalTimeline` + `dialogueCues` of
/// `loadSelectedSubtitle` (`AutomaticSubtitleSync.kt:1587-1599`); TTML included.
fn parse(text: &str, url: &str) -> Vec<Span> {
    target::timeline_for(&target::clean(text), Some(url))
}

/// `MAX_PARSED_SUBTITLE_CACHE_ENTRIES` (`AutomaticSubtitleSync.kt:90-92`).
const MAX_PARSED_SUBTITLE_CACHE_ENTRIES: usize = 8;

/// `parsedSubtitleCache`: parsed subtitles by URL and headers (`ParsedSubtitleCacheKey`), least
/// recently used first.
static PARSED_SUBTITLES: std::sync::LazyLock<std::sync::Mutex<Vec<(String, Loaded)>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(Vec::new()));

/// `ParsedSubtitleCacheKey(url, stableHeaderIdentity(headers))`.
fn parsed_key(url: &str, headers: &[(String, String)]) -> String {
    let mut sorted: Vec<&(String, String)> = headers.iter().collect();
    sorted.sort();
    let mut key = format!("{url}\n");
    for (name, value) in sorted {
        key.push_str(&format!("{}:{name}{}:{value}\n", name.len(), value.len()));
    }
    key
}

fn cached_parse(key: &str) -> Option<Loaded> {
    let mut cache = PARSED_SUBTITLES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let position = cache.iter().position(|entry| entry.0 == key)?;
    let entry = cache.remove(position);
    let loaded = entry.1.clone();
    cache.push(entry);
    Some(loaded)
}

fn cache_parse(key: String, loaded: &Loaded) {
    let mut cache = PARSED_SUBTITLES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    cache.retain(|entry| entry.0 != key);
    if cache.len() >= MAX_PARSED_SUBTITLE_CACHE_ENTRIES {
        cache.remove(0);
    }
    cache.push((key, loaded.clone()));
}

/// Port of `loadSelectedSubtitle` (`AutomaticSubtitleSync.kt:1551-1634`).
async fn load_subtitle(
    client: nuvio_net::HttpClient,
    url: String,
    headers: Vec<(String, String)>,
    language_hint: Option<String>,
    semaphores: Option<(Arc<Semaphore>, Arc<Semaphore>)>,
) -> Option<Loaded> {
    let key = parsed_key(&url, &headers);
    if let Some(loaded) = cached_parse(&key) {
        return Some(loaded);
    }
    let text = {
        let _permit = match &semaphores {
            Some((download, _)) => Some(download.clone().acquire_owned().await.ok()?),
            None => None,
        };
        download_subtitle_body(&client, &url, &headers, language_hint.as_deref())
            .await
            .ok()?
    };
    let _permit = match &semaphores {
        Some((_, parses)) => Some(parses.clone().acquire_owned().await.ok()?),
        None => None,
    };
    let raw = text.clone();
    let cues = tokio::task::spawn_blocking(move || cancel::cpu(|| parse(&text, &url)))
        .await
        .ok()?;
    if cues.len() < MIN_SELECTED_CUES {
        return None;
    }
    let loaded = Loaded { cues, raw };
    cache_parse(key, &loaded);
    Some(loaded)
}

/// `EmbeddedSubtitleTimelineLoader.load` for an mpv source: `None` when no index could be read,
/// an empty list when the file has no subtitle tracks.
pub(super) fn load_reference(
    source_url: &str,
    headers: &[(String, String)],
    runtime: &tokio::runtime::Handle,
) -> Option<Vec<Track>> {
    let mut input = source::Input::open(source_url, headers, runtime)?;
    match input.read(0, 4).as_deref() {
        Some([0x1a, 0x45, 0xdf, 0xa3]) => mkv::reference(&mut input),
        _ => mp4::reference(&mut input),
    }
}

struct Pipeline<'r> {
    token: CancelToken,
    client: nuvio_net::HttpClient,
    runtime: tokio::runtime::Handle,
    request: &'r TimelineRequest,
    tx: mpsc::Sender<Event>,
    semaphores: (Arc<Semaphore>, Arc<Semaphore>),
    selected_handle: Option<AbortHandle>,
    /// `selectedSubtitleDeferred`: `None` while it runs.
    selected: Option<Option<Loaded>>,
    /// Results that arrived for URLs nobody waits for yet, by URL.
    arrived: HashMap<String, Option<Loaded>>,
    /// Pair results read while waiting for something else (`drainCompletedPairs`).
    pairs: Vec<(u64, Option<Retimed>)>,
}

impl Pipeline<'_> {
    fn spawn_load(&self, url: &str, headers: Vec<(String, String)>, hint: Option<String>) -> AbortHandle {
        let tx = self.tx.clone();
        let client = self.client.clone();
        let url = url.to_string();
        let semaphores = Some(self.semaphores.clone());
        self.runtime
            .spawn(async move {
                let loaded = load_subtitle(client, url.clone(), headers, hint, semaphores).await;
                let _ = tx.send(Event::Loaded(url, loaded));
            })
            .abort_handle()
    }

    fn current_external_candidates(&self) -> Vec<AutoSyncSubtitleCandidate> {
        let list = match &self.request.provider {
            Some(provider) => provider(),
            None => self.request.alternatives.clone(),
        };
        let mut seen = HashSet::new();
        list.into_iter()
            .filter(|it| seen.insert(it.url.clone()))
            .collect()
    }

    fn selected_language(&self, candidates: &[AutoSyncSubtitleCandidate]) -> Option<String> {
        candidates
            .iter()
            .find(|it| it.url == self.request.selected_url)
            .map(|it| it.language.clone())
            .filter(|it| !it.trim().is_empty())
            .or_else(|| {
                self.request
                    .preferred_language
                    .clone()
                    .filter(|it| !it.trim().is_empty())
            })
    }

    /// `sameLanguageAlternatives` / `currentPrefetchCandidates`.
    fn same_language_alternatives(
        &self,
        candidates: &[AutoSyncSubtitleCandidate],
        language: Option<&str>,
    ) -> Vec<AutoSyncSubtitleCandidate> {
        let mut seen = HashSet::new();
        candidates
            .iter()
            .filter(|it| !it.url.trim().is_empty() && it.url != self.request.selected_url)
            .filter(|it| {
                language.is_none_or(|language| {
                    language.trim().is_empty()
                        || subtitle_matching::matches_language_code(Some(&it.language), language)
                })
            })
            .filter(|it| seen.insert(it.url.clone()))
            .cloned()
            .collect()
    }

    fn receive(&mut self, event: Event, index: &mut Option<Option<IndexedTimeline>>) {
        match event {
            Event::Index(tracks) => *index = Some(tracks),
            Event::Loaded(url, loaded) => {
                if url == self.request.selected_url && self.selected.is_none() {
                    self.selected = Some(loaded);
                } else {
                    self.arrived.insert(url, loaded);
                }
            }
            Event::Pair(id, result) => self.pairs.push((id, result)),
        }
    }

    /// Takes every event already queued, without waiting.
    fn drain(&mut self, rx: &mpsc::Receiver<Event>, index: &mut Option<Option<IndexedTimeline>>) {
        while let Ok(event) = rx.try_recv() {
            self.receive(event, index);
        }
    }

    /// Waits for one event (`None` waits without a limit); false on timeout or when the run is
    /// cancelled.
    fn wait(
        &mut self,
        rx: &mpsc::Receiver<Event>,
        index: &mut Option<Option<IndexedTimeline>>,
        timeout: Option<Duration>,
    ) -> bool {
        let deadline = timeout.map(|timeout| Instant::now() + timeout);
        let event = loop {
            if self.token.is_cancelled() {
                return false;
            }
            let slice = Duration::from_millis(FALLBACK_CANDIDATE_POLL_MS);
            let slice = match deadline {
                Some(deadline) => match deadline.checked_duration_since(Instant::now()) {
                    Some(left) => left.min(slice),
                    None => return false,
                },
                None => slice,
            };
            match rx.recv_timeout(slice) {
                Ok(event) => break Some(event),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break None,
            }
        };
        match event {
            Some(event) => {
                self.receive(event, index);
                self.drain(rx, index);
                true
            }
            None => false,
        }
    }

    fn selected_loaded(&self) -> Option<&Loaded> {
        self.selected.as_ref().and_then(Option::as_ref)
    }

    /// Cancels the loads still running (`prefetchedAlternativeLoads`, `selectedSubtitleDeferred`).
    fn abort(&self, loads: &indexmap::IndexMap<String, Load>) {
        for load in loads.values() {
            if let Load::Pending(handle) = load {
                handle.abort();
            }
        }
        if self.selected.is_none()
            && let Some(handle) = &self.selected_handle
        {
            handle.abort();
        }
    }
}

/// Moves results that arrived for `loads` into them.
fn settle(loads: &mut indexmap::IndexMap<String, Load>, arrived: &mut HashMap<String, Option<Loaded>>) {
    for (url, load) in loads.iter_mut() {
        if !load.is_done()
            && let Some(loaded) = arrived.remove(url)
        {
            *load = Load::Done(loaded);
        }
    }
}

/// `startPairJobs`: at most `MAX_PARALLEL_ALTERNATIVE_MATCHES` pairs evaluate at once.
fn start_pairs<'scope, 'env: 'scope, 'a: 'scope>(
    scope: &'scope std::thread::Scope<'scope, 'env>,
    search: &mut Search<'a>,
    jobs: &mut HashMap<u64, PairJob<'a>>,
    tx: &mpsc::Sender<Event>,
    token: &CancelToken,
) {
    while search.active_pairs() < MAX_PARALLEL_ALTERNATIVE_MATCHES && search.has_queued_pairs() {
        let Some(job) = search.start_pair() else {
            break;
        };
        let worker = job.clone();
        let tx = tx.clone();
        let token = token.clone();
        scope.spawn(move || {
            // `async(autoSyncCpuDispatcher) { evaluatePair(...) }` with the run's cancellation.
            let result = cancel::with(&token, || cancel::cpu(|| worker.evaluate()));
            let _ = tx.send(Event::Pair(worker.id, result));
        });
        jobs.insert(job.id, job);
    }
}

/// `drainCompletedPairs`: records every pair result that already arrived.
fn drain_pairs<'a>(
    pipeline: &mut Pipeline<'_>,
    rx: &mpsc::Receiver<Event>,
    search: &mut Search<'a>,
    jobs: &mut HashMap<u64, PairJob<'a>>,
    index: &mut Option<Option<IndexedTimeline>>,
) {
    pipeline.drain(rx, index);
    for (id, result) in std::mem::take(&mut pipeline.pairs) {
        if let Some(job) = jobs.remove(&id) {
            search.record(&job, result);
        }
    }
}

/// Port of `findTimelineRetime` for mpv players. Blocking: run it off the async runtime.
/// Cancelling `token` stops the run at the next check (`ensureActive`); the caller drops its
/// result (the run is stale), which is then `Inconclusive`.
pub fn find_timeline_retime(
    client: &nuvio_net::HttpClient,
    runtime: &tokio::runtime::Handle,
    request: &TimelineRequest,
    token: &CancelToken,
) -> Result<ResolvedTimeline, AnalysisOutcome> {
    cancel::with(token, || search_timeline(client, runtime, request, token))
}

fn search_timeline(
    client: &nuvio_net::HttpClient,
    runtime: &tokio::runtime::Handle,
    request: &TimelineRequest,
    token: &CancelToken,
) -> Result<ResolvedTimeline, AnalysisOutcome> {
    let (tx, rx) = mpsc::channel();
    let mut pipeline = Pipeline {
        token: token.clone(),
        client: client.clone(),
        runtime: runtime.clone(),
        request,
        tx: tx.clone(),
        semaphores: (
            Arc::new(Semaphore::new(MAX_PARALLEL_ALTERNATIVE_DOWNLOADS)),
            Arc::new(Semaphore::new(MAX_PARALLEL_ALTERNATIVE_PARSES)),
        ),
        selected_handle: None,
        selected: None,
        arrived: HashMap::new(),
        pairs: Vec::new(),
    };
    let mut index: Option<Option<IndexedTimeline>> = None;
    {
        let tx = tx.clone();
        let source = request.source.clone();
        let headers = request.source_headers.clone();
        let handle = runtime.clone();
        runtime.spawn_blocking(move || {
            let _ = tx.send(Event::Index(index_cache::load(&source, &headers, &handle)));
        });
    }
    {
        let tx = tx.clone();
        let client = client.clone();
        let url = request.selected_url.clone();
        let headers = request.selected_headers.clone();
        let hint = request.preferred_language.clone();
        pipeline.selected_handle = Some(
            runtime
                .spawn(async move {
                    let loaded = load_subtitle(client, url.clone(), headers, hint, None).await;
                    let _ = tx.send(Event::Loaded(url, loaded));
                })
                .abort_handle(),
        );
    }

    // Overlap same-language candidate downloads with embedded timeline indexing.
    let mut prefetched: indexmap::IndexMap<String, Load> = indexmap::IndexMap::new();
    pipeline.drain(&rx, &mut index);
    while index.is_none() {
        // `fillPrefetchSlots`.
        let mut active = prefetched.values().filter(|it| !it.is_done()).count();
        let candidates = pipeline.current_external_candidates();
        let language = pipeline.selected_language(&candidates);
        for candidate in pipeline.same_language_alternatives(&candidates, language.as_deref()) {
            if active >= MAX_PARALLEL_ALTERNATIVE_DOWNLOADS {
                break;
            }
            if prefetched.contains_key(&candidate.url) {
                continue;
            }
            let handle = pipeline.spawn_load(&candidate.url, Vec::new(), Some(candidate.language.clone()));
            prefetched.insert(candidate.url.clone(), Load::Pending(handle));
            active += 1;
        }
        // Candidate providers can populate after AutoSync starts: poll only while there is
        // spare capacity; a full prefetch set already has useful work.
        let timeout = (active < MAX_PARALLEL_ALTERNATIVE_DOWNLOADS)
            .then_some(Duration::from_millis(FALLBACK_CANDIDATE_POLL_MS));
        pipeline.wait(&rx, &mut index, timeout);
        settle(&mut prefetched, &mut pipeline.arrived);
        if token.is_cancelled() {
            pipeline.abort(&prefetched);
            return Err(AnalysisOutcome::Inconclusive);
        }
    }
    let indexed = index.take().flatten();

    let mut available = pipeline.current_external_candidates();
    let mut language = pipeline.selected_language(&available);
    let mut alternatives = pipeline.same_language_alternatives(&available, language.as_deref());

    // `awaitSameLanguageAlternatives`.
    let await_alternatives =
        |pipeline: &mut Pipeline<'_>,
         index: &mut Option<Option<IndexedTimeline>>,
         available: &mut Vec<AutoSyncSubtitleCandidate>,
         language: &mut Option<String>,
         alternatives: &mut Vec<AutoSyncSubtitleCandidate>| {
            if request.provider.is_none() || !alternatives.is_empty() || pipeline.selected_loaded().is_some()
            {
                return;
            }
            let started = Instant::now();
            while alternatives.is_empty()
                && pipeline.selected_loaded().is_none()
                && !pipeline.token.is_cancelled()
            {
                *available = pipeline.current_external_candidates();
                *language = pipeline.selected_language(available);
                *alternatives = pipeline.same_language_alternatives(available, language.as_deref());
                if !alternatives.is_empty() || pipeline.selected_loaded().is_some() {
                    break;
                }
                let elapsed = started.elapsed().as_millis() as u64;
                if elapsed >= FALLBACK_CANDIDATE_WAIT_MS {
                    break;
                }
                let slice = FALLBACK_CANDIDATE_POLL_MS.min(FALLBACK_CANDIDATE_WAIT_MS - elapsed);
                let deadline = Instant::now() + Duration::from_millis(slice);
                while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                    if pipeline.selected.is_some() && pipeline.selected_loaded().is_none() {
                        // `delay(waitSliceMs)`, in steps so a cancellation is seen.
                        std::thread::sleep(left.min(Duration::from_millis(50)));
                        if pipeline.token.is_cancelled() {
                            break;
                        }
                        continue;
                    }
                    if !pipeline.wait(&rx, index, Some(left)) || pipeline.selected.is_some() {
                        break;
                    }
                }
            }
        };
    if pipeline.selected_loaded().is_none() {
        await_alternatives(
            &mut pipeline,
            &mut index,
            &mut available,
            &mut language,
            &mut alternatives,
        );
    }
    settle(&mut prefetched, &mut pipeline.arrived);

    let mut seed = pipeline
        .selected_loaded()
        .map(|it| it.cues.clone())
        .unwrap_or_default();
    if seed.is_empty() {
        // Wait for the first usable subtitle among the selected one and the prefetched
        // alternatives (`pendingSeedLoads`), starting one alternative if none was prefetched.
        let mut pending: Vec<String> = Vec::new();
        if pipeline.selected.is_none() {
            pending.push(request.selected_url.clone());
        }
        for candidate in &alternatives {
            if prefetched.contains_key(&candidate.url) && !pending.contains(&candidate.url) {
                pending.push(candidate.url.clone());
            }
        }
        if pending.iter().all(|url| *url == request.selected_url)
            && let Some(candidate) = alternatives.iter().find(|it| !prefetched.contains_key(&it.url))
        {
            let handle = pipeline.spawn_load(&candidate.url, Vec::new(), Some(candidate.language.clone()));
            prefetched.insert(candidate.url.clone(), Load::Pending(handle));
            pending.push(candidate.url.clone());
        }
        while seed.is_empty() && !pending.is_empty() {
            settle(&mut prefetched, &mut pipeline.arrived);
            let ready = pending.iter().position(|url| {
                if *url == request.selected_url {
                    pipeline.selected.is_some()
                } else {
                    prefetched.get(url).is_some_and(Load::is_done)
                }
            });
            let Some(position) = ready else {
                pipeline.wait(&rx, &mut index, None);
                if token.is_cancelled() {
                    pipeline.abort(&prefetched);
                    return Err(AnalysisOutcome::Inconclusive);
                }
                continue;
            };
            let url = pending.remove(position);
            let loaded = if url == request.selected_url {
                pipeline.selected_loaded().cloned()
            } else {
                match prefetched.get(&url) {
                    Some(Load::Done(loaded)) => loaded.clone(),
                    _ => None,
                }
            };
            if let Some(loaded) = loaded {
                seed = loaded.cues;
            }
        }
    }
    // Keep the selected-subtitle fallback when every speculative seed failed.
    if seed.is_empty() && pipeline.selected.is_none() {
        while pipeline.selected.is_none() {
            pipeline.wait(&rx, &mut index, None);
            if token.is_cancelled() {
                pipeline.abort(&prefetched);
                return Err(AnalysisOutcome::Inconclusive);
            }
        }
        seed = pipeline
            .selected_loaded()
            .map(|it| it.cues.clone())
            .unwrap_or_default();
    }
    if seed.is_empty() {
        pipeline.abort(&prefetched);
        return Err(AnalysisOutcome::SubtitleUnavailable);
    }

    let no_subtitle_tracks = indexed.as_ref().is_some_and(|tracks| tracks.is_empty());
    let prepared = match &indexed {
        Some(tracks) if !tracks.is_empty() => Some(index_cache::prepared(tracks)),
        _ => None,
    };
    let empty: Vec<Track> = Vec::new();
    let no_activities = HashMap::new();
    let (references, fallback, activities) = match &prepared {
        Some(prepared) => (&prepared.references, &prepared.fallback, &prepared.activities),
        None => (&empty, &empty, &no_activities),
    };
    if references.is_empty() {
        pipeline.abort(&prefetched);
        return Err(if no_subtitle_tracks {
            AnalysisOutcome::NoSubtitleTracks
        } else {
            AnalysisOutcome::NoUsableReference
        });
    }

    // The selected subtitle joins the pool as one timing candidate among the others.
    pipeline.drain(&rx, &mut index);
    await_alternatives(
        &mut pipeline,
        &mut index,
        &mut available,
        &mut language,
        &mut alternatives,
    );
    let selected_meta = available
        .iter()
        .find(|it| it.url == request.selected_url)
        .cloned()
        .unwrap_or_else(|| AutoSyncSubtitleCandidate {
            url: request.selected_url.clone(),
            language: language
                .clone()
                .or_else(|| request.preferred_language.clone())
                .unwrap_or_default(),
            name: Some("Selected".into()),
            headers: Vec::new(),
        });
    let mut by_url: indexmap::IndexMap<String, AutoSyncSubtitleCandidate> = indexmap::IndexMap::new();
    for candidate in alternatives.iter().chain(std::iter::once(&selected_meta)) {
        if !candidate.url.trim().is_empty() && !by_url.contains_key(&candidate.url) {
            by_url.insert(candidate.url.clone(), candidate.clone());
        }
    }
    let refresh_pool =
        |pipeline: &Pipeline<'_>, by_url: &mut indexmap::IndexMap<String, AutoSyncSubtitleCandidate>| {
            if request.provider.is_none() {
                return;
            }
            let available = pipeline.current_external_candidates();
            let language = pipeline.selected_language(&available);
            for candidate in pipeline
                .same_language_alternatives(&available, language.as_deref())
                .into_iter()
                .chain(std::iter::once(selected_meta.clone()))
            {
                if !candidate.url.trim().is_empty() && !by_url.contains_key(&candidate.url) {
                    by_url.insert(candidate.url.clone(), candidate);
                }
            }
        };

    let mut loaded_by_url: HashMap<String, Loaded> = HashMap::new();
    let mut scheduled: HashSet<String> = HashSet::new();
    let mut active: indexmap::IndexMap<String, Load> = indexmap::IndexMap::new();
    if let Some(loaded) = pipeline.selected_loaded().cloned() {
        active.insert(request.selected_url.clone(), Load::Done(Some(loaded)));
        scheduled.insert(request.selected_url.clone());
    }
    for (url, load) in prefetched {
        if by_url.contains_key(&url) {
            active.insert(url.clone(), load);
            scheduled.insert(url);
        } else if let Load::Pending(handle) = load {
            handle.abort();
        }
    }
    let schedule = |pipeline: &mut Pipeline<'_>,
                    by_url: &mut indexmap::IndexMap<String, AutoSyncSubtitleCandidate>,
                    scheduled: &mut HashSet<String>,
                    active: &mut indexmap::IndexMap<String, Load>,
                    loaded_by_url: &HashMap<String, Loaded>| {
        refresh_pool(pipeline, by_url);
        for candidate in by_url.values() {
            if active.len() >= MAX_PARALLEL_ALTERNATIVE_DOWNLOADS {
                break;
            }
            if scheduled.contains(&candidate.url) || loaded_by_url.contains_key(&candidate.url) {
                continue;
            }
            scheduled.insert(candidate.url.clone());
            let load = if candidate.url == request.selected_url {
                match &pipeline.selected {
                    Some(loaded) => Load::Done(loaded.clone()),
                    None => Load::Pending(pipeline.selected_handle.clone().expect("selected load")),
                }
            } else {
                Load::Pending(pipeline.spawn_load(
                    &candidate.url,
                    Vec::new(),
                    Some(candidate.language.clone()),
                ))
            };
            active.insert(candidate.url.clone(), load);
        }
    };

    let selected_index = by_url.get_index_of(&request.selected_url);
    let outcome = std::thread::scope(|scope| {
        let mut search = Search::new(references, fallback, activities, request.aggressive);
        let mut jobs: HashMap<u64, PairJob<'_>> = HashMap::new();
        schedule(
            &mut pipeline,
            &mut by_url,
            &mut scheduled,
            &mut active,
            &loaded_by_url,
        );
        start_pairs(scope, &mut search, &mut jobs, &tx, token);
        loop {
            if token.is_cancelled() {
                break;
            }
            // Pair workers may finish while candidate preparation runs: consume those results
            // before launching or admitting more speculative work.
            drain_pairs(&mut pipeline, &rx, &mut search, &mut jobs, &mut index);
            if search.should_stop() {
                break;
            }
            start_pairs(scope, &mut search, &mut jobs, &tx, token);
            schedule(
                &mut pipeline,
                &mut by_url,
                &mut scheduled,
                &mut active,
                &loaded_by_url,
            );
            drain_pairs(&mut pipeline, &rx, &mut search, &mut jobs, &mut index);
            if search.should_stop() {
                break;
            }
            if active.is_empty() && search.active_pairs() == 0 && !search.has_queued_pairs() {
                schedule(
                    &mut pipeline,
                    &mut by_url,
                    &mut scheduled,
                    &mut active,
                    &loaded_by_url,
                );
                if active.is_empty() {
                    break;
                }
            }
            // `select` over the loads, then the pair jobs.
            loop {
                if pipeline.selected.is_some()
                    && let Some(Load::Pending(_)) = active.get(&request.selected_url)
                {
                    active.insert(
                        request.selected_url.clone(),
                        Load::Done(pipeline.selected.clone().flatten()),
                    );
                }
                settle(&mut active, &mut pipeline.arrived);
                if active.values().any(Load::is_done) || !pipeline.pairs.is_empty() || token.is_cancelled() {
                    break;
                }
                pipeline.wait(&rx, &mut index, None);
            }
            if token.is_cancelled() {
                break;
            }
            if let Some(position) = active.values().position(Load::is_done) {
                let (url, load) = active.shift_remove_index(position).expect("ready load");
                let Load::Done(loaded) = load else { unreachable!() };
                schedule(
                    &mut pipeline,
                    &mut by_url,
                    &mut scheduled,
                    &mut active,
                    &loaded_by_url,
                );
                // Do not let the admission's preparation hide a matcher result that already
                // completed.
                drain_pairs(&mut pipeline, &rx, &mut search, &mut jobs, &mut index);
                if search.should_stop() {
                    continue;
                }
                if let (Some(order), Some(loaded)) = (by_url.get_index_of(&url), loaded) {
                    // `admitLoadedCandidate` ranks and preflights on the shared CPU slots.
                    cancel::cpu(|| search.admit(order, loaded.cues.clone()));
                    loaded_by_url.insert(url, loaded);
                }
                drain_pairs(&mut pipeline, &rx, &mut search, &mut jobs, &mut index);
            } else {
                drain_pairs(&mut pipeline, &rx, &mut search, &mut jobs, &mut index);
            }
            if search.should_stop() {
                break;
            }
        }
        for load in active.values() {
            if let Load::Pending(handle) = load {
                handle.abort();
            }
        }
        if token.is_cancelled() {
            return Outcome::Inconclusive;
        }
        cancel::cpu(|| search.finish(selected_index))
    });
    if pipeline.selected.is_none()
        && let Some(handle) = &pipeline.selected_handle
    {
        handle.abort();
    }
    match outcome {
        Outcome::Found(order, timeline) => {
            let (url, _) = by_url.get_index(order).expect("registered candidate");
            let loaded = loaded_by_url.get(url).cloned().expect("admitted candidate");
            Ok(ResolvedTimeline {
                subtitle_url: url.clone(),
                subtitle_headers: if *url == request.selected_url {
                    request.selected_headers.clone()
                } else {
                    Vec::new()
                },
                subtitle_body: loaded.raw,
                target: loaded.cues,
                timeline: *timeline,
            })
        }
        Outcome::NoFit => Err(AnalysisOutcome::NoFit),
        Outcome::Inconclusive => Err(AnalysisOutcome::Inconclusive),
    }
}
