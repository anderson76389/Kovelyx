//! Built-in Usenet. Searching, the engine and its settings are the release's own code
//! (`nuvio-gpui-tracking`); this file keeps what they found for the results on screen. Newznab
//! URLs, provider credentials and the engine's address never become UI data or an addon-supplied
//! playback directive.
use super::{
    Data, Result, err,
    stream_search::{Group, State},
};
use crate::locale_format::{Arg, spoken, spoken_text};
use nuvio_core::{
    meta::MetaDetails,
    paths::{HostOs, app_dir},
    stream_auto_play::cache::CachedStreamLink,
    streams::{StreamBehaviorHints, StreamItem},
};
use nuvio_engines::usenet::{
    engine_host::{engine_file_name, resolve_engine_binary},
    engine_urls,
    model::{UsenetConfiguration, UsenetSourceConfiguration},
    service::UsenetGroup,
    streams::{BUILT_IN_USENET_GROUP_ID, BUILT_IN_USENET_GROUP_NAME, can_search},
};
use nuvio_gpui_tracking::{Broke, FallbackReason, OpenFailure};
use nuvio_storage::Database;
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

pub(crate) mod measurements;

const SOURCE_PREFIX: &str = "gpui-usenet:";
/// One that was kept from the last time, and that no search has to list.
const KEPT_PREFIX: &str = "gpui-usenet:kept:";
const MAX_PENDING: usize = 160;
type Cache = Arc<Mutex<VecDeque<Candidate>>>;

/// Strictly profile-local in-memory mapping from display-only rows to private release records.
#[derive(Clone, Default)]
pub struct Access {
    engine: Option<PathBuf>,
    cache: Cache,
    ready: Arc<AtomicBool>,
    /// What is said while the next release is tried.
    attempt: Arc<Mutex<Option<String>>>,
    /// Opened in the place of a release that broke, for the row that played it.
    next: Arc<Mutex<Option<(StreamItem, Lease)>>>,
}
/// What there is after a release that broke while it played.
pub(crate) enum After {
    /// The next one is open, and the same row plays it.
    Next,
    /// No other one opened.
    Over(String),
    /// It is not one of an automatic choice, or its engine does not give up on it.
    Nothing,
}

#[derive(Clone)]
struct Candidate {
    display: StreamItem,
    media: String,
    video: String,
    config: Arc<UsenetSourceConfiguration>,
    release: StreamItem,
}
impl Candidate {
    fn is_kept(&self) -> bool {
        let token = self.display.stream_type.as_deref();
        token.is_some_and(|token| token.starts_with(KEPT_PREFIX))
    }
    /// `row` stands for it. Its badges may have changed since: they are matched and arranged later.
    fn is(&self, row: &StreamItem) -> bool {
        let badges = self.display.badges.clone();
        self.display.stream_type == row.stream_type
            && self.display
                == StreamItem {
                    badges,
                    ..row.clone()
                }
    }
}

/// The built-in search for one title, with the sources it was set up with.
pub(super) struct StreamTarget {
    config: Arc<UsenetSourceConfiguration>,
    video: String,
    season: Option<i32>,
    episode: Option<i32>,
}
impl StreamTarget {
    /// Changes with any source setting, so a held search for an older setup is not reused.
    pub(super) fn configuration_key(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        serde_json::to_string(&self.config)
            .unwrap_or_default()
            .hash(&mut hasher);
        format!("usenet:{:x}", hasher.finish())
    }
    /// The addons listed above built-in Usenet, by manifest URL.
    pub(super) fn addons_above(&self) -> Option<&[String]> {
        self.config.addons_above.as_deref()
    }
}

/// An opened release. Its session ends with it.
pub struct Lease {
    pub url: String,
    /// What Reuse Last Link keeps of it.
    pub kept: Option<CachedStreamLink>,
}
impl Drop for Lease {
    fn drop(&mut self) {
        nuvio_gpui_tracking::release_usenet(&self.url);
    }
}
impl Lease {
    pub fn first_frame(&self) {
        nuvio_gpui_tracking::usenet_plays(&self.url);
    }
}

/// `failureExplanation` and `failureMessage`: what to tell about a release that did not open.
fn failure_text(failure: &OpenFailure) -> String {
    let explained = |kind: Option<&str>| {
        Some(match kind? {
            "missing-article" | "hole-limit" => "usenet_error_missing_parts",
            "invalid-article" => "usenet_error_damaged_parts",
            "provider-authentication" => "usenet_error_provider_login",
            "provider-quota" => "usenet_error_provider_quota",
            "blank-content" => "usenet_error_empty_release",
            _ => return None,
        })
    };
    let one =
        |error: &nuvio_engines::usenet::error::UsenetPlaybackError| match explained(error.failure.as_deref())
        {
            Some(key) => spoken_text(key, &[]),
            None => spoken_text("usenet_failed", &[Arg::Text(&spoken(&error.message))]),
        };
    if explained(failure.error.failure.as_deref()).is_some() || !failure.exhausted {
        return one(&failure.error);
    }
    let last = match &failure.last_failure {
        Some(last) => Some(one(last)),
        None if failure.budget_exhausted => Some(spoken_text("usenet_preparation_budget_exhausted", &[])),
        None => None,
    };
    let said = std::iter::once(spoken_text("usenet_fallback_exhausted", &[])).chain(last);
    said.collect::<Vec<_>>().join("\n")
}
/// `nextReleaseMessage`.
fn attempt_text(attempt: i32, reason: Option<&FallbackReason>) -> String {
    let why = reason.map_or_else(String::new, |reason| match (&reason.key, &reason.text) {
        (Some(key), _) => spoken_text(key, &[]),
        (None, Some(text)) => spoken(text),
        (None, None) => String::new(),
    });
    let number = attempt.to_string();
    match why.trim_end_matches(['.', ' ']) {
        "" => spoken_text("usenet_trying_next", &[Arg::Text(&number)]),
        why => spoken_text("usenet_trying_next_reason", &[Arg::Text(why), Arg::Text(&number)]),
    }
}

fn engine_binary() -> Option<PathBuf> {
    let candidate = {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        let mut paths = Vec::new();
        if cfg!(target_os = "macos")
            && let Some(contents) = dir.parent()
        {
            paths.push(contents.join("Resources/binaries").join(engine_file_name()));
            paths.push(contents.join("Resources").join(engine_file_name()));
        }
        paths.push(dir.join("binaries").join(engine_file_name()));
        paths.push(dir.join(engine_file_name()));
        paths
    };
    let override_path = nuvio_player::mpv_ffi::path_override(
        nuvio_player::mpv_ffi::READS_PATH_OVERRIDES,
        "NUVIO_USENET_ENGINE",
    );
    if override_path.as_ref().is_some_and(|p| !p.is_absolute()) {
        return None;
    }
    resolve_engine_binary(override_path.as_deref(), &candidate)
}

fn release_label(raw: Option<String>, config: &UsenetSourceConfiguration) -> Option<String> {
    raw.map(|label| {
        let mut safe = nuvio_engines::usenet::urls::redact_urls(&spoken(&label));
        for key in config
            .indexers
            .iter()
            .map(|i| i.api_key.as_str())
            .chain(config.providers.iter().map(|p| p.password.as_str()))
            .filter(|s| !s.is_empty())
        {
            safe = safe.replace(key, "[hidden]");
        }
        safe.chars()
            .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
            .take(4096)
            .collect()
    })
}

impl Access {
    pub fn detect(db: &Database, profile: i32) -> Self {
        let ready = db.provider_credentials_available()
            && db
                .get_setting(&format!("nuvio_usenet_sources.profile_{profile}"))
                .ok()
                .flatten()
                .and_then(|v| serde_json::from_str::<UsenetSourceConfiguration>(&v).ok())
                .is_some_and(|c| c.ready() && c.first_use_accepted);
        let engine = engine_binary();
        if engine.is_some()
            && let Some(cache) = dirs::cache_dir()
        {
            let cache = app_dir(&cache, HostOs::current()).join("gpui-usenet");
            nuvio_gpui_tracking::install_usenet(engine_binary, cache);
        }
        Self {
            engine,
            ready: Arc::new(AtomicBool::new(ready)),
            ..Default::default()
        }
    }

    pub fn configured(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    pub fn installed(&self) -> bool {
        self.engine.is_some()
    }

    pub fn forget(&self) {
        self.entries().clear();
    }
    /// What is being tried in the place of a release that did not open.
    pub(crate) fn attempt(&self) -> Option<String> {
        self.attempt
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn entries(&self) -> MutexGuard<'_, VecDeque<Candidate>> {
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub fn can_play(&self, row: &StreamItem) -> bool {
        self.engine.is_some() && Self::is_private_row(row) && self.entries().iter().any(|e| e.is(row))
    }
    pub fn is_private_row(row: &StreamItem) -> bool {
        row.addon_id == BUILT_IN_USENET_GROUP_ID
            && row
                .stream_type
                .as_deref()
                .is_some_and(|v| v.starts_with(SOURCE_PREFIX))
    }
    fn publish(
        &self,
        m: &MetaDetails,
        video: &str,
        config: Arc<UsenetSourceConfiguration>,
        items: Vec<StreamItem>,
    ) -> Vec<StreamItem> {
        let mut cache = self.entries();
        cache.retain(|known| known.is_kept() || known.media != m.id || known.video != video);
        items
            .into_iter()
            .take(MAX_PENDING)
            .filter(|r| r.is_usenet())
            .map(|mut release| {
                release.name = release_label(release.name, &config);
                release.title = release_label(release.title, &config);
                release.description = release_label(release.description, &config);
                let display = StreamItem {
                    name: release.name.clone(),
                    title: release.title.clone(),
                    description: release.description.clone(),
                    addon_id: BUILT_IN_USENET_GROUP_ID.into(),
                    addon_name: BUILT_IN_USENET_GROUP_NAME.into(),
                    stream_type: Some(format!("{SOURCE_PREFIX}{}", uuid::Uuid::new_v4())),
                    badges: release.badges.clone(),
                    // Its size is a badge of its own.
                    behavior_hints: StreamBehaviorHints {
                        video_size: release.behavior_hints.video_size,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                while cache.len() >= MAX_PENDING {
                    cache.pop_front();
                }
                cache.push_back(Candidate {
                    display: display.clone(),
                    media: m.id.clone(),
                    video: video.into(),
                    config: config.clone(),
                    release,
                });
                display
            })
            .collect()
    }
    fn listed(&self, media: &str, video: &str) -> Vec<StreamItem> {
        let entries = self.entries();
        let listed = entries
            .iter()
            .filter(|known| !known.is_kept() && known.media == media && known.video == video);
        listed.map(|known| known.release.clone()).collect()
    }
    fn take_for_playback(
        &self,
        row: &StreamItem,
        media: &str,
        video: &str,
        config: &UsenetSourceConfiguration,
    ) -> Result<StreamItem> {
        self.entries()
            .iter()
            .find(|candidate| {
                candidate.is(row)
                    && candidate.media == media
                    && candidate.video == video
                    && candidate.config.as_ref() == config
            })
            .map(|c| c.release.clone())
            .ok_or_else(|| {
                "This Usenet release expired or its source settings changed. Refresh the sources.".into()
            })
    }
}

fn sources(data: &Data) -> Result<Option<UsenetSourceConfiguration>> {
    let key = format!("nuvio_usenet_sources.profile_{}", data.profile);
    data.db
        .get_setting(&key)
        .map_err(err)?
        .map(|s| {
            let config: UsenetSourceConfiguration =
                serde_json::from_str(&s).map_err(|_| "Usenet settings could not be read.")?;
            config
                .validate()
                .map_err(|_| "Usenet settings are invalid. Review them before playing.")?;
            Ok(config)
        })
        .transpose()
}
const ENGINE: &str = "nuvio_usenet_performance.configuration";

impl Data {
    pub fn usenet_profile_config(&self) -> Result<UsenetSourceConfiguration> {
        Ok(sources(self)?.unwrap_or_default())
    }
    pub fn save_usenet_profile_config(&self, config: &UsenetSourceConfiguration) -> Result<()> {
        if !self.db.provider_credentials_available() {
            return Err("Unlock the operating system credential store to save Usenet sources.".into());
        }
        let config = &config.clone().normalized();
        config.validate().map_err(|error| error.to_string())?;
        let key = format!("nuvio_usenet_sources.profile_{}", self.profile);
        self.db
            .set_setting(&key, &serde_json::to_string(config).map_err(err)?)
            .map_err(err)?;
        self.tracking().usenet().saved();
        self.engines.usenet.forget();
        self.engines
            .usenet
            .ready
            .store(config.ready() && config.first_use_accepted, Ordering::Release);
        Ok(())
    }

    /// The settings of the engine, which are the computer's and not the profile's.
    pub(crate) fn usenet_engine(&self) -> UsenetConfiguration {
        let saved = self.db.get_setting(ENGINE).ok().flatten();
        let saved = saved.and_then(|saved| serde_json::from_str::<UsenetConfiguration>(&saved).ok());
        saved.unwrap_or_default().sanitized()
    }
    pub(crate) fn save_usenet_engine(&self, settings: &UsenetConfiguration) -> Result<()> {
        let settings = serde_json::to_string(&settings.clone().sanitized()).map_err(err)?;
        self.db.set_setting(ENGINE, &settings).map_err(err)?;
        self.tracking().usenet().saved();
        Ok(())
    }

    /// Built-in Usenet is there and switched on, so it can offer streams.
    pub(crate) fn usenet_streams(&self) -> bool {
        self.engines.usenet.installed() && self.usenet_profile_config().is_ok_and(|config| config.enabled)
    }

    /// `UsenetStreamSource.create`: the search for this title, or `None` when built-in Usenet is
    /// off, incomplete or cannot search it.
    pub(super) fn usenet_stream_target(&self, m: &MetaDetails, video: &str) -> Option<StreamTarget> {
        let access = &self.engines.usenet;
        if !access.installed() || !access.configured() {
            return None;
        }
        let config = sources(self)
            .ok()
            .flatten()
            .filter(|c| c.ready() && c.first_use_accepted)?;
        let episode = m.videos.iter().find(|e| e.id == video);
        let season = episode.and_then(|e| e.season);
        let episode = episode.and_then(|e| e.episode);
        can_search(&m.kind, video, season, episode).then(|| StreamTarget {
            config: Arc::new(config),
            video: video.to_owned(),
            season,
            episode,
        })
    }

    /// `UsenetStreamSource.search`: `update` gets the releases found so far as each indexer
    /// answers; the result is the whole list, or an error when no indexer could be reached.
    pub(super) async fn search_usenet(
        &self,
        m: &MetaDetails,
        target: &StreamTarget,
        update: &mut (dyn FnMut(Vec<StreamItem>) + Send),
    ) -> Result<Vec<StreamItem>> {
        let access = &self.engines.usenet;
        let StreamTarget {
            config,
            video,
            season,
            episode,
        } = target;
        let (mut rows, mut failure) = (Vec::new(), None);
        let mut found = |group: UsenetGroup| {
            if group.is_loading && !group.streams.is_empty() {
                update(access.publish(m, video, config.clone(), group.streams));
            } else if !group.is_loading {
                failure = group.error;
                rows = group.streams;
            }
        };
        let usenet = self.tracking().usenet();
        let (of, numbers) = ((m.kind.as_str(), video.as_str()), (*season, *episode));
        let search = usenet.search(config.as_ref().clone(), of, numbers, &m.id, &mut found);
        search.await;
        match failure {
            Some(why) if rows.is_empty() => Err(spoken(&why)),
            _ => Ok(access.publish(m, video, config.clone(), rows)),
        }
    }

    pub async fn prepare_usenet(
        &self,
        row: &StreamItem,
        media: &str,
        video: &str,
        season: Option<i32>,
        episode: Option<i32>,
    ) -> Result<Lease> {
        let access = &self.engines.usenet;
        if !access.installed() {
            return Err("The Usenet engine is not installed.".into());
        }
        let next = access.next.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some((_, lease)) = next.filter(|(of, _)| of.stream_type == row.stream_type) {
            return Ok(lease);
        }
        let config = sources(self)?
            .filter(|c| c.ready() && c.first_use_accepted)
            .ok_or("Configure an enabled Usenet provider and indexer for this profile first.")?;
        let release = access.take_for_playback(row, media, video, &config)?;
        let shown = access.listed(media, video);
        let said = |text: Option<String>| {
            *access.attempt.lock().unwrap_or_else(PoisonError::into_inner) = text;
        };
        said(None);
        let tell = |attempt, reason: Option<FallbackReason>| {
            said(Some(attempt_text(attempt, reason.as_ref())));
            self.tracking.tell(super::tracking::Event::Attempt);
        };
        let usenet = self.tracking().usenet();
        let opened = usenet.open(release, &shown, (season, episode), tell).await;
        said(None);
        let opened = opened.map_err(|failure| failure_text(&failure))?;
        // The session ends with this, also when its address is refused.
        let lease = Lease {
            url: opened.prepared.url.unwrap_or_default(),
            kept: usenet.kept(opened.current),
        };
        if !engine_urls::is_session(&lease.url)
            || !nuvio_core::media_source::is_allowed_player_source(&lease.url)
        {
            return Err("The Usenet engine did not provide a valid local playback route.".into());
        }
        Ok(lease)
    }

    /// A release that was kept from the last time (`restoreForReuse`), as a row that opens it.
    pub(super) fn kept_usenet(
        &self,
        m: &MetaDetails,
        video: &str,
        kept: CachedStreamLink,
    ) -> Option<StreamItem> {
        let access = &self.engines.usenet;
        let config = sources(self)
            .ok()
            .flatten()
            .filter(|config| config.ready() && config.first_use_accepted)?;
        let series = !m.kind.eq_ignore_ascii_case("movie");
        let release = self.tracking().usenet().restored(kept, series)?;
        let display = StreamItem {
            name: release_label(release.name.clone(), &config),
            title: release_label(release.title.clone(), &config),
            description: release_label(release.description.clone(), &config),
            addon_id: BUILT_IN_USENET_GROUP_ID.into(),
            addon_name: BUILT_IN_USENET_GROUP_NAME.into(),
            stream_type: Some(format!("{KEPT_PREFIX}{}", uuid::Uuid::new_v4())),
            behavior_hints: StreamBehaviorHints {
                video_size: release.behavior_hints.video_size,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut cache = access.entries();
        cache.retain(|known| !(known.is_kept() && known.media == m.id && known.video == video));
        cache.push_back(Candidate {
            display: display.clone(),
            media: m.id.clone(),
            video: video.into(),
            config: Arc::new(config),
            release,
        });
        Some(display)
    }

    /// `usenet_after_error`: asks the engine why `url` broke, and opens the release after it.
    pub(crate) async fn next_usenet(
        &self,
        row: &StreamItem,
        url: &str,
        numbers: (Option<i32>, Option<i32>),
    ) -> After {
        match self.tracking().usenet().broke(url, numbers).await {
            Broke::Next(url) => {
                let lease = Lease { url, kept: None };
                if !engine_urls::is_session(&lease.url) {
                    return After::Nothing;
                }
                let next = &self.engines.usenet.next;
                *next.lock().unwrap_or_else(PoisonError::into_inner) = Some((row.clone(), lease));
                After::Next
            }
            Broke::Over(failure) => After::Over(failure_text(&failure)),
            Broke::Nothing => After::Nothing,
        }
    }

    /// `usenetPrefetchFirst`: opens the first listed release ahead, where the user wants that, so
    /// that playing it starts at once. `screen` names who shows them.
    pub(crate) async fn open_usenet_ahead(
        &self,
        screen: &str,
        media: &str,
        video: &str,
        numbers: (Option<i32>, Option<i32>),
    ) {
        let shown = self.engines.usenet.listed(media, video);
        if !shown.is_empty() {
            self.tracking().usenet().open_ahead(screen, shown, numbers).await;
        }
    }
    pub(crate) async fn forget_usenet_ahead(&self, screen: &str) {
        self.tracking().usenet().forget_ahead(screen).await;
    }
    /// What a search found, with its releases labelled and ordered by how they went.
    pub(crate) fn with_outcomes(&self, state: &State) -> State {
        let mut state = state.clone();
        let usenet = |group: &&mut Group| group.id == BUILT_IN_USENET_GROUP_ID && !group.streams.is_empty();
        if let Some(group) = state.groups.iter_mut().find(usenet)
            && let Some(rows) = self.arranged_usenet(&group.streams)
        {
            group.streams = super::stream_search::shared(rows);
        }
        state
    }
    /// The rows in their new order, unless they are of another search.
    fn arranged_usenet(&self, rows: &[Arc<StreamItem>]) -> Option<Vec<StreamItem>> {
        let mut entries = self.engines.usenet.entries();
        let place = |row: &Arc<StreamItem>| {
            let mut known = entries.iter();
            known.position(|known| known.display.stream_type == row.stream_type)
        };
        let places = rows.iter().map(place).collect::<Option<Vec<_>>>()?;
        // Badges of the user's own packs are matched after the search, so they come from the rows.
        let release = |(at, row): (&usize, &Arc<StreamItem>)| StreamItem {
            badges: row.badges.clone(),
            ..entries[*at].release.clone()
        };
        let releases = places.iter().zip(rows).map(release).collect();
        let mut left: Vec<Option<(Candidate, &Arc<StreamItem>)>> = places
            .iter()
            .zip(rows)
            .map(|(at, row)| Some((entries[*at].clone(), row)))
            .collect();
        let mut arranged = Vec::with_capacity(rows.len());
        for release in self.tracking().usenet().arrange(releases) {
            let (mut known, row) = left.iter_mut().find_map(|known| {
                known.take_if(|(known, _)| {
                    known.release.nzb_url == release.nzb_url && known.release.title == release.title
                })
            })?;
            let row = StreamItem {
                badges: release.badges.clone(),
                ..StreamItem::clone(row)
            };
            known.release.badges = release.badges;
            arranged.push((known, row));
        }
        // The next one to try is the next one in the list.
        let mut slots = places;
        slots.sort_unstable();
        let mut shown = Vec::with_capacity(rows.len());
        for (slot, (known, row)) in slots.into_iter().zip(arranged) {
            entries[slot] = known;
            shown.push(row);
        }
        Some(shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_display_token_from_this_search_can_recover_private_credentials() {
        let access = Access {
            engine: Some(PathBuf::from("/engine-fixture")),
            ..Default::default()
        };
        let meta = MetaDetails {
            id: "tt01".into(),
            ..Default::default()
        };
        let config = Arc::new(UsenetSourceConfiguration::default());
        let release = StreamItem {
            nzb_url: Some("https://indexer.invalid/fixture?apikey=fake".into()),
            nzb_servers: vec!["nntps://fixture:password@provider.invalid".into()],
            ..Default::default()
        };
        let display = access
            .publish(&meta, "tt01", config.clone(), vec![release.clone()])
            .pop()
            .unwrap();
        assert!(access.can_play(&display));
        assert!(display.nzb_url.is_none() && display.nzb_servers.is_empty());
        assert_eq!(
            access
                .take_for_playback(&display, "tt01", "tt01", &config)
                .unwrap(),
            release
        );
        assert!(
            access
                .take_for_playback(&display, "tt02", "tt02", &config)
                .is_err()
        );
        // Badges come after the search, from the user's packs and from how a release went.
        let mut marked = display.clone();
        marked.badges.push(nuvio_core::badges::StreamBadge::default());
        assert!(access.can_play(&marked));
        let mut forged = display.clone();
        forged.nzb_servers.push("nntp://fake.invalid".into());
        assert!(
            access
                .take_for_playback(&forged, "tt01", "tt01", &config)
                .is_err()
        );
        assert!(!Access::default().can_play(&display));
    }
    #[tokio::test]
    #[ignore = "requires tools/verify-usenet-local.py with the pinned sidecar and generated media"]
    async fn local_indexer_sidecar_and_article_range_round_trip() {
        use nuvio_engines::usenet::model::{UsenetIndexer, UsenetProvider};
        use std::{
            io::{Read, Write},
            net::TcpStream,
        };
        let base = std::env::var("NUVIO_USENET_FIXTURE_INDEXER").unwrap();
        let endpoint = url::Url::parse(&base).unwrap();
        assert_eq!(endpoint.scheme(), "http");
        assert_eq!(endpoint.host_str(), Some("127.0.0.1"));
        assert_eq!(endpoint.path(), "/");
        let port = std::env::var("NUVIO_USENET_FIXTURE_NNTP")
            .unwrap()
            .parse::<i32>()
            .unwrap();
        assert!((1..=65535).contains(&port));
        let fixture = PathBuf::from(std::env::var_os("NUVIO_USENET_FIXTURE_MEDIA").unwrap());
        let binary = PathBuf::from(std::env::var_os("NUVIO_USENET_FIXTURE_BINARY").unwrap());
        let fixture_policy = nuvio_storage::secrets::SecretProtection::required(Some(Arc::new(
            nuvio_storage::secrets::AesGcmCipher::new(&[0x72; 32]),
        )));
        let db = Arc::new(Database::open_in_memory_with_protection(fixture_policy).unwrap());
        let config = UsenetSourceConfiguration {
            enabled: true,
            first_use_accepted: true,
            providers: vec![UsenetProvider {
                host: "127.0.0.1".into(),
                port,
                tls: false,
                connections: 1,
                name: "Generated NNTP".into(),
                ..Default::default()
            }],
            indexers: vec![UsenetIndexer {
                api_url: base,
                api_key: "generated-fixture-only".into(),
                name: "Generated Newznab".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        db.set_setting(
            "nuvio_usenet_sources.profile_3",
            &serde_json::to_string(&config).unwrap(),
        )
        .unwrap();
        let settings = UsenetConfiguration {
            allow_private_network: true,
            fast_mkv_startup: false,
            ..Default::default()
        };
        db.set_setting(
            "nuvio_usenet_performance.configuration",
            &serde_json::to_string(&settings).unwrap(),
        )
        .unwrap();
        let mut data = Data::new(db, 3, 3).unwrap();
        let found = binary.clone();
        let cache = std::env::temp_dir().join(format!("nuvio-gpui-usenet-{}", std::process::id()));
        nuvio_gpui_tracking::install_usenet(move || Some(found.clone()), cache);
        data.engines.usenet = Access {
            engine: Some(binary),
            ready: Arc::new(AtomicBool::new(true)),
            ..Default::default()
        };
        let title = MetaDetails {
            id: "tt0000042".into(),
            kind: "movie".into(),
            name: "Fixture Movie".into(),
            release_info: Some("2026".into()),
            ..Default::default()
        };
        let target = data.usenet_stream_target(&title, &title.id).unwrap();
        let rows = data
            .search_usenet(&title, &target, &mut |_| ())
            .await
            .unwrap();
        assert_eq!(rows.len(), 1, "expected one parsed Newznab release");
        let row = &rows[0];
        assert!(!format!("{row:?}").contains("generated-fixture-only"));
        assert!(row.nzb_url.is_none() && row.nzb_servers.is_empty());
        let prepared = data
            .prepare_playback(row, &title.id, &title.id, None, None, false)
            .await
            .unwrap();
        assert!(prepared.torrent.is_none() && prepared.usenet.is_some() && prepared.headers.is_empty());
        let local = url::Url::parse(&prepared.url).unwrap();
        assert_eq!(local.host_str(), Some("127.0.0.1"));
        let address = ("127.0.0.1", local.port().unwrap());
        let mut stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();
        write!(
            stream,
            "GET {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nRange: bytes=0-63\r\nConnection: close\r\n\r\n",
            local.path(),
            local.port().unwrap()
        )
        .unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).unwrap();
        let head = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        assert!(
            answer.starts_with(b"HTTP/1.1 206"),
            "local returned status other than Partial Content"
        );
        let expected = std::fs::read(fixture).unwrap();
        assert_eq!(&answer[head + 4..], &expected[..64]);
        #[cfg(target_os = "linux")]
        nuvio_player::mpv_ffi::init_linux_locale();
        let connection = crate::player::open_config(nuvio_core::PlayerInitConfig {
            source_url: prepared.url.clone(),
            decoder_priority: nuvio_core::DecoderPriority::Software,
            ..Default::default()
        })
        .expect("Open the owned Usenet route in the real native decoder");
        let (decoder, mut output) = connection;
        let checkpoint = tokio::time::timeout(
            std::time::Duration::from_secs(8),
            output.wait_for(|o| o.frame.is_some() && o.playback.position_ms > 0),
        )
        .await
        .expect("Usenet generated frame must actually decode")
        .expect("decoder state still active");
        assert!(checkpoint.error.is_none());
        drop(checkpoint);
        prepared.usenet.as_ref().unwrap().first_frame();
        let stats_config = data.usenet_profile_config().unwrap();
        let sample = data.usenet_counts().unwrap().unwrap();
        let counts = sample.indexers[&stats_config.indexers[0].id].counts.unwrap();
        assert!(counts.requests > 0 && counts.searches > 0);
        assert!(counts.grabs > 0 && counts.played > 0);
        tokio::time::timeout(std::time::Duration::from_secs(8), async {
            while data.tracking().usenet().last_startup().is_none() {
                tokio::time::sleep(std::time::Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("first-frame callback recorded measurements");
        drop(decoder);
        drop(prepared);
        // The session ends with it and is counted. The engine waits for another one until the app
        // closes.
        let provider = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let finished = data.usenet_counts().unwrap().unwrap();
                match finished.providers[&stats_config.providers[0].id].counts {
                    Some(counts) => return counts,
                    None => tokio::time::sleep(std::time::Duration::from_millis(15)).await,
                }
            }
        })
        .await
        .unwrap();
        nuvio_gpui_tracking::end_usenet().await;
        assert!(TcpStream::connect(address).is_err());
        assert_eq!(provider.sessions, 1);
        assert!(provider.articles > 0 && provider.bytes > 0);
    }
}
