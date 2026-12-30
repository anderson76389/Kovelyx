//! `UsenetPlatform.desktop.kt` and `UsenetMetadata.kt` for the shell: the indexer client and its
//! state, release outcomes, the provider tester and tuner, the TMDB and catalog lookups of a search, and the
//! commands the settings screens call.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use futures::FutureExt;
use futures::future::BoxFuture;
use nuvio_core::meta::MetaDetails;
use nuvio_core::streams::StreamItem;
use nuvio_engines::usenet::engine_host::ProcessEngineHost;
use nuvio_engines::usenet::engine_urls;
use nuvio_engines::usenet::error::UsenetPlaybackError;
use nuvio_engines::usenet::metadata::{
    SimklEpisodeMapping, SimklIds, UsenetCatalogSource, UsenetEpisodeSummary, UsenetMetadataSource,
    UsenetSeasonSummary, UsenetSeriesDetails, UsenetTitleMetadata, UsenetTitledSeries, year_of,
};
use nuvio_engines::usenet::model::{
    UsenetConfiguration, UsenetIndexer, UsenetProvider, UsenetSourceConfiguration,
};
use nuvio_engines::usenet::newznab::client::NewznabClient;
use nuvio_engines::usenet::newznab::state::{NewznabStateStorage, UsenetIndexerStatus};
use nuvio_engines::usenet::nntp::tester::{NntpProviderTester, UsenetProviderTestResult};
use nuvio_engines::usenet::nntp::tuner::{NntpProviderTuner, TuneCancel};
use nuvio_engines::usenet::ranking::editing::{self as ranking_editing, RankingPreview};
use nuvio_engines::usenet::ranking::profile::StreamRankingProfile;
use nuvio_engines::usenet::service::{
    BuiltInUsenetService, UsenetLabels, UsenetSearchParams, UsenetSearchUpdate,
};
use nuvio_engines::usenet::sidecar::UsenetSidecar;
use nuvio_engines::usenet::source_stats::{UsenetSourceStats, UsenetStatsStorage};
use nuvio_engines::usenet::startup_report::UsenetStartupReport;
use nuvio_engines::usenet::stats_models::{
    IndexerStatsUi, ProviderStatsUi, StatsBar, StatsBarSource, StatsContent, StatsPeriod,
    UsenetStatsRecorder, stats_bars,
};
use nuvio_engines::usenet::tuning::{TuneFailure, TuneOutcome, TuneProgress};
use nuvio_engines::usenet::unplayable::{UnplayableReleaseStorage, UnplayableReleases};
use nuvio_metadata::tmdb::metadata::TmdbMetadataService;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::api::ApiState;
use crate::auth::ActiveApi;
use crate::auth::Shell;
use crate::stream_auto_play::LinkCacheTarget;
use crate::usenet_storage::{
    INDEXER_STATE_STORE, STARTUP_REPORT_KEY, STARTUP_REPORTS_STORE, STATS_STORE, UNPLAYABLE_STORE, store_key,
};
use nuvio_core::stream_auto_play::cache::CachedStreamLink;
use nuvio_engines::usenet::fallback::{self, FallbackReason, UsenetFallbackFailure, UsenetFallbackSession};
use nuvio_engines::usenet::kept_links;
use nuvio_engines::usenet::service;
use nuvio_engines::usenet::stats_models::ContentKind;
use nuvio_engines::usenet::streams::{BUILT_IN_USENET_GROUP_ID, BUILT_IN_USENET_GROUP_NAME};

/// An indexer status may have changed (`UsenetPlatform.indexerStatusChanges`).
pub const EVENT_USENET_INDEXER_STATUS: &str = "usenet-indexer-status";
/// `UsenetPlayback.outcomeChanges`: a release failed for good or played, so shown lists are
/// arranged again.
pub const EVENT_USENET_OUTCOMES: &str = "usenet-outcomes";
/// `UsenetPlatform.statsRevision` changed: the statistics page reads them again.
pub const EVENT_USENET_STATS: &str = "usenet-stats";
/// `UsenetPlayback.lastStartupReport` changed: the diagnostics rows read it again.
pub const EVENT_USENET_STARTUP_REPORT: &str = "usenet-startup-report";

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// One key of the active account session's global store, as upstream's platform stores.
struct StoreSlot {
    app: AppHandle,
    key: String,
    generation: Arc<AtomicU64>,
}

impl StoreSlot {
    fn api(&self) -> Option<Arc<ApiState>> {
        self.app.try_state::<Shell>()?.active()
    }

    fn load(&self) -> Option<String> {
        self.api()?.store_get(&self.key).ok().flatten()
    }

    fn save(&self, value: &str) {
        if let Some(api) = self.api()
            && let Err(error) = api.store_set(&self.key, value)
        {
            log::warn!("Usenet state not saved: {error}");
        }
    }
}

impl NewznabStateStorage for StoreSlot {
    fn load(&self) -> Option<String> {
        StoreSlot::load(self)
    }
    fn save(&self, value: &str) {
        StoreSlot::save(self, value);
    }
    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
}

impl UnplayableReleaseStorage for StoreSlot {
    fn load(&self) -> Option<String> {
        StoreSlot::load(self)
    }
    fn save(&self, value: &str) {
        StoreSlot::save(self, value);
    }
    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
}

/// `DesktopUsenetStatsStorage`: the counts under `stats` and each filter under its name, in the
/// `nuvio_usenet_source_stats` store.
struct StatsSlot {
    app: AppHandle,
    generation: Arc<AtomicU64>,
}

impl StatsSlot {
    fn api(&self) -> Option<Arc<ApiState>> {
        self.app.try_state::<Shell>()?.active()
    }

    fn get(&self, key: &str) -> Option<String> {
        self.api()?.store_get(&store_key(STATS_STORE, key)).ok().flatten()
    }

    fn set(&self, key: &str, value: &str) {
        if let Some(api) = self.api()
            && let Err(error) = api.store_set(&store_key(STATS_STORE, key), value)
        {
            log::warn!("Usenet statistics not saved: {error}");
        }
    }
}

impl UsenetStatsStorage for StatsSlot {
    fn load(&self) -> Option<String> {
        self.get(STATS_KEY)
    }
    fn save(&self, value: &str) {
        self.set(STATS_KEY, value);
    }
    fn clear(&self) {
        if let Some(api) = self.api() {
            let _ = api.store_remove(&store_key(STATS_STORE, STATS_KEY));
        }
    }
    fn load_preference(&self, name: &str) -> Option<String> {
        self.get(name)
    }
    fn save_preference(&self, name: &str, value: &str) {
        self.set(name, value);
    }
    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
}

const STATS_KEY: &str = "stats";

/// One writer thread: saves run in the order they were queued, off the calling thread
/// (`UsenetSourceStats.WRITER`).
fn stats_writer() -> nuvio_engines::usenet::source_stats::Background {
    let (sender, receiver) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
    let spawned = std::thread::Builder::new()
        .name("usenet-stats-writer".into())
        .spawn(move || {
            for task in receiver {
                task();
            }
        });
    if spawned.is_err() {
        return Arc::new(|task| task());
    }
    let sender = std::sync::Mutex::new(sender);
    Arc::new(move |task| {
        let sender = sender.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Err(std::sync::mpsc::SendError(task)) = sender.send(task) {
            task();
        }
    })
}

/// `UsenetText.localOffsetMs`: the local time zone's offset from UTC at an instant.
fn local_offset_ms(at: i64) -> i64 {
    use chrono::{Offset, TimeZone};
    chrono::Local
        .timestamp_millis_opt(at)
        .single()
        .map_or(0, |local| {
            i64::from(local.offset().fix().local_minus_utc()) * 1000
        })
}

static PLATFORM: OnceLock<Arc<UsenetPlatform>> = OnceLock::new();

/// Resolves the engine executable each time it starts (`DesktopUsenetEngineBinary.resolve`).
pub(crate) type EngineResolver = Arc<dyn Fn() -> Option<std::path::PathBuf> + Send + Sync>;

/// The process's Usenet platform (`UsenetPlatform` is an object upstream); set up with the app.
pub(crate) fn shared() -> Option<Arc<UsenetPlatform>> {
    PLATFORM.get().cloned()
}

/// Creates the platform once, for the app's lifetime. `engine` resolves the engine executable
/// (`DesktopUsenetEngineBinary.resolve`); `cache_root` holds the NZB cache. A build without an
/// engine file hides Usenet (`usenet::is_supported`, review RUS-02).
pub(crate) fn install(app: AppHandle, engine: EngineResolver, cache_root: std::path::PathBuf) {
    nuvio_core::app_feature_policy::set_usenet_engine_present(engine().is_some());
    let platform = Arc::new(UsenetPlatform::new(app));
    let _ = platform.engine.set((engine, cache_root));
    let _ = PLATFORM.set(platform);
}

fn platform() -> Result<Arc<UsenetPlatform>, String> {
    shared().ok_or_else(|| "Usenet is not available on this computer".to_owned())
}

/// The process-wide Usenet pieces, created on first use as upstream's lazy properties are.
pub struct UsenetPlatform {
    app: AppHandle,
    /// Bumped by an account reset, so loaded copies of the stores are dropped.
    generation: Arc<AtomicU64>,
    client: OnceLock<Arc<NewznabClient>>,
    unplayable: OnceLock<Arc<UnplayableReleases>>,
    source_stats: Arc<UsenetSourceStats>,
    stats: Arc<dyn UsenetStatsRecorder>,
    tester: NntpProviderTester,
    tuner: Arc<NntpProviderTuner>,
    engine: OnceLock<(EngineResolver, std::path::PathBuf)>,
    sidecar: OnceLock<Arc<UsenetSidecar>>,
    /// The engine URL whose first frame was reported (`UsenetPlayback.firstFrameUrl`).
    first_frame_url: std::sync::Mutex<Option<String>>,
    /// `UsenetFallbackHandoff`: each fallback session by the engine URL it opened, newest last.
    fallbacks: std::sync::Mutex<Vec<(String, UsenetFallbackSession)>>,
    /// `failedForGoodUrl`: the engine gave up on this URL and said why.
    failed_for_good_url: std::sync::Mutex<Option<String>>,
}

impl UsenetPlatform {
    pub fn new(app: AppHandle) -> Self {
        let generation = Arc::new(AtomicU64::new(0));
        let source_stats = Arc::new(UsenetSourceStats::new(
            Arc::new(StatsSlot {
                app: app.clone(),
                generation: generation.clone(),
            }),
            Arc::new(now_ms),
            Arc::new(local_offset_ms),
            stats_writer(),
        ));
        let events = app.clone();
        source_stats.set_listener(Box::new(move || {
            let _ = events.emit(EVENT_USENET_STATS, ());
        }));
        Self {
            app,
            generation,
            client: OnceLock::new(),
            unplayable: OnceLock::new(),
            stats: source_stats.clone(),
            source_stats,
            tester: NntpProviderTester::default(),
            tuner: Arc::new(NntpProviderTuner::new(NntpProviderTester::default())),
            engine: OnceLock::new(),
            sidecar: OnceLock::new(),
            first_frame_url: std::sync::Mutex::new(None),
            fallbacks: std::sync::Mutex::new(Vec::new()),
            failed_for_good_url: std::sync::Mutex::new(None),
        }
    }

    /// `UsenetFallbackHandoff.put`: keeps `session` for the player that plays `url`.
    pub(crate) fn put_fallback(&self, url: Option<&str>, session: UsenetFallbackSession) {
        let Some(url) = url.filter(|url| !url.trim().is_empty()) else {
            return;
        };
        let mut sessions = self
            .fallbacks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        sessions.retain(|(known, _)| known != url);
        sessions.push((url.to_owned(), session));
        while sessions.len() > 4 {
            sessions.remove(0);
        }
    }

    /// `UsenetFallbackHandoff.take`.
    pub(crate) fn take_fallback(&self, url: &str) -> Option<UsenetFallbackSession> {
        let mut sessions = self
            .fallbacks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let index = sessions.iter().position(|(known, _)| known == url)?;
        Some(sessions.remove(index).1)
    }

    /// `UsenetPlayback.onPlaybackFailure`: the engine's verdict on `url` is remembered (the
    /// release is listed UNAVAILABLE and counted), and so is that it failed for good.
    pub(crate) fn on_playback_failure(&self, url: &str, failure: Option<&str>) {
        if !engine_urls::is_session(url) {
            return;
        }
        if failure.is_some() {
            *self
                .failed_for_good_url
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(url.to_owned());
        }
        if self.sidecar.get().is_some() {
            self.sidecar().playback_failed(url, failure);
        }
    }

    /// `UsenetPlayback.failedForGood`: the engine gave up on `url` and said why, so playing it
    /// again cannot help.
    pub(crate) fn failed_for_good(&self, url: &str) -> bool {
        self.failed_for_good_url
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_deref()
            == Some(url)
    }

    /// `UsenetSidecar(DesktopUsenetEngineHost(), …)`, created on first use.
    pub(crate) fn sidecar(&self) -> Arc<UsenetSidecar> {
        self.sidecar
            .get_or_init(|| {
                let (engine, cache_root) = self
                    .engine
                    .get()
                    .cloned()
                    .unwrap_or_else(|| (Arc::new(|| None), std::env::temp_dir()));
                let host = Arc::new(ProcessEngineHost::new(move || engine(), cache_root));
                let app = self.app.clone();
                let settings_app = self.app.clone();
                UsenetSidecar::new(
                    host,
                    Arc::new(move || {
                        settings_app
                            .try_state::<Shell>()
                            .and_then(|shell| shell.active())
                            .map(|api| crate::usenet::engine_settings(&api))
                            .unwrap_or_default()
                    }),
                    self.unplayable(),
                    self.stats.clone(),
                    Arc::new(move |report| {
                        if let Some(api) = app.try_state::<Shell>().and_then(|shell| shell.active()) {
                            let _ =
                                api.store_set(&store_key(STARTUP_REPORTS_STORE, STARTUP_REPORT_KEY), &report);
                            let _ = app.emit(EVENT_USENET_STARTUP_REPORT, ());
                        }
                    }),
                    Arc::new(now_ms),
                    // Focus changes call the sidecar on the GUI thread, outside any runtime.
                    tauri::async_runtime::handle().inner().clone(),
                )
            })
            .clone()
    }

    /// `UsenetPlatform.prepare`: opens `stream` in the engine; the result plays from the engine's
    /// local URL.
    pub(crate) async fn prepare(
        &self,
        stream: &StreamItem,
        season: Option<i32>,
        episode: Option<i32>,
        profile_id: i32,
    ) -> Result<StreamItem, UsenetPlaybackError> {
        self.sidecar()
            .resolve(stream, season, episode, Some(profile_id))
            .await
            .map_err(UsenetPlaybackError::from)
    }

    /// `UsenetPlayback.release`: ends the session of `url` when the player that played it goes.
    pub(crate) fn release(&self, url: Option<&str>) {
        if url.is_some_and(engine_urls::is_session) && self.sidecar.get().is_some() {
            drop(self.sidecar().release(url));
        }
    }

    /// `UsenetPlayback.onFirstFrame`: playback of `url` started; each engine URL is reported once.
    pub(crate) fn on_first_frame(&self, url: &str) {
        if !engine_urls::is_session(url) {
            return;
        }
        {
            let mut reported = self
                .first_frame_url
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if reported.as_deref() == Some(url) {
                return;
            }
            *reported = Some(url.to_owned());
        }
        self.sidecar().first_frame(url);
    }

    /// The app's windows gained or lost focus (`onAppForegrounded` / `onAppBackgrounded`).
    pub(crate) fn set_foreground(&self, foreground: bool, prewarm: bool) {
        let sidecar = self.sidecar();
        sidecar.set_app_foreground(foreground);
        if foreground {
            if prewarm {
                drop(sidecar.prewarm());
            }
        } else {
            sidecar.on_app_backgrounded();
            // Counts held back from frequent saves are written before the app may be closed.
            self.source_stats.flush();
        }
    }

    /// `UsenetSourceStats`, for the sources' providers and the statistics page.
    pub(crate) fn source_stats(&self) -> &Arc<UsenetSourceStats> {
        &self.source_stats
    }

    /// The engine stops with the app; held-back counts are saved first.
    pub(crate) fn shutdown(&self) {
        self.source_stats.flush();
        if let Some(sidecar) = self.sidecar.get() {
            let sidecar = sidecar.clone();
            tauri::async_runtime::block_on(async move { sidecar.shutdown().await });
        }
    }

    fn slot(&self, store: &str, key: &str) -> Arc<StoreSlot> {
        Arc::new(StoreSlot {
            app: self.app.clone(),
            key: store_key(store, key),
            generation: self.generation.clone(),
        })
    }

    pub(crate) fn client(&self) -> Arc<NewznabClient> {
        self.client
            .get_or_init(|| {
                let app = self.app.clone();
                Arc::new(NewznabClient::new(
                    self.slot(INDEXER_STATE_STORE, "indexers"),
                    self.stats.clone(),
                    // The search User-Agent of the next request; settings can change it any time.
                    Arc::new(move || {
                        app.try_state::<Shell>()
                            .and_then(|shell| shell.active())
                            .map(|api| crate::usenet::engine_settings(&api).search_agent())
                            .unwrap_or_else(nuvio_engines::usenet::model::nuvio_user_agent)
                    }),
                    Arc::new(now_ms),
                ))
            })
            .clone()
    }

    pub(crate) fn unplayable(&self) -> Arc<UnplayableReleases> {
        self.unplayable
            .get_or_init(|| {
                let unplayable = Arc::new(UnplayableReleases::new(
                    self.slot(UNPLAYABLE_STORE, "releases"),
                    Arc::new(now_ms),
                ));
                let app = self.app.clone();
                unplayable.set_listener(Box::new(move || {
                    let _ = app.emit(EVENT_USENET_OUTCOMES, ());
                    // The player's panels too; off this call, which holds the outcome store.
                    let app = app.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Some(host) = app.try_state::<crate::player_host::PlayerHost>() {
                            host.arrange_usenet_outcomes(&app);
                        }
                    });
                }));
                unplayable
            })
            .clone()
    }

    /// `UsenetPlatform.clearAll`'s in-memory half: the stores were cleared; loaded copies go.
    pub(crate) fn forget_loaded_state(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    fn emit_status(&self) {
        let _ = self.app.emit(EVENT_USENET_INDEXER_STATUS, ());
    }

    /// `UsenetPlatform.search`: the built-in search of the active profile's sources.
    pub(crate) async fn search(
        &self,
        api: Arc<ApiState>,
        config: &UsenetSourceConfiguration,
        params: &UsenetSearchParams,
        emit: &mut (dyn FnMut(UsenetSearchUpdate) + Send),
    ) {
        let settings = crate::tmdb::load(&api);
        let api_key = settings
            .effective_api_key(crate::tmdb::bundled_api_key())
            .to_owned();
        let show_sizes = crate::api::load_stream_badge_settings(&api).show_file_size_badges;
        let templates = crate::debrid::load_settings(&api);
        let service = BuiltInUsenetService {
            client: self.client(),
            metadata: Arc::new(ShellMetadata {
                tmdb: api.tmdb.clone(),
                api_key,
            }),
            unplayable: Some(self.unplayable()),
            labels: Arc::new(localized_labels),
            stats: self.stats.clone(),
            catalog: Some(Arc::new(ShellCatalog {
                app: self.app.clone(),
                api: api.clone(),
            })),
            size_badges: Arc::new(move || show_sizes),
            stream_templates: Arc::new(move || Some(templates.clone())),
            clock_time: Arc::new(clock_time),
            now: Arc::new(now_ms),
            runtime: tauri::async_runtime::handle().inner().clone(),
        };
        // The engine is likely needed soon: start Go and its trust roots while the indexers answer.
        drop(self.sidecar().prewarm_for_sources());
        let before = self.client().status_revision();
        service.search(config, params, emit).await;
        if self.client().status_revision() != before {
            self.emit_status();
        }
    }
}

/// `UsenetPlatform.clockTime`: a short local time of day, such as 18:30.
pub(crate) fn clock_time(epoch_ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(epoch_ms)
        .single()
        .map(|at| at.format("%H:%M").to_string())
        .unwrap_or_default()
}

/// `localizedLabels`: the wording of results and failures. The shell has no string resources, so
/// each pattern is a `ui_text` marker whose arguments the search fills; the UI shows it translated.
fn localized_labels() -> UsenetLabels {
    use nuvio_core::ui_text::marker_with;
    UsenetLabels {
        indexer_paused: marker_with("usenet_indexer_search_paused", &["%1$s", "%2$s"]),
        indexer_failed: marker_with("usenet_indexer_search_failed", &["%1$s"]),
        size_season_share: marker_with("usenet_size_season_share", &["%1$s", "%2$s"]),
        size_pack_share: marker_with("usenet_size_pack_share", &["%1$s", "%2$s"]),
        size_season: marker_with("usenet_size_season", &["%1$s"]),
        size_pack: marker_with("usenet_size_pack", &["%1$s"]),
    }
}

// ---- TMDB (`UsenetMetadata.kt`) ----

struct ShellMetadata {
    tmdb: Arc<TmdbMetadataService>,
    api_key: String,
}

#[derive(Deserialize)]
struct TvDetails {
    name: Option<String>,
    original_name: Option<String>,
    first_air_date: Option<String>,
    last_air_date: Option<String>,
    origin_country: Option<Vec<String>>,
    vote_count: Option<i32>,
    seasons: Option<Vec<Season>>,
}

#[derive(Deserialize)]
struct Season {
    season_number: Option<i32>,
    episode_count: Option<i32>,
    air_date: Option<String>,
}

#[derive(Deserialize)]
struct SeasonDetails {
    episodes: Option<Vec<SeasonEpisode>>,
}

#[derive(Deserialize)]
struct SeasonEpisode {
    episode_number: Option<i32>,
    name: Option<String>,
    air_date: Option<String>,
}

#[derive(Deserialize)]
struct TvSearch {
    results: Option<Vec<TvSearchResult>>,
}

#[derive(Deserialize)]
struct TvSearchResult {
    id: i64,
    name: Option<String>,
    original_name: Option<String>,
    first_air_date: Option<String>,
    origin_country: Option<Vec<String>>,
    vote_count: Option<i32>,
}

#[derive(Deserialize)]
struct ExternalIds {
    tvdb_id: Option<i64>,
}

#[derive(Deserialize)]
struct MovieNames {
    title: Option<String>,
    original_title: Option<String>,
    release_date: Option<String>,
    alternative_titles: Option<AlternativeTitles>,
    translations: Option<Translations>,
}

#[derive(Deserialize)]
struct AlternativeTitles {
    titles: Option<Vec<NamedTitle>>,
}

#[derive(Deserialize)]
struct NamedTitle {
    title: Option<String>,
}

#[derive(Deserialize)]
struct Translations {
    translations: Option<Vec<Translation>>,
}

#[derive(Deserialize)]
struct Translation {
    data: Option<NamedTitle>,
}

/// `takeIf { it.isNotBlank() && !it.equals(title, ignoreCase = true) }`.
fn other_than(name: Option<String>, title: Option<&str>) -> Option<String> {
    name.filter(|name| {
        !name.trim().is_empty() && title.is_none_or(|title| name.to_lowercase() != title.to_lowercase())
    })
}

impl UsenetMetadataSource for ShellMetadata {
    fn title(
        &self,
        imdb_id: Option<String>,
        tmdb_id: Option<String>,
        video_id: String,
        series: bool,
        details: Option<UsenetSeriesDetails>,
    ) -> BoxFuture<'static, Result<UsenetTitleMetadata, String>> {
        let tmdb = self.tmdb.clone();
        let key = self.api_key.clone();
        async move {
            let ids = tmdb.ids();
            let kind = if series { "series" } else { "movie" };
            if series {
                let lookup = details.ok_or("TMDB id unavailable")?;
                let numeric = lookup.tmdb_id.parse::<i64>().ok();
                let imdb = match imdb_id {
                    Some(imdb) => Some(imdb),
                    None => match numeric {
                        Some(id) => ids.tmdb_to_imdb(&key, id, kind).await,
                        None => None,
                    },
                };
                let Some(numeric) = numeric else {
                    return Ok(UsenetTitleMetadata {
                        imdb_id: imdb,
                        tmdb_id: Some(lookup.tmdb_id),
                        ..Default::default()
                    });
                };
                let title = lookup.name.clone();
                // Other series of its name, asked for alongside its TVDB id.
                let same_title = async {
                    match &title {
                        Some(title) => ids
                            .fetch::<TvSearch>("search/tv", &key, &[("query", title.as_str())])
                            .await
                            .map(|found| {
                                found
                                    .results
                                    .unwrap_or_default()
                                    .into_iter()
                                    .map(|series| UsenetTitledSeries {
                                        tmdb_id: series.id.to_string(),
                                        name: series.name,
                                        original_name: series.original_name,
                                        year: series.first_air_date.as_deref().and_then(year_of),
                                        countries: series
                                            .origin_country
                                            .unwrap_or_default()
                                            .into_iter()
                                            .collect(),
                                        votes: series.vote_count.unwrap_or(0),
                                    })
                                    .collect()
                            }),
                        None => None,
                    }
                };
                let external_ids = format!("tv/{numeric}/external_ids");
                let tvdb = ids.fetch::<ExternalIds>(&external_ids, &key, &[]);
                let (same_title, tvdb) = futures::join!(same_title, tvdb);
                return Ok(UsenetTitleMetadata {
                    imdb_id: imdb,
                    tmdb_id: Some(lookup.tmdb_id.clone()),
                    tvdb_id: tvdb.and_then(|ids| ids.tvdb_id).map(|id| id.to_string()),
                    original_title: other_than(lookup.original_name.clone(), title.as_deref()),
                    title,
                    year: lookup.first_air_date.as_deref().and_then(year_of),
                    last_year: lookup.last_air_date.as_deref().and_then(year_of),
                    countries: lookup.countries.clone(),
                    votes: lookup.votes,
                    same_title_series: same_title,
                    other_titles: None,
                });
            }
            let id = match tmdb_id {
                Some(id) => Some(id),
                None => ids.ensure_tmdb_id(&key, &video_id, kind, None).await,
            };
            let numeric = id.as_deref().and_then(|id| id.parse::<i64>().ok());
            let imdb = match imdb_id {
                Some(imdb) => Some(imdb),
                None => match numeric {
                    Some(numeric) => ids.tmdb_to_imdb(&key, numeric, kind).await,
                    None => None,
                },
            };
            let Some(numeric) = numeric else {
                return Ok(UsenetTitleMetadata {
                    imdb_id: imdb,
                    tmdb_id: id,
                    ..Default::default()
                });
            };
            let movie = ids
                .fetch::<MovieNames>(
                    &format!("movie/{numeric}"),
                    &key,
                    &[("append_to_response", "alternative_titles,translations")],
                )
                .await;
            let title = movie.as_ref().and_then(|movie| movie.title.clone());
            // Unknown unless both lists came: the movie's own titles alone would turn away its
            // foreign releases.
            let others = movie.as_ref().and_then(|names| {
                let alternative = names.alternative_titles.as_ref()?.titles.as_ref()?;
                let translated = names.translations.as_ref()?.translations.as_ref()?;
                let mut all: Vec<String> = Vec::new();
                let titles = alternative.iter().filter_map(|title| title.title.clone()).chain(
                    translated
                        .iter()
                        .filter_map(|t| t.data.as_ref().and_then(|data| data.title.clone())),
                );
                for name in titles.filter(|name| !name.trim().is_empty()) {
                    if !all.contains(&name) {
                        all.push(name);
                    }
                }
                Some(all)
            });
            Ok(UsenetTitleMetadata {
                imdb_id: imdb,
                tmdb_id: id,
                original_title: other_than(
                    movie.as_ref().and_then(|movie| movie.original_title.clone()),
                    title.as_deref(),
                ),
                other_titles: others,
                year: movie
                    .as_ref()
                    .and_then(|movie| movie.release_date.as_deref())
                    .and_then(year_of),
                title,
                ..Default::default()
            })
        }
        .boxed()
    }

    fn series(
        &self,
        tmdb_id: Option<String>,
        video_id: String,
    ) -> BoxFuture<'static, Option<UsenetSeriesDetails>> {
        let tmdb = self.tmdb.clone();
        let key = self.api_key.clone();
        async move {
            let ids = tmdb.ids();
            let id = match tmdb_id {
                Some(id) => id,
                None => ids.ensure_tmdb_id(&key, &video_id, "series", None).await?,
            };
            let details = match id.parse::<i64>() {
                Ok(numeric) => ids.fetch::<TvDetails>(&format!("tv/{numeric}"), &key, &[]).await,
                Err(_) => None,
            };
            let Some(details) = details else {
                return Some(UsenetSeriesDetails {
                    tmdb_id: id,
                    ..Default::default()
                });
            };
            Some(UsenetSeriesDetails {
                tmdb_id: id,
                name: details.name,
                original_name: details.original_name,
                first_air_date: details.first_air_date,
                last_air_date: details.last_air_date,
                countries: details
                    .origin_country
                    .unwrap_or_default()
                    .into_iter()
                    .collect::<BTreeSet<_>>(),
                votes: details.vote_count,
                seasons: details
                    .seasons
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|season| {
                        season.season_number.map(|number| UsenetSeasonSummary {
                            number,
                            episodes: season.episode_count,
                            air_date: season.air_date,
                        })
                    })
                    .collect(),
            })
        }
        .boxed()
    }

    fn episode(
        &self,
        tmdb_id: String,
        season: i32,
        episode: i32,
    ) -> BoxFuture<'static, Option<UsenetEpisodeSummary>> {
        let tmdb = self.tmdb.clone();
        let key = self.api_key.clone();
        async move {
            let id = tmdb_id.parse::<i64>().ok()?;
            tmdb.ids()
                .fetch::<SeasonDetails>(&format!("tv/{id}/season/{season}"), &key, &[])
                .await?
                .episodes?
                .into_iter()
                .find(|found| found.episode_number == Some(episode))
                .map(|found| UsenetEpisodeSummary {
                    air_date: found.air_date,
                    name: found.name,
                })
        }
        .boxed()
    }
}

// ---- Metas and Simkl (`AppUsenetCatalogSource`) ----

struct ShellCatalog {
    app: AppHandle,
    api: Arc<ApiState>,
}

impl UsenetCatalogSource for ShellCatalog {
    fn held_meta(&self, content_type: String, id: String) -> BoxFuture<'static, Option<MetaDetails>> {
        let meta = self.api.cached_meta(&content_type, &id);
        async move { meta }.boxed()
    }

    fn fetched_meta(&self, content_type: String, id: String) -> BoxFuture<'static, Option<MetaDetails>> {
        let api = self.api.clone();
        async move { crate::api::fetch_meta(&api, &content_type, &id).await.ok() }.boxed()
    }

    fn simkl_ids(&self, source: String, id: String) -> BoxFuture<'static, Option<SimklIds>> {
        let app = self.app.clone();
        let api = self.api.clone();
        async move {
            let ids = app
                .state::<crate::skip_segments::SkipSegments>()
                .simkl_ids(&api, &source, &id)
                .await?;
            Some(SimklIds {
                simkl_id: ids.simkl_id,
                kind: ids.kind,
                imdb: ids.imdb,
            })
        }
        .boxed()
    }

    fn simkl_episodes(&self, simkl_id: i64, kind: String) -> BoxFuture<'static, Vec<SimklEpisodeMapping>> {
        let app = self.app.clone();
        let api = self.api.clone();
        async move {
            app.state::<crate::skip_segments::SkipSegments>()
                .simkl_episodes(&api, simkl_id, &kind)
                .await
                .into_iter()
                .map(|mapping| SimklEpisodeMapping {
                    anime_episode: mapping.anime_episode,
                    tvdb_season: Some(mapping.tvdb_season),
                    tvdb_episode: Some(mapping.tvdb_episode),
                })
                .collect()
        }
        .boxed()
    }
}

// ---- Commands ----

/// `UsenetPlatform.indexerStatus` for each indexer of the active profile, by id.
#[tauri::command]
pub async fn usenet_indexer_statuses(
    shell: State<'_, Shell>,
) -> Result<HashMap<String, UsenetIndexerStatus>, String> {
    let api = shell.active().ok_or("No active account")?;
    let client = platform()?.client();
    Ok(crate::usenet::sources(&api)
        .indexers
        .iter()
        .map(|indexer| (indexer.id.clone(), client.status(indexer)))
        .collect())
}

/// `UsenetPlatform.testProvider`: a connection and sign-in as playback makes them.
#[tauri::command]
pub async fn usenet_test_provider(
    provider: UsenetProvider,
    allow_private_network: bool,
) -> Result<UsenetProviderTestResult, String> {
    if !crate::usenet::is_supported() {
        return Err("Usenet is not available on this computer".into());
    }
    if provider.validate().is_err() {
        return Ok(UsenetProviderTestResult::Invalid);
    }
    crate::usenet::hide_from_log(std::slice::from_ref(&provider), &[]);
    let tester = platform()?.tester.clone();
    tauri::async_runtime::spawn_blocking(move || tester.test(&provider, allow_private_network))
        .await
        .map_err(|_| "The provider test stopped".to_owned())
}

/// A tuning run reported progress; the payload is a [`TuneProgressEvent`].
pub const EVENT_USENET_TUNE_PROGRESS: &str = "usenet-tune-progress";

/// One run's progress, by the id the dialog gave the run. Numbers and categories only.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TuneProgressEvent {
    pub run: u64,
    pub progress: TuneProgress,
}

/// The tuning run in progress and its stop, so Stop, closing the dialog or a new run ends it
/// (cancelling the dialog's coroutine upstream).
#[derive(Default)]
struct TuneRuns {
    current: Option<(u64, TuneCancel)>,
    /// Runs stopped before the backend saw them start, so they never run.
    stopped_early: Vec<u64>,
}

static TUNE_RUNS: std::sync::Mutex<TuneRuns> = std::sync::Mutex::new(TuneRuns {
    current: None,
    stopped_early: Vec::new(),
});

fn tune_runs() -> std::sync::MutexGuard<'static, TuneRuns> {
    TUNE_RUNS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `UsenetPlatform.tuneProvider` as `ProviderTuneDialog` starts it: measures the saved provider
/// `provider_id` of the active profile. The webview names the provider and the backend reads its
/// stored credentials (RUS-04), and the engine settings give the private-network policy and the
/// pipeline of the chosen profile, so the measurement matches playback. `None` when the run was
/// stopped. A new run stops the previous one, which still signs out before the new one starts.
#[tauri::command]
pub async fn usenet_tune_provider(
    app: AppHandle,
    shell: State<'_, Shell>,
    provider_id: String,
    run: u64,
) -> Result<Option<TuneOutcome>, String> {
    let api = shell.active().ok_or("No active account")?;
    if !crate::usenet::is_supported() {
        return Err("Usenet is not available on this computer".into());
    }
    let provider = crate::usenet::sources(&api)
        .providers
        .into_iter()
        .find(|provider| provider.id == provider_id)
        .ok_or("The provider is not saved")?;
    if provider.validate().is_err() {
        return Ok(Some(TuneOutcome::Failed {
            reason: TuneFailure::Connect,
            connect: Some(UsenetProviderTestResult::Invalid),
        }));
    }
    let engine = crate::usenet::engine_settings(&api);
    // The engine's pipeline for the chosen profile (`ProviderTuneDialog.start`).
    let pipeline = if engine.profile == UsenetConfiguration::PROFILE_LOW_MEMORY {
        2
    } else {
        4
    };
    let tuner = platform()?.tuner.clone();
    let cancel = TuneCancel::new();
    {
        let mut runs = tune_runs();
        if let Some(index) = runs.stopped_early.iter().position(|id| *id == run) {
            runs.stopped_early.remove(index);
            return Ok(None);
        }
        if let Some((_, previous)) = runs.current.replace((run, cancel.clone())) {
            previous.cancel();
        }
    }
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        tuner.tune(
            &provider,
            engine.allow_private_network,
            pipeline,
            &cancel,
            &|progress| {
                let _ = app.emit(EVENT_USENET_TUNE_PROGRESS, TuneProgressEvent { run, progress });
            },
        )
    })
    .await;
    {
        let mut runs = tune_runs();
        if runs.current.as_ref().is_some_and(|(id, _)| *id == run) {
            runs.current = None;
        }
    }
    outcome.map_err(|_| "The provider tuning stopped".to_owned())
}

/// Stops the tuning run `run` (`ProviderTuneDialog.stop`); it signs every connection out before
/// [`usenet_tune_provider`] returns.
#[tauri::command]
pub fn usenet_tune_stop(run: u64) {
    let mut runs = tune_runs();
    match runs.current.as_ref() {
        Some((id, cancel)) if *id == run => cancel.cancel(),
        _ => {
            runs.stopped_early.push(run);
            // Only a run that is about to start can be waiting here; older ids are forgotten.
            let excess = runs.stopped_early.len().saturating_sub(8);
            runs.stopped_early.drain(..excess);
        }
    }
}

/// `UsenetPlatform.testIndexer`: a live capabilities request and a one-result search; false on any
/// failure.
#[tauri::command]
pub async fn usenet_test_indexer(indexer: UsenetIndexer) -> Result<bool, String> {
    if !crate::usenet::is_supported() {
        return Err("Usenet is not available on this computer".into());
    }
    if indexer.validate().is_err() {
        return Ok(false);
    }
    crate::usenet::hide_from_log(&[], std::slice::from_ref(&indexer));
    let platform = platform()?;
    let passed = platform.client().verify(&indexer).await.is_ok();
    platform.emit_status();
    Ok(passed)
}

/// `UsenetPlayback.prepare`: opens a Usenet release in the engine for the active profile. The error
/// is the engine's classified failure, which the screen words (`failureMessage`). A built-in
/// release comes from and goes back to the webview without credentials (RUS-04).
#[tauri::command]
pub async fn usenet_prepare(
    shell: State<'_, Shell>,
    stream: StreamItem,
    season: Option<i32>,
    episode: Option<i32>,
) -> Result<StreamItem, UsenetPlaybackError> {
    let unavailable = || UsenetPlaybackError {
        message: "Usenet is not available on this computer".into(),
        failure: None,
        scope: nuvio_engines::usenet::error::UsenetFailureScope::Engine,
    };
    let api = shell.active().ok_or_else(unavailable)?;
    if !crate::usenet::is_supported() {
        return Err(unavailable());
    }
    let sources = crate::usenet::sources(&api);
    let stream = crate::usenet::release_from_webview(stream, &sources);
    platform()
        .map_err(|_| unavailable())?
        .prepare(&stream, season, episode, api.profile())
        .await
        .map(|prepared| crate::usenet::release_for_webview(prepared, &sources))
}

/// `UsenetStartupReport.parse(UsenetPlayback.lastStartupReport)`: the last startup's timings on
/// this device, or nothing before the first Usenet stream started.
#[tauri::command]
pub fn usenet_startup_report(shell: State<'_, Shell>) -> Option<UsenetStartupReport> {
    let api = shell.active()?;
    let report = api
        .store_get(&store_key(STARTUP_REPORTS_STORE, STARTUP_REPORT_KEY))
        .ok()
        .flatten()?;
    UsenetStartupReport::parse(&report)
}

/// `UsenetStatsSnapshot`: what the statistics page shows, by source id, for the chosen filters;
/// with the bars that compare the sources (`statsBars`).
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsenetStatsSnapshot {
    period: StatsPeriod,
    content: StatsContent,
    indexers: HashMap<String, IndexerStatsUi>,
    providers: HashMap<String, ProviderStatsUi>,
    played_bars: Vec<StatsBar>,
    grab_bars: Vec<StatsBar>,
    served_bars: Vec<StatsBar>,
}

/// `UsenetPlatform.stats` for the active profile's sources.
#[tauri::command]
pub async fn usenet_stats(shell: State<'_, Shell>) -> Result<UsenetStatsSnapshot, String> {
    let api = shell.active().ok_or("No active account")?;
    if !crate::usenet::is_supported() {
        return Ok(UsenetStatsSnapshot::default());
    }
    let platform = platform()?;
    let sources = crate::usenet::sources(&api);
    tauri::async_runtime::spawn_blocking(move || {
        let stats = platform.source_stats();
        stats.load();
        stats.flush();
        let period = stats.period();
        let content = stats.content();
        let indexers: HashMap<String, IndexerStatsUi> = sources
            .indexers
            .iter()
            .map(|indexer| {
                (
                    indexer.id.clone(),
                    IndexerStatsUi::new(
                        stats.indexer(&indexer.id, period, content),
                        stats.indexer_today(&indexer.id, content),
                        stats.indexer_since(&indexer.id),
                    ),
                )
            })
            .collect();
        let providers: HashMap<String, ProviderStatsUi> = sources
            .providers
            .iter()
            .map(|provider| {
                (
                    provider.id.clone(),
                    ProviderStatsUi::new(
                        stats.provider(&provider.id, period, content),
                        stats.provider_since(&provider.id),
                    ),
                )
            })
            .collect();
        let indexer_bars = |value: &dyn Fn(&IndexerStatsUi) -> i64| {
            stats_bars(
                sources
                    .indexers
                    .iter()
                    .map(|indexer| StatsBarSource {
                        id: indexer.id.clone(),
                        name: indexer.name.clone(),
                        value: indexers.get(&indexer.id).map_or(0, value),
                    })
                    .collect(),
            )
        };
        let played_bars = indexer_bars(&|it| it.counts.map_or(0, |counts| i64::from(counts.played)));
        let grab_bars = indexer_bars(&|it| it.counts.map_or(0, |counts| i64::from(counts.grabs)));
        let served_bars = stats_bars(
            sources
                .providers
                .iter()
                .map(|provider| StatsBarSource {
                    id: provider.id.clone(),
                    name: provider.name.clone(),
                    value: providers
                        .get(&provider.id)
                        .and_then(|it| it.counts)
                        .map_or(0, |counts| counts.articles),
                })
                .collect(),
        );
        UsenetStatsSnapshot {
            period,
            content,
            indexers,
            providers,
            played_bars,
            grab_bars,
            served_bars,
        }
    })
    .await
    .map_err(|_| "The statistics could not be read".to_owned())
}

/// `UsenetPlatform.setStatsPeriod`.
#[tauri::command]
pub fn usenet_set_stats_period(period: StatsPeriod) {
    if crate::usenet::is_supported()
        && let Some(platform) = shared()
    {
        platform.source_stats().set_period(period);
    }
}

/// `UsenetPlatform.setStatsContent`.
#[tauri::command]
pub fn usenet_set_stats_content(content: StatsContent) {
    if crate::usenet::is_supported()
        && let Some(platform) = shared()
    {
        platform.source_stats().set_content(content);
    }
}

/// `UsenetPlatform.resetStats`.
#[tauri::command]
pub fn usenet_reset_stats() {
    if crate::usenet::is_supported()
        && let Some(platform) = shared()
    {
        platform.source_stats().reset();
    }
}

/// `StreamRankingEditing.startingDraft` for the active profile's sources: what the sorting editor
/// opens with.
#[tauri::command]
pub fn usenet_ranking_draft(shell: State<'_, Shell>) -> Result<StreamRankingProfile, String> {
    let api = shell.active().ok_or("No active account")?;
    let sources = crate::usenet::sources(&api);
    Ok(ranking_editing::starting_draft(&sources.ranking, sources.sort))
}

/// `UsenetPlatform.previewRanking` of the editor's preview lines (`parseSamples`). Indexer names
/// sort by their priority, as the indexers of real results do; equal priorities tie.
#[tauri::command]
pub fn usenet_preview_ranking(
    shell: State<'_, Shell>,
    profile: StreamRankingProfile,
    samples: String,
    media_type: String,
) -> Result<RankingPreview, String> {
    let api = shell.active().ok_or("No active account")?;
    let samples = ranking_editing::parse_samples(&samples)?;
    let mut indexer_order: HashMap<String, i32> = HashMap::new();
    for indexer in crate::usenet::sources(&api).indexers {
        let order = indexer_order
            .entry(indexer.name.to_lowercase())
            .or_insert(indexer.priority);
        *order = (*order).min(indexer.priority);
    }
    ranking_editing::preview(&profile, &samples, &media_type, &indexer_order, now_ms())
}

/// `StreamRankingEditing.exportJson`: NuvioTV's file format.
#[tauri::command]
pub fn usenet_export_ranking(profile: StreamRankingProfile) -> String {
    ranking_editing::export_json(&profile)
}

/// `StreamRankingEditing.importJson`: the profile, or why the text is not one.
#[tauri::command]
pub fn usenet_import_ranking(text: String) -> Result<StreamRankingProfile, String> {
    ranking_editing::import_json(&text)
}

/// `UsenetPlayback.rememberForReuse`: keeps the built-in release `listed` for Reuse Last Link: its
/// NZB without the indexer key, never the engine link, which ends with its session. Addon releases
/// are not kept, since their providers come from the addon.
#[tauri::command]
pub fn usenet_remember_for_reuse(
    state: ActiveApi,
    target: LinkCacheTarget,
    listed: StreamItem,
) -> Result<(), String> {
    if !crate::usenet::is_supported() || listed.addon_id != BUILT_IN_USENET_GROUP_ID {
        return Ok(());
    }
    let Some(nzb_url) = listed.nzb_url.as_deref().filter(|it| !it.trim().is_empty()) else {
        return Ok(());
    };
    let sources = crate::usenet::sources(&state);
    // The webview's copy names the indexer instead of its key (RUS-04); either form is kept the same.
    let nzb_url = kept_links::with_api_keys(nzb_url, &sources).unwrap_or_else(|| nzb_url.to_owned());
    let entry = CachedStreamLink {
        url: String::new(),
        stream_name: listed.label().to_owned(),
        addon_name: listed.addon_name.clone(),
        addon_id: listed.addon_id.clone(),
        video_size: listed.behavior_hints.video_size,
        binge_group: listed.behavior_hints.binge_group.clone(),
        nzb_url: Some(kept_links::without_api_keys(&nzb_url, &sources)),
        release_title: listed.title.clone(),
        published_at: listed.published_at,
        usenet_season: listed.usenet_season,
        usenet_episode: listed.usenet_episode,
        ..CachedStreamLink::default()
    };
    crate::stream_auto_play::save_link(&state, &target, entry)
}

/// `UsenetPlayback.restoreForReuse`: the release `cached` keeps, ready to open with today's
/// sources; `None` when it cannot or failed since.
#[tauri::command]
pub fn usenet_restore_for_reuse(
    state: ActiveApi,
    cached: CachedStreamLink,
    series: bool,
) -> Option<StreamItem> {
    if !crate::usenet::is_supported() {
        return None;
    }
    let nzb_url = cached.nzb_url.as_deref().filter(|it| !it.trim().is_empty())?;
    let platform = shared()?;
    let config = crate::usenet::sources(&state);
    let restored = service::restored_stream(
        nzb_url,
        &cached.stream_name,
        cached.release_title.as_deref(),
        cached.video_size,
        cached.published_at,
        &config,
        series,
        BUILT_IN_USENET_GROUP_NAME,
        BUILT_IN_USENET_GROUP_ID,
    )
    .filter(|stream| !platform.unplayable().contains_stream(stream))?;
    // No search lists it: its download and playback count for the indexer its link names.
    if let Some(indexer) = kept_links::indexer_of(nzb_url, &config) {
        let kind = if series {
            ContentKind::Show
        } else {
            ContentKind::Movie
        };
        platform.stats.remember(
            &restored.nzb_url.iter().cloned().collect::<Vec<_>>(),
            &indexer.id,
            Some(kind),
        );
    }
    // Its file in a pack is picked by the numbering it was searched by, as when it was listed.
    let restored = StreamItem {
        usenet_season: cached.usenet_season,
        usenet_episode: cached.usenet_episode,
        ..restored
    };
    Some(crate::usenet::release_for_webview(restored, &config))
}

/// `UsenetPlayback.arrangeOutcomes` of a shown group: the built-in group labelled and ordered again
/// by how its releases last went; other groups come back as they are. Built-in releases come from
/// and go back to the webview without credentials, and the outcomes match the complete releases
/// (RUS-04).
#[tauri::command]
pub fn usenet_arrange_outcomes(
    shell: State<'_, Shell>,
    addon_id: String,
    streams: Vec<StreamItem>,
) -> Vec<StreamItem> {
    let Some(api) = shell.active() else {
        return streams;
    };
    let streams = crate::usenet::releases_from_webview(&api, streams);
    crate::usenet::releases_for_webview(&api, crate::usenet::arrange_outcomes(&addon_id, streams))
}

/// `UsenetPlayback.prefetchFirst`: with prefetching on, opens the first Usenet release of
/// `streams` that is not marked unavailable, so its Play starts from an open session. `owner` is
/// the screen showing them.
#[tauri::command]
pub async fn usenet_prefetch_first(
    shell: State<'_, Shell>,
    owner: String,
    streams: Vec<StreamItem>,
    season: Option<i32>,
    episode: Option<i32>,
) -> Result<(), String> {
    let Some(api) = shell.active() else {
        return Ok(());
    };
    if !crate::usenet::is_supported() || !crate::usenet::engine_settings(&api).prefetch_results {
        return Ok(());
    }
    let Some(first) = streams.into_iter().find(|stream| {
        stream.is_usenet() && !nuvio_core::stream_auto_play::is_marked_usenet_unavailable(stream)
    }) else {
        return Ok(());
    };
    // The webview's copy has no credentials (RUS-04): the same release Play will open.
    let first = crate::usenet::release_from_webview(first, &crate::usenet::sources(&api));
    if let Some(platform) = shared() {
        platform
            .sidecar()
            .prefetch(&owner, first, season, episode, Some(api.profile()));
    }
    Ok(())
}

/// `UsenetPlayback.cancelPrefetch`: the screen `owner` closed or chose something else.
#[tauri::command]
pub async fn usenet_cancel_prefetch(owner: String) -> Result<(), String> {
    if crate::usenet::is_supported()
        && let Some(platform) = shared()
        && platform.sidecar.get().is_some()
    {
        drop(platform.sidecar().cancel_prefetch(Some(&owner)));
    }
    Ok(())
}

/// `usenet-fallback-attempt`: automatic fallback moves on to the next shown release.
pub const EVENT_USENET_FALLBACK_ATTEMPT: &str = "usenet-fallback-attempt";

/// One `onNextAttempt` of `prepareWithFallback`, for the screen that asked (`request_id`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct FallbackAttempt {
    request_id: String,
    attempt: i32,
    reason: Option<FallbackReason>,
}

/// What `prepareWithFallback` opened: the prepared stream and the listed release it came from
/// (`session.current`, which fallback may have chosen in place of the selected one).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsenetFallbackPrepared {
    prepared: StreamItem,
    current: StreamItem,
}

/// `UsenetPlayback.fallbackSession` + `prepareWithFallback`: opens `stream` in the engine and,
/// with Automatic Usenet fallback on, the following Usenet releases of `shown` (the order the
/// user sees) until one opens. Each following attempt is announced with
/// `usenet-fallback-attempt`.
#[tauri::command]
pub async fn usenet_prepare_with_fallback(
    app: AppHandle,
    shell: State<'_, Shell>,
    request_id: String,
    stream: StreamItem,
    shown: Vec<StreamItem>,
    season: Option<i32>,
    episode: Option<i32>,
) -> Result<UsenetFallbackPrepared, UsenetFallbackFailure> {
    let api = shell.active().ok_or_else(unavailable_failure)?;
    // The webview's releases have no credentials (RUS-04): complete them for the engine and the
    // fallback session the player takes over, and send back only the webview's form.
    let sources = crate::usenet::sources(&api);
    let stream = crate::usenet::release_from_webview(stream, &sources);
    let shown = crate::usenet::releases_from_webview(&api, shown);
    let opened = prepare_with_fallback(api, stream, &shown, season, episode, |attempt, reason| {
        let _ = app.emit(
            EVENT_USENET_FALLBACK_ATTEMPT,
            FallbackAttempt {
                request_id: request_id.clone(),
                attempt,
                reason,
            },
        );
    })
    .await?;
    Ok(UsenetFallbackPrepared {
        prepared: crate::usenet::release_for_webview(opened.prepared, &sources),
        current: crate::usenet::release_for_webview(opened.current, &sources),
    })
}

fn unavailable_failure() -> UsenetFallbackFailure {
    UsenetFallbackFailure {
        error: UsenetPlaybackError {
            message: "Usenet is not available on this computer".into(),
            failure: None,
            scope: nuvio_engines::usenet::error::UsenetFailureScope::Engine,
        },
        exhausted: false,
        last_failure: None,
        budget_exhausted: false,
    }
}

/// The body of `usenet_prepare_with_fallback`, for the Streams screen and the player.
pub(crate) async fn prepare_with_fallback(
    api: Arc<ApiState>,
    stream: StreamItem,
    shown: &[StreamItem],
    season: Option<i32>,
    episode: Option<i32>,
    on_attempt: impl FnMut(i32, Option<FallbackReason>),
) -> Result<UsenetFallbackPrepared, UsenetFallbackFailure> {
    if !crate::usenet::is_supported() {
        return Err(unavailable_failure());
    }
    let platform = platform().map_err(|_| unavailable_failure())?;
    let settings = crate::usenet::engine_settings(&api);
    let enabled_api = api.clone();
    let mut session = UsenetFallbackSession::new(
        stream.clone(),
        shown,
        settings.fallback_max_attempts,
        Arc::new(now_ms),
        Arc::new(move || {
            crate::usenet::is_supported() && crate::usenet::engine_settings(&enabled_api).fallback_enabled
        }),
        Arc::new(nuvio_core::stream_auto_play::is_marked_usenet_unavailable),
    );
    let profile = api.profile();
    let prepared =
        fallback::prepare_with_fallback(&mut session, &stream, on_attempt, |candidate: StreamItem| {
            let platform = platform.clone();
            async move { platform.prepare(&candidate, season, episode, profile).await }
        })
        .await?;
    let current = session.current.clone();
    // The player that plays it takes the session over, so a release that fails there falls back too.
    platform.put_fallback(prepared.url.as_deref(), session);
    Ok(UsenetFallbackPrepared { prepared, current })
}

/// What the player tells about a Usenet release it opens (`NuvioToastController.show` in
/// `prepareUsenetForPlayer`); the main window words it.
pub const EVENT_USENET_TOAST: &str = "usenet-toast";

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum UsenetToast {
    Attempt {
        attempt: i32,
        reason: Option<FallbackReason>,
    },
    Failure {
        failure: UsenetFallbackFailure,
    },
}

/// `prepareUsenetForPlayer`: opens a Usenet `stream` picked in the player. With Automatic Usenet
/// fallback on, a release that fails gives way to the next one in `shown`, the list it was picked
/// from. `None` when nothing opened; the toast says why.
pub(crate) async fn prepare_for_player(
    app: &AppHandle,
    api: Arc<ApiState>,
    stream: StreamItem,
    shown: &[StreamItem],
    season: Option<i32>,
    episode: Option<i32>,
) -> Option<StreamItem> {
    let result = prepare_with_fallback(api, stream, shown, season, episode, |attempt, reason| {
        let _ = app.emit(EVENT_USENET_TOAST, UsenetToast::Attempt { attempt, reason });
    })
    .await;
    match result {
        Ok(opened) => Some(opened.prepared),
        Err(failure) => {
            let _ = app.emit(EVENT_USENET_TOAST, UsenetToast::Failure { failure });
            None
        }
    }
}

/// `UsenetPlayback.failureKind` for a player that cannot read response headers: libmpv only
/// reports that the engine URL failed, so the engine is asked again. A session that failed for
/// good answers every later request with 410 and its `X-Usenet-Failure` kind.
pub(crate) async fn probe_failure_kind(url: &str) -> Option<String> {
    if !engine_urls::is_session(url) {
        return None;
    }
    let client = nuvio_engines::usenet::newznab::client::usenet_http_client(
        std::time::Duration::from_secs(3),
        std::time::Duration::from_secs(3),
    );
    let response = client.head(url).send().await.ok()?;
    response
        .headers()
        .get("X-Usenet-Failure")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|kind| !kind.is_empty())
        .map(str::to_owned)
}

/// What the in-player Usenet fallback did after the release playing at a URL failed for good.
pub(crate) enum PlayerFallback {
    /// No session owns that playback, or it cannot go on: the usual error handling applies.
    NotApplicable,
    /// The next release opened.
    Next(Box<StreamItem>),
    /// No other release opened (`exhaustedMessage`).
    Exhausted(UsenetFallbackFailure),
}

/// `tryNextUsenetReleaseAfterError`'s preparation: the next release of the automatic Usenet
/// fallback that played `failed_url`, each attempt told as a toast.
pub(crate) async fn next_release_after_playback_failure(
    app: &AppHandle,
    api: &ApiState,
    failed_url: &str,
    season: Option<i32>,
    episode: Option<i32>,
) -> PlayerFallback {
    let Some(platform) = shared() else {
        return PlayerFallback::NotApplicable;
    };
    if !platform.failed_for_good(failed_url) {
        return PlayerFallback::NotApplicable;
    }
    let Some(mut session) = platform.take_fallback(failed_url) else {
        return PlayerFallback::NotApplicable;
    };
    if !session.can_fallback_from(Some(failed_url)) {
        return PlayerFallback::NotApplicable;
    }
    session.playback_failed();
    let profile = api.profile();
    let resolver = platform.clone();
    let next = session
        .resolve_next(
            |attempt, reason| {
                let _ = app.emit(EVENT_USENET_TOAST, UsenetToast::Attempt { attempt, reason });
            },
            |candidate: StreamItem| {
                let platform = resolver.clone();
                async move { platform.prepare(&candidate, season, episode, profile).await }
            },
        )
        .await;
    match next {
        Some(next) => {
            let url = next.url.clone();
            platform.put_fallback(url.as_deref(), session);
            PlayerFallback::Next(Box::new(next))
        }
        None => PlayerFallback::Exhausted(UsenetFallbackFailure {
            error: UsenetPlaybackError {
                message: String::new(),
                failure: None,
                scope: nuvio_engines::usenet::error::UsenetFailureScope::Source,
            },
            exhausted: true,
            last_failure: session.last_failure.clone(),
            budget_exhausted: session.budget_exhausted(),
        }),
    }
}

/// `UsenetPlayback.prepare` without fallback, for the player's automatic source fallback: `None`
/// when the release cannot open (the engine remembers a release that cannot play).
pub(crate) async fn prepare_quietly(
    api: &ApiState,
    stream: &StreamItem,
    season: Option<i32>,
    episode: Option<i32>,
) -> Option<StreamItem> {
    if !crate::usenet::is_supported() {
        return None;
    }
    shared()?
        .prepare(stream, season, episode, api.profile())
        .await
        .ok()
}

/// `UsenetPlayback.release` for a player the screen started and that never opened.
#[tauri::command]
pub fn usenet_release(url: Option<String>) {
    if let Some(platform) = shared() {
        platform.release(url.as_deref());
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    /// Stop names a run; the run it names stops, whether it already started or not.
    #[test]
    fn a_tuning_run_stops_by_its_id_even_before_it_starts() {
        let running = super::TuneCancel::new();
        super::tune_runs().current = Some((7, running.clone()));
        super::usenet_tune_stop(8);
        assert!(!running.is_cancelled());
        super::usenet_tune_stop(7);
        assert!(running.is_cancelled());
        assert!(super::tune_runs().stopped_early.contains(&8));
        for run in 100..120 {
            super::usenet_tune_stop(run);
        }
        let mut runs = super::tune_runs();
        assert_eq!(runs.stopped_early, (112..120).collect::<Vec<u64>>());
        runs.current = None;
        runs.stopped_early.clear();
    }

    /// A loopback "engine" that answers every request as a session that failed for good does.
    fn failed_session_engine(status: &'static str, header: Option<&'static str>) -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(1) {
                let mut stream = stream.unwrap();
                let mut buffer = [0u8; 1024];
                let _ = stream.read(&mut buffer);
                let header = header
                    .map(|kind| format!("X-Usenet-Failure: {kind}\r\n"))
                    .unwrap_or_default();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\n{header}Content-Length: 0\r\nConnection: close\r\n\r\n"
                );
            }
        });
        port
    }

    #[tokio::test]
    async fn the_engine_is_asked_for_its_verdict_on_a_failed_url() {
        let id = "ab".repeat(24);
        let gone = failed_session_engine("410 Gone", Some("missing-article"));
        nuvio_engines::usenet::engine_urls::remember(gone);
        let url = format!("http://127.0.0.1:{gone}/stream/{id}/video.mkv");
        assert_eq!(
            super::probe_failure_kind(&url).await.as_deref(),
            Some("missing-article")
        );

        let fine = failed_session_engine("206 Partial Content", None);
        nuvio_engines::usenet::engine_urls::remember(fine);
        let url = format!("http://127.0.0.1:{fine}/stream/{id}/video.mkv");
        assert_eq!(super::probe_failure_kind(&url).await, None);

        // Never another server: only the engine's session URLs are asked.
        assert_eq!(
            super::probe_failure_kind("http://127.0.0.1:9/elsewhere").await,
            None
        );
    }
}
