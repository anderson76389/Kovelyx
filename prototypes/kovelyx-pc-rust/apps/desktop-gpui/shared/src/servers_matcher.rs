#![allow(dead_code)] // consumed by the catalog/streams UI integration slice

//! `ServerMatcher.kt`: catalog-id requests, cached library indexes, title lookup cache,
//! episode matching and shared background work.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use nuvio_core::meta::MetaDetails;
use nuvio_engines::servers::matcher::LibraryIndex;
use nuvio_engines::servers::models::{
    ServerCapability, ServerConnection, ServerEpisode, ServerError, ServerFailure, ServerIndexEntry,
    ServerItemRef, ServerLibrary, ServerMediaKind, ServerTitleQuery,
};
use nuvio_trackers::tracking_media::{TrackingExternalIds, parse_tracking_external_ids};

use crate::api::ApiState;
use crate::servers::{call, provider_for_connection, repository_revision};

const INDEX_PAGE_SIZE: usize = 500;
const INDEX_TTL_MS: i64 = 10 * 60_000;
const INDEX_WAIT_MS: u64 = 12_000;
const LOOKUP_TTL_MS: i64 = 10 * 60_000;
const LOOKUP_WAIT_MS: u64 = 6_000;
const LOOKUP_CACHE_SIZE: usize = 300;
const META_WAIT_MS: u64 = 3_000;
const CONVERSION_TIMEOUT_MS: u64 = 5_000;
const TITLE_NAME_CACHE_SIZE: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MatchRequest {
    pub kind: ServerMediaKind,
    pub parent_id: String,
    pub ids: TrackingExternalIds,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub name: Option<String>,
    pub year: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LookupKey {
    connection_id: String,
    kind: ServerMediaKind,
    query: ServerTitleQuery,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TitleName {
    name: String,
    year: Option<i32>,
}

#[derive(Debug, Clone)]
struct StoredError {
    failure: ServerFailure,
    cancelled: bool,
}

impl From<&ServerError> for StoredError {
    fn from(error: &ServerError) -> Self {
        Self {
            failure: error.failure(),
            cancelled: matches!(error, ServerError::Cancelled),
        }
    }
}

impl StoredError {
    fn into_error(self) -> ServerError {
        if self.cancelled {
            ServerError::Cancelled
        } else {
            ServerError::Failure(self.failure)
        }
    }
}

struct TaskCell<T> {
    value: Mutex<Option<Result<T, StoredError>>>,
    notify: tokio::sync::Notify,
}

impl<T> TaskCell<T> {
    fn new() -> Self {
        Self {
            value: Mutex::new(None),
            notify: tokio::sync::Notify::new(),
        }
    }

    fn complete(&self, result: Result<T, StoredError>) {
        let mut value = self.value.lock().unwrap_or_else(|e| e.into_inner());
        if value.is_none() {
            *value = Some(result);
        }
        drop(value);
        self.notify.notify_waiters();
    }
}

impl<T: Clone> TaskCell<T> {
    async fn wait(&self) -> Result<T, StoredError> {
        loop {
            if let Some(result) = self.value.lock().unwrap_or_else(|e| e.into_inner()).clone() {
                return result;
            }
            let notified = self.notify.notified();
            if let Some(result) = self.value.lock().unwrap_or_else(|e| e.into_inner()).clone() {
                return result;
            }
            notified.await;
        }
    }
}

enum MatcherTaskCompletion {
    Lookup(Arc<TaskCell<Option<Vec<String>>>>),
    Index(Arc<TaskCell<LibraryIndex>>),
}

struct MatcherTask {
    handle: tokio::task::AbortHandle,
    failed: Arc<AtomicBool>,
    cell: MatcherTaskCompletion,
}

impl MatcherTask {
    fn is_finished(&self) -> bool {
        self.handle.is_finished()
    }
}

struct IndexBuild {
    revision: u64,
    started_at_ms: i64,
    failed: Arc<AtomicBool>,
    cell: Arc<TaskCell<LibraryIndex>>,
}

struct TitleLookup {
    revision: u64,
    started_at_ms: i64,
    failed: Arc<AtomicBool>,
    cell: Arc<TaskCell<Option<Vec<String>>>>,
}

#[derive(Default)]
struct MatcherState {
    indexes: HashMap<String, Arc<IndexBuild>>,
    converted_imdb: HashMap<i64, String>,
    lookups: HashMap<LookupKey, Arc<TitleLookup>>,
    lookup_order: VecDeque<LookupKey>,
    title_names: HashMap<String, TitleName>,
    title_order: VecDeque<String>,
    tasks: Vec<MatcherTask>,
}

type CachedMeta = Arc<dyn Fn(&ApiState, &str, &str) -> Option<MetaDetails> + Send + Sync>;
type TmdbToImdb =
    Arc<dyn for<'a> Fn(&'a ApiState, i64, ServerMediaKind) -> BoxFuture<'a, Option<String>> + Send + Sync>;
type EnsureTmdbId =
    Arc<dyn for<'a> Fn(&'a ApiState, String, ServerMediaKind) -> BoxFuture<'a, Option<String>> + Send + Sync>;
type FetchMeta = Arc<
    dyn for<'a> Fn(&'a ApiState, String, String) -> BoxFuture<'a, Result<Option<MetaDetails>, ServerError>>
        + Send
        + Sync,
>;
type OriginalTitle = Arc<dyn Fn(&ApiState, i64, ServerMediaKind) -> Option<String> + Send + Sync>;

pub(crate) struct ServerMatcher {
    state: Mutex<MatcherState>,
    cached_meta: CachedMeta,
    fetch_meta: FetchMeta,
    original_title: OriginalTitle,
    tmdb_to_imdb: TmdbToImdb,
    ensure_tmdb_id: EnsureTmdbId,
    now_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
}

fn year_from_release(release: Option<&str>) -> Option<i32> {
    let value = release?;
    let bytes = value.as_bytes();
    for start in 0..bytes.len().saturating_sub(3) {
        let candidate = &bytes[start..start + 4];
        let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
        if candidate.iter().all(u8::is_ascii_digit)
            && (start == 0 || !is_word(bytes[start - 1]))
            && (start + 4 == bytes.len() || !is_word(bytes[start + 4]))
        {
            return std::str::from_utf8(candidate).ok()?.parse().ok();
        }
    }
    None
}

fn title_name(meta: &MetaDetails) -> Option<TitleName> {
    let name = meta.name.trim();
    if name.is_empty() {
        return None;
    }
    Some(TitleName {
        name: meta.name.clone(),
        year: year_from_release(meta.release_info.as_deref()),
    })
}

/// How the log names a library: by its place in the server's list. The name is the owner's own
/// (LOG-09).
fn library_label(connection: &ServerConnection, library: &ServerLibrary) -> String {
    connection
        .libraries
        .iter()
        .position(|known| known.id == library.id)
        .map_or_else(|| "library".to_owned(), |at| format!("library #{}", at + 1))
}

fn system_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

impl ServerMatcher {
    pub(crate) fn new(
        cached_meta: CachedMeta,
        fetch_meta: FetchMeta,
        original_title: OriginalTitle,
        now_ms: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            state: Mutex::new(MatcherState::default()),
            cached_meta,
            fetch_meta,
            original_title,
            tmdb_to_imdb: Arc::new(|_api, _id, _kind| Box::pin(async { None })),
            ensure_tmdb_id: Arc::new(|_api, _id, _kind| Box::pin(async { None })),
            now_ms: Arc::new(now_ms),
        }
    }

    pub(crate) fn with_conversion_hooks(
        mut self,
        tmdb_to_imdb: TmdbToImdb,
        ensure_tmdb_id: EnsureTmdbId,
    ) -> Self {
        self.tmdb_to_imdb = tmdb_to_imdb;
        self.ensure_tmdb_id = ensure_tmdb_id;
        self
    }

    pub(crate) fn shared() -> &'static ServerMatcher {
        static SHARED: std::sync::OnceLock<ServerMatcher> = std::sync::OnceLock::new();
        SHARED.get_or_init(ServerMatcher::production)
    }

    pub(crate) fn production() -> Self {
        Self::new(
            Arc::new(|api, kind, id| api.cached_meta(kind, id)),
            Arc::new(|api, kind, id| {
                Box::pin(async move {
                    crate::api::fetch_meta(api, &kind, &id)
                        .await
                        .map(Some)
                        .map_err(|_| ServerError::Failure(ServerFailure::Failed))
                })
            }),
            Arc::new(|api, tmdb_id, kind| {
                api.tmdb
                    .cached_original_title(&tmdb_id.to_string(), kind.content_type())
            }),
            system_now_ms,
        )
        .with_conversion_hooks(
            Arc::new(|api, tmdb_id, kind| {
                Box::pin(async move {
                    let settings = crate::tmdb::load(api);
                    let api_key = settings
                        .effective_api_key(crate::tmdb::bundled_api_key())
                        .to_owned();
                    if api_key.trim().is_empty() {
                        return None;
                    }
                    api.tmdb
                        .ids()
                        .tmdb_to_imdb(&api_key, tmdb_id, kind.content_type())
                        .await
                })
            }),
            Arc::new(|api, imdb, kind| {
                Box::pin(async move {
                    let settings = crate::tmdb::load(api);
                    let api_key = settings
                        .effective_api_key(crate::tmdb::bundled_api_key())
                        .to_owned();
                    if api_key.trim().is_empty() {
                        return None;
                    }
                    api.tmdb
                        .ids()
                        .ensure_tmdb_id(&api_key, &imdb, kind.content_type(), None)
                        .await
                })
            }),
        )
    }

    pub(crate) fn request(
        &self,
        api: &ApiState,
        content_type: &str,
        video_id: &str,
        season: Option<i32>,
        episode: Option<i32>,
    ) -> Option<MatchRequest> {
        if ServerItemRef::is_server_id(Some(video_id)) {
            return None;
        }
        let kind = ServerMediaKind::from_content_type(Some(content_type))?;
        let parts: Vec<&str> = video_id.split(':').collect();
        let parent_size = if video_id.starts_with("tt") { 1 } else { 2 };
        let parent_id = parts
            .iter()
            .take(parent_size)
            .copied()
            .collect::<Vec<_>>()
            .join(":");
        let meta = (self.cached_meta)(api, content_type, &parent_id);
        let meta_imdb = meta
            .as_ref()
            .and_then(|meta| meta.imdb_id.as_deref())
            .filter(|id| id.starts_with("tt"))
            .map(str::to_string);
        let ids = parse_tracking_external_ids(Some(&parent_id)).merge_missing(&TrackingExternalIds {
            imdb: meta_imdb,
            ..Default::default()
        });
        if nuvio_engines::servers::matcher::catalog_ids(&ids).is_empty() {
            return None;
        }
        let name_key = format!("{}:{parent_id}", kind.content_type());
        let title = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let title = meta
                .as_ref()
                .and_then(title_name)
                .or_else(|| state.title_names.remove(&name_key));
            if let Some(title) = &title {
                let MatcherState {
                    title_names,
                    title_order,
                    ..
                } = &mut *state;
                put_bounded_map(
                    title_names,
                    title_order,
                    name_key,
                    title.clone(),
                    TITLE_NAME_CACHE_SIZE,
                );
            }
            title
        };
        let request = MatchRequest {
            kind,
            parent_id,
            ids,
            season: None,
            episode: None,
            name: title.as_ref().map(|title| title.name.clone()),
            year: title.as_ref().and_then(|title| title.year),
        };
        if kind == ServerMediaKind::Movie {
            return Some(request);
        }
        let position = parts
            .iter()
            .skip(parent_size)
            .map(|part| part.parse::<i32>().ok())
            .collect::<Vec<_>>();
        let position = (position.len() == 2).then_some(position);
        let requested_season = season.or_else(|| position.as_ref().and_then(|p| p[0]))?;
        let requested_episode = episode.or_else(|| position.as_ref().and_then(|p| p[1]))?;
        Some(MatchRequest {
            season: Some(requested_season),
            episode: Some(requested_episode),
            ..request
        })
    }

    pub(crate) fn supports(
        &self,
        api: &ApiState,
        connection: &ServerConnection,
        kind: ServerMediaKind,
    ) -> bool {
        !connection.selected_libraries_for(kind).is_empty()
            && provider_for_connection(api, connection)
                .is_some_and(|provider| provider.supports(ServerCapability::ExternalIdLookup))
    }

    pub(crate) async fn match_title(
        &self,
        api: &Arc<ApiState>,
        connection: &ServerConnection,
        request: MatchRequest,
        force_refresh: bool,
    ) -> Result<Vec<ServerItemRef>, ServerError> {
        let item_ids = self
            .title_item_ids(api, connection, &request, force_refresh)
            .await?;
        if request.kind == ServerMediaKind::Movie {
            return Ok(item_ids
                .into_iter()
                .map(|item_id| ServerItemRef {
                    connection_id: connection.id.clone(),
                    item_id,
                })
                .collect());
        }
        let Some(season) = request.season else {
            return Ok(Vec::new());
        };
        let Some(episode) = request.episode else {
            return Ok(Vec::new());
        };
        let catalog_date =
            (self.cached_meta)(api, request.kind.content_type(), &request.parent_id).and_then(|meta| {
                meta.videos
                    .into_iter()
                    .find(|video| video.season == Some(season) && video.episode == Some(episode))
                    .and_then(|video| video.released)
            });
        let mut results = Vec::new();
        for series_id in item_ids {
            let match_episode = call(api, &connection.id, |provider, session| {
                let series_id = series_id.clone();
                async move { provider.find_episode(&session, &series_id, season, episode).await }
            })
            .await?;
            if let Some(ServerEpisode {
                item_id,
                premiere_date,
            }) = match_episode
                && nuvio_engines::servers::matcher::dates_compatible(
                    catalog_date.as_deref(),
                    premiere_date.as_deref(),
                )
            {
                results.push(ServerItemRef {
                    connection_id: connection.id.clone(),
                    item_id,
                });
            }
        }
        Ok(results)
    }

    async fn title_item_ids(
        &self,
        api: &Arc<ApiState>,
        connection: &ServerConnection,
        request: &MatchRequest,
        force_refresh: bool,
    ) -> Result<Vec<String>, ServerError> {
        let ids = self.with_converted_ids(api, request).await;
        let libraries = connection.selected_libraries_for(request.kind);
        let original = ids
            .tmdb
            .and_then(|tmdb| (self.original_title)(api, tmdb, request.kind))
            .filter(|title| !title.trim().is_empty());
        let query = ServerTitleQuery {
            ids: ids.clone(),
            name: request.name.clone(),
            year: request.year,
            original_name: original,
        };
        if let Some(item_ids) = self
            .lookup_item_ids(api, connection, request.kind, &query, &libraries, force_refresh)
            .await?
        {
            return Ok(item_ids);
        }
        if request.name.is_none()
            && let Some(title) = self.fetch_title_name(api, request).await?
        {
            let named = ServerTitleQuery {
                ids: ids.clone(),
                name: Some(title.name),
                year: title.year,
                original_name: query.original_name.clone(),
            };
            if let Some(item_ids) = self
                .lookup_item_ids(api, connection, request.kind, &named, &libraries, force_refresh)
                .await?
            {
                return Ok(item_ids);
            }
        }
        let mut item_ids = Vec::new();
        for library in libraries {
            let index = self.index(api, connection, &library, force_refresh).await?;
            for item_id in index.lookup(&ids) {
                if !item_ids.contains(&item_id) {
                    item_ids.push(item_id);
                }
            }
        }
        Ok(item_ids)
    }

    async fn lookup_item_ids(
        &self,
        api: &Arc<ApiState>,
        connection: &ServerConnection,
        kind: ServerMediaKind,
        query: &ServerTitleQuery,
        libraries: &[ServerLibrary],
        force_refresh: bool,
    ) -> Result<Option<Vec<String>>, ServerError> {
        let key = LookupKey {
            connection_id: connection.id.clone(),
            kind,
            query: query.clone(),
        };
        let revision = repository_revision(api);
        let now = (self.now_ms)();
        let lookup = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let existing = state.lookups.get(&key).cloned().filter(|lookup| {
                !force_refresh
                    && !lookup.failed.load(Ordering::SeqCst)
                    && lookup.revision == revision
                    && now - lookup.started_at_ms < LOOKUP_TTL_MS
            });
            if let Some(existing) = existing {
                state.lookup_order.retain(|existing_key| existing_key != &key);
                state.lookup_order.push_back(key.clone());
                existing
            } else {
                let lookup = Arc::new(TitleLookup {
                    revision,
                    started_at_ms: now,
                    failed: Arc::new(AtomicBool::new(false)),
                    cell: Arc::new(TaskCell::new()),
                });
                state.lookups.insert(key.clone(), lookup.clone());
                state.lookup_order.retain(|existing_key| existing_key != &key);
                state.lookup_order.push_back(key.clone());
                while state.lookup_order.len() > LOOKUP_CACHE_SIZE {
                    if let Some(oldest) = state.lookup_order.pop_front() {
                        state.lookups.remove(&oldest);
                    }
                }
                drop(state);
                self.spawn_title_lookup(api, connection, query, libraries, lookup.clone());
                lookup
            }
        };
        match tokio::time::timeout(Duration::from_millis(LOOKUP_WAIT_MS), lookup.cell.wait()).await {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(error)) => {
                lookup.failed.store(true, Ordering::SeqCst);
                Err(error.into_error())
            }
            Err(_) => Err(ServerError::Failure(ServerFailure::Incomplete)),
        }
    }

    fn spawn_title_lookup(
        &self,
        api: &Arc<ApiState>,
        connection: &ServerConnection,
        query: &ServerTitleQuery,
        libraries: &[ServerLibrary],
        lookup: Arc<TitleLookup>,
    ) {
        let api = Arc::clone(api);
        let connection_id = connection.id.clone();
        let query = query.clone();
        let libraries = libraries.to_vec();
        let task_failed = lookup.failed.clone();
        let task_cell = lookup.cell.clone();
        let handle = tokio::spawn(async move {
            let result = ServerMatcher::find_title(&api, &connection_id, &query, &libraries).await;
            if result.is_err() {
                lookup.failed.store(true, Ordering::SeqCst);
            }
            lookup
                .cell
                .complete(result.map_err(|error| StoredError::from(&error)));
        });
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.tasks.retain(|task| !task.is_finished());
        state.tasks.push(MatcherTask {
            handle: handle.abort_handle(),
            failed: task_failed,
            cell: MatcherTaskCompletion::Lookup(task_cell),
        });
    }

    async fn find_title(
        api: &Arc<ApiState>,
        connection_id: &str,
        query: &ServerTitleQuery,
        libraries: &[ServerLibrary],
    ) -> Result<Option<Vec<String>>, ServerError> {
        let futures = libraries.iter().map(|library| {
            let query = query.clone();
            let library = library.clone();
            async move {
                call(api, connection_id, |provider, session| {
                    let library = library.clone();
                    let query = query.clone();
                    async move { provider.lookup_title(&session, &library, query).await }
                })
                .await
            }
        });
        let found = futures::future::join_all(futures).await;
        let mut outcomes = Vec::with_capacity(found.len());
        for result in found {
            outcomes.push(result?);
        }
        let mut all = Vec::new();
        for entries in outcomes {
            let Some(entries) = entries else {
                return Ok(None);
            };
            for item_id in nuvio_engines::servers::matcher::verified_title_matches(&entries, query) {
                if !all.contains(&item_id) {
                    all.push(item_id);
                }
            }
        }
        Ok(Some(all))
    }

    async fn fetch_title_name(
        &self,
        api: &Arc<ApiState>,
        request: &MatchRequest,
    ) -> Result<Option<TitleName>, ServerError> {
        let kind = request.kind.content_type().to_string();
        let parent_id = request.parent_id.clone();
        let fetch = self.fetch_meta.clone();
        let result = tokio::time::timeout(Duration::from_millis(META_WAIT_MS), async move {
            fetch(api, kind, parent_id).await
        })
        .await;
        let title = match result {
            Ok(Ok(Some(meta))) => title_name(&meta),
            Ok(Ok(None)) => None,
            Ok(Err(error)) if matches!(error, ServerError::Cancelled) => return Err(error),
            Ok(Err(_)) => None,
            Err(_) => None,
        };
        if let Some(title) = &title {
            let key = format!("{}:{}", request.kind.content_type(), request.parent_id);
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let MatcherState {
                title_names,
                title_order,
                ..
            } = &mut *state;
            put_bounded_map(
                title_names,
                title_order,
                key,
                title.clone(),
                TITLE_NAME_CACHE_SIZE,
            );
        }
        Ok(title)
    }

    pub(crate) fn clear(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.indexes.clear();
        state.lookups.clear();
        state.lookup_order.clear();
        state.title_names.clear();
        state.title_order.clear();
        state.converted_imdb.clear();
        for task in state.tasks.drain(..) {
            task.failed.store(true, Ordering::SeqCst);
            match &task.cell {
                MatcherTaskCompletion::Lookup(cell) => cell.complete(Err(StoredError {
                    failure: ServerFailure::Failed,
                    cancelled: true,
                })),
                MatcherTaskCompletion::Index(cell) => cell.complete(Err(StoredError {
                    failure: ServerFailure::Failed,
                    cancelled: true,
                })),
            }
            task.handle.abort();
        }
    }

    async fn index(
        &self,
        api: &Arc<ApiState>,
        connection: &ServerConnection,
        library: &ServerLibrary,
        force_refresh: bool,
    ) -> Result<LibraryIndex, ServerError> {
        let key = format!("{}:{}", connection.id, library.id);
        let revision = repository_revision(api);
        let now = (self.now_ms)();
        let (build, is_new) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = state.indexes.get(&key).cloned().filter(|existing| {
                !force_refresh
                    && !existing.failed.load(Ordering::SeqCst)
                    && existing.revision == revision
                    && now - existing.started_at_ms < INDEX_TTL_MS
            }) {
                (existing, false)
            } else {
                let build = Arc::new(IndexBuild {
                    revision,
                    started_at_ms: now,
                    failed: Arc::new(AtomicBool::new(false)),
                    cell: Arc::new(TaskCell::new()),
                });
                state.indexes.insert(key, build.clone());
                (build, true)
            }
        };
        if is_new {
            self.spawn_index(api, connection, library, build.clone());
        }
        match tokio::time::timeout(Duration::from_millis(INDEX_WAIT_MS), build.cell.wait()).await {
            Ok(Ok(index)) => Ok(index),
            Ok(Err(error)) => {
                build.failed.store(true, Ordering::SeqCst);
                Err(error.into_error())
            }
            Err(_) => {
                log::warn!(
                    "{} {} was not indexed within {}ms",
                    connection.provider_id,
                    library_label(connection, library),
                    INDEX_WAIT_MS
                );
                Err(ServerError::Failure(ServerFailure::Incomplete))
            }
        }
    }

    fn spawn_index(
        &self,
        api: &Arc<ApiState>,
        connection: &ServerConnection,
        library: &ServerLibrary,
        build: Arc<IndexBuild>,
    ) {
        let api = Arc::clone(api);
        let connection_id = connection.id.clone();
        let provider_id = connection.provider_id.clone();
        let library = library.clone();
        let label = library_label(connection, &library);
        let started_at = build.started_at_ms;
        let now_ms = self.now_ms.clone();
        let failed = build.failed.clone();
        let task_failed = failed.clone();
        let task_cell = build.cell.clone();
        let handle = tokio::spawn(async move {
            let result = fetch_entries(&api, &connection_id, &library).await;
            match &result {
                Ok(entries) => log::info!(
                    "Indexed {} items in {provider_id} {label} in {}ms",
                    entries.len(),
                    now_ms() - started_at
                ),
                Err(error) => {
                    failed.store(true, Ordering::SeqCst);
                    log::warn!("Indexing {provider_id} {label} failed: {}", error.failure());
                }
            }
            let mapped = result
                .map(|entries| LibraryIndex::new(&entries))
                .map_err(|error| StoredError::from(&error));
            build.cell.complete(mapped);
        });
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.tasks.retain(|task| !task.is_finished());
        state.tasks.push(MatcherTask {
            handle: handle.abort_handle(),
            failed: task_failed,
            cell: MatcherTaskCompletion::Index(task_cell),
        });
    }

    async fn with_converted_ids(&self, api: &Arc<ApiState>, request: &MatchRequest) -> TrackingExternalIds {
        let ids = self.with_converted_imdb(api, request).await;
        if ids.tmdb.is_some() {
            return ids;
        }
        let Some(imdb) = ids.imdb.clone() else {
            return ids;
        };
        let converted = tokio::time::timeout(
            Duration::from_millis(CONVERSION_TIMEOUT_MS),
            (self.ensure_tmdb_id)(api, imdb, request.kind),
        )
        .await
        .ok()
        .flatten()
        .and_then(|value| value.trim().parse::<i64>().ok());
        match converted {
            Some(tmdb) => TrackingExternalIds {
                tmdb: Some(tmdb),
                ..ids
            },
            None => ids,
        }
    }

    async fn with_converted_imdb(&self, api: &Arc<ApiState>, request: &MatchRequest) -> TrackingExternalIds {
        let ids = request.ids.clone();
        let Some(tmdb) = ids.tmdb else {
            return ids;
        };
        if ids.imdb.is_some() {
            return ids;
        }
        if let Some(imdb) = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .converted_imdb
            .get(&tmdb)
            .cloned()
        {
            return TrackingExternalIds {
                imdb: Some(imdb),
                ..ids
            };
        }
        let imdb = tokio::time::timeout(
            Duration::from_millis(CONVERSION_TIMEOUT_MS),
            (self.tmdb_to_imdb)(api, tmdb, request.kind),
        )
        .await
        .ok()
        .flatten()
        .filter(|value| value.starts_with("tt"));
        let Some(imdb) = imdb else {
            return ids;
        };
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .converted_imdb
            .insert(tmdb, imdb.clone());
        TrackingExternalIds {
            imdb: Some(imdb),
            ..ids
        }
    }
}

async fn fetch_entries(
    api: &Arc<ApiState>,
    connection_id: &str,
    library: &ServerLibrary,
) -> Result<Vec<ServerIndexEntry>, ServerError> {
    let mut entries = Vec::new();
    loop {
        let library = library.clone();
        let start = entries.len();
        let page = call(api, connection_id, |provider, session| {
            let library = library.clone();
            async move {
                provider
                    .external_id_index(&session, &library, start, INDEX_PAGE_SIZE)
                    .await
            }
        })
        .await?;
        entries.extend(page.items);
        let total = page.total_count;
        if entries.len() - start < INDEX_PAGE_SIZE || total.is_some_and(|total| entries.len() as i64 >= total)
        {
            return Ok(entries);
        }
    }
}

fn put_bounded_map<K: Eq + std::hash::Hash + Clone, V>(
    map: &mut HashMap<K, V>,
    order: &mut VecDeque<K>,
    key: K,
    value: V,
    limit: usize,
) {
    map.remove(&key);
    order.retain(|existing| existing != &key);
    map.insert(key.clone(), value);
    order.push_back(key);
    while map.len() > limit {
        if let Some(oldest) = order.pop_front() {
            map.remove(&oldest);
        }
    }
}

#[cfg(test)]
#[path = "servers_matcher_tests.rs"]
mod tests;
