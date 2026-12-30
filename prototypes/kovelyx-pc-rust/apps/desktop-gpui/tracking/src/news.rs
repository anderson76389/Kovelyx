//! Built-in Usenet (`usenet*.rs`). Its engine, its indexers' limits and its counts are one for the
//! whole app, and serve the profile that is open.
use crate::{
    AppHandle, Host, Manager, Profile, host::Shell, usenet as repository, usenet_platform as platform,
};
use nuvio_core::{meta::MetaDetails, stream_auto_play::cache::CachedStreamLink, streams::StreamItem};
pub use nuvio_engines::usenet::fallback::{FallbackReason, UsenetFallbackFailure as OpenFailure};
pub use nuvio_engines::usenet::tuning::{TunePhase, TuneProgress};
use nuvio_engines::usenet::{
    model::{UsenetIndexer, UsenetProvider, UsenetSourceConfiguration},
    newznab::state::UsenetIndexerStatus,
    nntp::tester::UsenetProviderTestResult,
    ranking::{editing::RankingPreview, profile::StreamRankingProfile},
    service::UsenetGroup,
    source_stats::UsenetSourceStats,
    startup_report::UsenetStartupReport,
    tuning::{TuneOutcome, TuneReading},
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, PoisonError, RwLock},
};

/// Passes what happens on to the open profile.
#[derive(Default)]
struct Relay(RwLock<Option<Arc<dyn Host>>>);
impl Relay {
    fn now(&self) -> Option<Arc<dyn Host>> {
        self.0.read().unwrap_or_else(PoisonError::into_inner).clone()
    }
}
/// How far the last run of the tuner is, by its number.
static TUNING: Mutex<Option<(u64, TuneProgress)>> = Mutex::new(None);
/// `TuneProgressEvent`.
fn tuned(payload: &serde_json::Value) -> Option<(u64, TuneProgress)> {
    let now = payload.get("progress")?;
    let number = |of: &serde_json::Value, name: &str| {
        let number = of.get(name).and_then(serde_json::Value::as_i64);
        number.and_then(|number| i32::try_from(number).ok())
    };
    let reading = |one: &serde_json::Value| {
        Some(TuneReading {
            port: number(one, "port")?,
            tls: one.get("tls")?.as_bool()?,
            connections: number(one, "connections")?,
            mbps: one.get("mbps").and_then(serde_json::Value::as_f64).unwrap_or(0.),
        })
    };
    let progress = TuneProgress {
        phase: match now.get("phase")?.as_str()? {
            "LIMIT" => TunePhase::Limit,
            "PORT" => TunePhase::Port,
            _ => TunePhase::Connections,
        },
        connections: number(now, "connections")?,
        port: number(now, "port")?,
        tls: now.get("tls")?.as_bool()?,
        readings: now
            .get("readings")?
            .as_array()?
            .iter()
            .filter_map(reading)
            .collect(),
    };
    Some((payload.get("run")?.as_u64()?, progress))
}

struct Shared {
    app: AppHandle,
    relay: Arc<Relay>,
}
impl Host for Arc<Relay> {
    fn details(
        &self,
        kind: String,
        id: String,
    ) -> futures::future::BoxFuture<'static, Result<MetaDetails, String>> {
        match self.now() {
            Some(host) => host.details(kind, id),
            None => Box::pin(async { Err("No profile is open.".into()) }),
        }
    }
    fn event(&self, name: &str, payload: serde_json::Value) {
        if name == platform::EVENT_USENET_TUNE_PROGRESS {
            *TUNING.lock().unwrap_or_else(PoisonError::into_inner) = tuned(&payload);
        }
        if let Some(host) = self.now() {
            host.event(name, payload);
        }
    }
    fn cache_dir(&self) -> Option<PathBuf> {
        self.now()?.cache_dir()
    }
}
fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(|| {
        let relay = Arc::<Relay>::default();
        Shared {
            app: AppHandle::new(Arc::new(relay.clone())),
            relay,
        }
    })
}

/// Makes built-in Usenet available, where `engine` finds an engine. `cache` holds what it may
/// download again. Only the first call counts.
pub fn install_usenet(engine: impl Fn() -> Option<PathBuf> + Send + Sync + 'static, cache: PathBuf) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| platform::install(shared().app.clone(), Arc::new(engine), cache));
}

/// The app came to the front, or left it: the engine stops then, unless something plays.
pub fn usenet_in_front(front: bool) {
    if front {
        repository::on_app_foregrounded(&shared().app);
    } else {
        repository::on_app_backgrounded();
    }
}
/// Saves the counts and ends the engine, for when the app closes.
pub async fn end_usenet() {
    if let Some(platform) = platform::shared() {
        platform.source_stats().flush();
        if repository::is_supported() {
            platform.sidecar().shutdown().await;
        }
    }
}
/// Leaves the profile that closes, if it is still the one served.
pub(crate) fn leave(profile: &Profile) {
    let shell = shared().app.state::<Shell>();
    if shell
        .active()
        .is_some_and(|open| Arc::ptr_eq(&open, &profile.api))
    {
        shell.open(None);
        *shared().relay.0.write().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// Built-in Usenet for a profile.
pub struct Usenet<'a>(&'a Profile);
impl Profile {
    pub fn usenet(&self) -> Usenet<'_> {
        let shell = shared().app.state::<Shell>();
        if shell.active().is_none_or(|open| !Arc::ptr_eq(&open, &self.api)) {
            *shared().relay.0.write().unwrap_or_else(PoisonError::into_inner) = Some(self.api.host.clone());
            shell.open(Some(self.api.clone()));
        }
        Usenet(self)
    }
}

/// An opened release, and the listed one it came from: another one may have taken its place.
pub struct Opened {
    pub prepared: StreamItem,
    pub current: StreamItem,
}

/// What follows a release that broke while it played.
pub enum Broke {
    /// Where the next one is.
    Next(String),
    Over(OpenFailure),
    Nothing,
}

impl Usenet<'_> {
    /// `usenet_after_error`: the engine says why, and the automatic choice that played it goes on.
    pub async fn broke(&self, url: &str, (season, episode): (Option<i32>, Option<i32>)) -> Broke {
        let why = platform::probe_failure_kind(url).await;
        if let Some(platform) = platform::shared() {
            platform.on_playback_failure(url, why.as_deref());
        }
        if why.is_none() {
            return Broke::Nothing;
        }
        let app = &shared().app;
        match platform::next_release_after_playback_failure(app, &self.0.api, url, season, episode).await {
            platform::PlayerFallback::Next(next) => match next.url {
                Some(url) => Broke::Next(url),
                None => Broke::Nothing,
            },
            platform::PlayerFallback::Exhausted(failure) => Broke::Over(failure),
            platform::PlayerFallback::NotApplicable => Broke::Nothing,
        }
    }
    fn active(&self) -> crate::host::ActiveApi {
        crate::host::ActiveApi::from_shared(self.0.api.clone())
    }
    fn shell(&self) -> crate::State<'static, Shell> {
        shared().app.state()
    }
    pub fn supported(&self) -> bool {
        repository::is_supported()
    }
    /// The saved sources or the settings of the engine are different.
    pub fn saved(&self) {
        repository::on_profile_changed(&self.0.api);
        if self.supported()
            && let Some(platform) = platform::shared()
        {
            drop(platform.sidecar().settings_changed());
        }
    }

    /// `search_stream_source`: every update replaces the one before, and the last one is not
    /// loading any more.
    pub async fn search(
        &self,
        config: UsenetSourceConfiguration,
        (kind, video): (&str, &str),
        (season, episode): (Option<i32>, Option<i32>),
        title: &str,
        update: &mut (dyn FnMut(UsenetGroup) + Send),
    ) {
        let target = repository::UsenetStreamTarget {
            config,
            kind: kind.to_owned(),
            video_id: video.to_owned(),
            season,
            episode,
            content_id: Some(title.to_owned()),
        };
        repository::search_stream_source(self.0.api.clone(), target, update).await;
    }
    /// Opens a release and, where the user wants that, the ones shown after it until one opens.
    pub async fn open(
        &self,
        release: StreamItem,
        shown: &[StreamItem],
        (season, episode): (Option<i32>, Option<i32>),
        attempt: impl FnMut(i32, Option<FallbackReason>),
    ) -> Result<Opened, OpenFailure> {
        let api = self.0.api.clone();
        let opened = platform::prepare_with_fallback(api, release, shown, season, episode, attempt).await?;
        // Its fields are the module's own.
        let mut opened = serde_json::to_value(&opened).unwrap_or_default();
        let mut take = |field: &str| serde_json::from_value(opened[field].take()).unwrap_or_default();
        Ok(Opened {
            prepared: take("prepared"),
            current: take("current"),
        })
    }
    /// What Reuse Last Link keeps of a listed release: its address without the key of its indexer.
    pub fn kept(&self, listed: StreamItem) -> Option<CachedStreamLink> {
        let target = crate::stream_auto_play::LinkCacheTarget::default();
        platform::usenet_remember_for_reuse(self.active(), target.clone(), listed).ok()?;
        target.kept.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
    /// The release again, with today's sources. `None` when it cannot open, or failed since.
    pub fn restored(&self, kept: CachedStreamLink, series: bool) -> Option<StreamItem> {
        let release = platform::usenet_restore_for_reuse(self.active(), kept, series)?;
        let sources = repository::sources(&self.0.api);
        Some(repository::release_from_webview(release, &sources))
    }
    /// Opens the first of the listed releases ahead, where the user wants that.
    pub async fn open_ahead(
        &self,
        screen: &str,
        shown: Vec<StreamItem>,
        (season, episode): (Option<i32>, Option<i32>),
    ) {
        let _ =
            platform::usenet_prefetch_first(self.shell(), screen.to_owned(), shown, season, episode).await;
    }
    /// The screen that shows them is left, or plays something else.
    pub async fn forget_ahead(&self, screen: &str) {
        let _ = platform::usenet_cancel_prefetch(screen.to_owned()).await;
    }
    /// Labels and orders releases by how they went.
    pub fn arrange(&self, releases: Vec<StreamItem>) -> Vec<StreamItem> {
        repository::arrange_outcomes(nuvio_engines::usenet::streams::BUILT_IN_USENET_GROUP_ID, releases)
    }

    /// How each indexer answered last, and what it still allows today.
    pub async fn statuses(&self) -> HashMap<String, UsenetIndexerStatus> {
        platform::usenet_indexer_statuses(self.shell())
            .await
            .unwrap_or_default()
    }
    pub async fn test_provider(
        &self,
        provider: UsenetProvider,
        private_network: bool,
    ) -> Result<UsenetProviderTestResult, String> {
        platform::usenet_test_provider(provider, private_network).await
    }
    pub async fn test_indexer(&self, indexer: UsenetIndexer) -> Result<bool, String> {
        platform::usenet_test_indexer(indexer).await
    }
    /// Measures a saved provider. Nothing comes of a run that is stopped.
    pub async fn tune(&self, provider: &str, run: u64) -> Result<Option<TuneOutcome>, String> {
        platform::usenet_tune_provider(shared().app.clone(), self.shell(), provider.to_owned(), run).await
    }

    /// How `profile` sorts the lines of made-up releases, or what is wrong with either.
    pub fn preview_ranking(
        &self,
        profile: StreamRankingProfile,
        samples: String,
        kind: &str,
    ) -> Result<RankingPreview, String> {
        platform::usenet_preview_ranking(self.shell(), profile, samples, kind.to_owned())
    }

    /// The counts, for the statistics page.
    pub fn counts(&self) -> Option<Arc<UsenetSourceStats>> {
        let platform = platform::shared().filter(|_| self.supported())?;
        Some(platform.source_stats().clone())
    }
    /// How long the last release took to start, on this device.
    pub fn last_startup(&self) -> Option<UsenetStartupReport> {
        platform::usenet_startup_report(self.shell())
    }
}
/// How far `run` is.
pub fn tuning(run: u64) -> Option<TuneProgress> {
    let now = TUNING.lock().unwrap_or_else(PoisonError::into_inner);
    let of = |(known, progress): &(u64, TuneProgress)| (*known == run).then(|| progress.clone());
    now.as_ref().and_then(of)
}
pub fn stop_tuning(run: u64) {
    platform::usenet_tune_stop(run);
}

/// What became of an opened release: its first frame, a failure or its end.
pub fn usenet_plays(url: &str) {
    if let Some(platform) = platform::shared() {
        platform.on_first_frame(url);
    }
}
pub fn release_usenet(url: &str) {
    if let Some(platform) = platform::shared() {
        platform.release(Some(url));
    }
}
