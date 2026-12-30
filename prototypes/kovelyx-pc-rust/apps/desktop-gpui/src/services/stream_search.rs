//! Source searches that live apart from the screen showing them (`StreamSearchSessions.kt`,
//! `StreamsRepository.kt`): every source is asked at once and each one's results are published as
//! it answers. A search in progress is joined, and a finished one with results is reused for
//! 15 minutes. Results stay in memory only, because addon links may expire.
use super::{Data, Result, err, plugins, usenet::StreamTarget};
use futures::{FutureExt, StreamExt, future::BoxFuture, stream::FuturesUnordered};
use nuvio_core::{
    addons::{AddonManifest, ManagedAddon},
    badges::{CompiledBadgeRules, StreamBadgeRules, compiled_rules, matched_badges, with_badges},
    meta::MetaDetails,
    stream_auto_play::{StreamGroupOrder, order_addon_streams},
    streams::StreamItem,
};
use nuvio_engines::{
    debrid::{availability, presentation, settings::DebridSettings},
    servers::models::ServerItemRef,
    usenet::{
        order::source_order,
        streams::{BUILT_IN_USENET_GROUP_ID, BUILT_IN_USENET_GROUP_NAME},
    },
};
use nuvio_gpui_tracking::ServerSource;
use std::{
    collections::HashSet,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use tokio::{sync::watch, task::AbortHandle};

/// `COMPLETED_TTL_MS`.
const COMPLETED_TTL: Duration = Duration::from_secs(15 * 60);
/// `MAX_SESSIONS`.
const MAX_SESSIONS: usize = 12;
pub(super) const EMBEDDED_GROUP_ID: &str = "embedded";

/// Results in their order. A search says what it has with every answer, so they are shared: some
/// titles have thousands.
pub(crate) type Rows = Arc<Vec<Arc<StreamItem>>>;
/// The results as they are held.
pub(crate) fn shared(streams: Vec<StreamItem>) -> Rows {
    Arc::new(streams.into_iter().map(Arc::new).collect())
}

/// `AddonStreamGroup`: one source and what it has answered so far.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Group {
    pub id: String,
    pub name: String,
    pub streams: Rows,
    pub loading: bool,
    pub failed: bool,
}

impl Group {
    fn loading(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            streams: Arc::default(),
            loading: true,
            failed: false,
        }
    }
}

impl StreamGroupOrder for Group {
    fn order_addon_id(&self) -> &str {
        &self.id
    }
    fn order_addon_name(&self) -> &str {
        &self.name
    }
    fn is_direct_debrid_group(&self) -> bool {
        self.streams
            .iter()
            .any(|stream| stream.is_addon_debrid_candidate() && stream.is_direct_debrid_stream())
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct State {
    pub groups: Vec<Group>,
    pub complete: bool,
    completed_at: Option<Instant>,
    /// Groups whose badges are still being matched. They are already shown without them.
    matching: usize,
}

impl State {
    /// What is shown of a search that may be over.
    pub(crate) fn of(groups: Vec<Group>) -> Self {
        Self {
            groups,
            ..Self::default()
        }
    }
    /// Nothing about this search will change any more.
    pub(crate) fn settled(&self) -> bool {
        self.complete && self.matching == 0
    }
    pub(crate) fn rows(&self) -> Vec<Arc<StreamItem>> {
        self.groups
            .iter()
            .flat_map(|group| group.streams.iter().cloned())
            .collect()
    }
    /// For what chooses among them, which takes them apart.
    pub(crate) fn copies(&self) -> Vec<StreamItem> {
        let rows = self.groups.iter().flat_map(|group| group.streams.iter());
        rows.map(|row| (**row).clone()).collect()
    }
    /// Sources that were asked and could not answer, out of the ones asked.
    pub(crate) fn failures(&self) -> (usize, usize) {
        let failed = self.groups.iter().filter(|group| group.failed).count();
        (failed, self.groups.len())
    }
}

/// `StreamSearchKey`: the same title, episode and source setup. A profile has its own store.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    kind: String,
    title: String,
    video: String,
    setup: String,
}

impl Key {
    fn same_title(&self, other: &Self) -> bool {
        self.kind == other.kind && self.title == other.title && self.video == other.video
    }
}

struct Session {
    key: Key,
    state: watch::Receiver<State>,
    task: AbortHandle,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// `StreamSearchSessions` of the selected profile. Dropping the profile's last handle, on a switch
/// or a sign-out, stops its searches.
#[derive(Clone, Default)]
pub(crate) struct Sessions(Arc<Mutex<Vec<Session>>>);

impl Sessions {
    /// Joins the held search for `key`, or starts one when none is held, `force` is set, or the
    /// held results can no longer be opened (`usable`).
    fn join(
        &self,
        key: Key,
        force: bool,
        now: Instant,
        usable: impl Fn(&State) -> bool,
        launch: impl FnOnce(watch::Sender<State>) -> AbortHandle,
    ) -> watch::Receiver<State> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        held.retain(|session| {
            let state = session.state.borrow();
            let expired = state
                .completed_at
                .is_some_and(|at| now.saturating_duration_since(at) >= COMPLETED_TTL);
            // A finished search that found nothing is asked again.
            let empty = state.complete && state.groups.iter().all(|group| group.streams.is_empty());
            // A search that ended without finishing (its task was dropped) has no more to say.
            let dropped = !state.complete && session.task.is_finished();
            // `removeObsoleteLocked`: the same title with an older source setup.
            let obsolete = session.key.same_title(&key) && session.key.setup != key.setup;
            !(expired || empty || dropped || obsolete)
        });
        if let Some(index) = held.iter().position(|session| session.key == key) {
            let reusable = {
                let state = held[index].state.borrow();
                !force && usable(&state)
            };
            if reusable {
                return held[index].state.clone();
            }
            held.remove(index);
        }
        let (publisher, state) = watch::channel(State::default());
        let task = launch(publisher);
        held.push(Session {
            key,
            state: state.clone(),
            task,
        });
        // `trimLocked`: the oldest searches go first.
        while held.len() > MAX_SESSIONS {
            held.remove(0);
        }
        state
    }
}

/// `streamAddonInstanceId`: the `addon:` prefix marks a stream as an installed addon's.
pub(crate) fn addon_instance_id(manifest: &AddonManifest) -> String {
    format!("addon:{}:{}", manifest.id, manifest.transport_url)
}

/// `InstalledStreamAddonTarget`: an enabled addon that serves the title, by display name.
struct AddonTarget {
    id: String,
    name: String,
    url: String,
    manifest: AddonManifest,
}

fn addon_targets(
    addons: impl IntoIterator<Item = ManagedAddon>,
    kind: &str,
    video: &str,
) -> Vec<AddonTarget> {
    addons
        .into_iter()
        .filter_map(|addon| {
            let name = addon.display_title();
            let manifest = addon.manifest?;
            manifest
                .supports_resource("stream", kind, video)
                .then(|| AddonTarget {
                    id: addon_instance_id(&manifest),
                    name,
                    url: addon.manifest_url,
                    manifest,
                })
        })
        .collect()
}

/// `MetaDetailsRepository.findEmbeddedStreams`: the streams the title's own metadata carries, by
/// video id, then season and episode, then id prefix, then every video's for the title itself.
fn embedded_streams(meta: &MetaDetails, video: &str) -> Vec<StreamItem> {
    let with_streams: Vec<_> = meta.videos.iter().filter(|v| !v.streams.is_empty()).collect();
    let numbered = || {
        let mut parts = video.rsplit(':');
        let episode = parts.next()?.parse::<i32>().ok()?;
        let season = parts.next()?.parse::<i32>().ok()?;
        parts.next()?;
        with_streams
            .iter()
            .find(|v| v.season == Some(season) && v.episode == Some(episode))
    };
    let prefix = format!("{video}:");
    if let Some(found) = with_streams
        .iter()
        .find(|v| v.id == video)
        .or_else(numbered)
        .or_else(|| with_streams.iter().find(|v| v.id.starts_with(&prefix)))
    {
        return found.streams.clone();
    }
    if video == meta.id {
        return with_streams.iter().flat_map(|v| v.streams.clone()).collect();
    }
    Vec::new()
}

/// What one source answered: its streams so far, whether more may come, and whether it failed.
struct Answer {
    id: String,
    streams: Vec<StreamItem>,
    loading: bool,
    failed: bool,
}

struct Search {
    data: Data,
    meta: Arc<MetaDetails>,
    video: String,
    addons: Vec<AddonTarget>,
    usenet: Option<StreamTarget>,
    plugins: Vec<plugins::Group>,
    /// Media servers that may have the title.
    servers: Vec<ServerSource>,
    /// Season and episode, when the title is one.
    numbers: (Option<i32>, Option<i32>),
    debrid: Arc<DebridSettings>,
    /// The profile's badge packs, when it imported any.
    badges: Option<Arc<CompiledBadgeRules>>,
    installed_order: Vec<String>,
    force: bool,
}

impl Search {
    /// The loading placeholders, before anything answered.
    fn placeholders(&self) -> Vec<Group> {
        let groups = self
            .addons
            .iter()
            .map(|addon| Group::loading(&addon.id, &addon.name))
            .chain(
                self.plugins
                    .iter()
                    .map(|group| Group::loading(&group.id, &group.name)),
            )
            .chain(
                self.servers
                    .iter()
                    .map(|server| Group::loading(&server.id, &server.name)),
            )
            .chain(
                self.usenet
                    .iter()
                    .map(|_| Group::loading(BUILT_IN_USENET_GROUP_ID, BUILT_IN_USENET_GROUP_NAME)),
            )
            .collect();
        order_addon_streams(groups, &self.installed_order, &self.preferred())
    }
    /// `preferredGroupIds`.
    fn preferred(&self) -> HashSet<String> {
        let preferred = self.servers.iter().filter(|server| server.preferred);
        preferred.map(|server| server.id.clone()).collect()
    }

    fn apply(&self, publisher: &Arc<watch::Sender<State>>, answer: Answer) {
        // `presentStreamGroup`: the profile's debrid filters, order and texts.
        let streams = shared(presentation::apply(answer.streams, &self.debrid));
        let rules = self.badges.clone().filter(|_| !streams.is_empty());
        publisher.send_modify(|state| {
            if let Some(group) = state.groups.iter_mut().find(|group| group.id == answer.id) {
                group.streams = streams.clone();
                group.loading = answer.loading;
                group.failed = answer.failed;
            }
            state.groups = order_addon_streams(
                std::mem::take(&mut state.groups),
                &self.installed_order,
                &self.preferred(),
            );
            state.matching += usize::from(rules.is_some());
        });
        if let Some(rules) = rules {
            let (publisher, group) = (publisher.clone(), answer.id);
            tokio::task::spawn_blocking(move || {
                match_badges(&publisher, &group, streams, &rules);
                publisher.send_modify(|state| state.matching -= 1);
            });
        }
    }

    /// The names of debrid results can be made from their badges, so those are matched before the
    /// results are shown.
    async fn with_debrid_badges(&self, streams: Vec<StreamItem>) -> Vec<StreamItem> {
        let Some(rules) = self.badges.clone().filter(|_| {
            self.debrid.can_resolve_playable_links()
                && streams.iter().any(presentation::is_managed_debrid_stream)
        }) else {
            return streams;
        };
        let held = streams.clone();
        tokio::task::spawn_blocking(move || {
            let filters = rules.filters();
            streams
                .into_iter()
                .map(|stream| {
                    if presentation::is_managed_debrid_stream(&stream) {
                        let found = matched_badges(&stream, &filters);
                        with_badges(stream, &found)
                    } else {
                        stream
                    }
                })
                .collect()
        })
        .await
        .unwrap_or(held)
    }

    /// One provider of a group finished: its results join the others', and the group stays
    /// loading until the last one answers.
    fn merge(&self, publisher: &Arc<watch::Sender<State>>, group: &str, found: Vec<StreamItem>, last: bool) {
        let mut streams = publisher
            .borrow()
            .groups
            .iter()
            .find(|known| known.id == group)
            .map(|known| {
                known
                    .streams
                    .iter()
                    .map(|row| (**row).clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        streams.extend(found);
        self.apply(
            publisher,
            Answer {
                id: group.to_owned(),
                streams: plugins::sorted(streams),
                loading: !last,
                failed: false,
            },
        );
    }

    async fn ask_plugins(&self, group: &plugins::Group, publisher: &Arc<watch::Sender<State>>) {
        let mut answers: FuturesUnordered<_> = group
            .scrapers
            .iter()
            .map(|scraper| {
                self.data
                    .run_plugin(group, scraper, &self.meta.kind, &self.video, self.numbers)
            })
            .collect();
        while let Some(found) = answers.next().await {
            self.merge(publisher, &group.id, found, answers.is_empty());
        }
    }

    async fn ask_addon(&self, addon: &AddonTarget) -> Answer {
        let found = self
            .data
            .client
            .fetch_streams(
                &addon.manifest,
                &self.meta.kind,
                &self.video,
                self.force,
                None,
            )
            .await;
        let failed = found.is_err();
        let streams = found
            .unwrap_or_default()
            .into_iter()
            .map(|mut stream| {
                stream.addon_id.clone_from(&addon.id);
                stream.addon_name.clone_from(&addon.name);
                stream
            })
            .collect();
        // `withDebridAvailability`: once per search, so every screen joining it gets the result.
        let apis = self.data.debrid.apis();
        let streams = availability::with_debrid_availability(streams, &self.debrid, apis).await;
        Answer {
            id: addon.id.clone(),
            streams: self.with_debrid_badges(streams).await,
            loading: false,
            failed,
        }
    }

    async fn ask_server(&self, server: &ServerSource) -> Answer {
        let asked = self
            .data
            .server_results(&self.meta, &self.video, &server.id, self.numbers, self.force);
        let found = asked.await;
        Answer {
            id: server.id.clone(),
            failed: found.is_err(),
            streams: found.unwrap_or_default(),
            loading: false,
        }
    }

    async fn run(self, publisher: Arc<watch::Sender<State>>) {
        let mut sources: FuturesUnordered<BoxFuture<'_, ()>> = FuturesUnordered::new();
        let publisher = &publisher;
        let search = &self;
        for addon in &self.addons {
            sources.push(
                async move { search.apply(publisher, search.ask_addon(addon).await) }.boxed(),
            );
        }
        for group in &self.plugins {
            sources.push(search.ask_plugins(group, publisher).boxed());
        }
        for server in &self.servers {
            sources.push(async move { search.apply(publisher, search.ask_server(server).await) }.boxed());
        }
        if let Some(target) = &self.usenet {
            sources.push(
                async move {
                    let answer = |streams, loading, failed| Answer {
                        id: BUILT_IN_USENET_GROUP_ID.into(),
                        streams,
                        loading,
                        failed,
                    };
                    // Each update replaces the group; it stays loading until every indexer answered.
                    let outcome = search
                        .data
                        .search_usenet(&search.meta, target, &mut |streams| {
                            search.apply(publisher, answer(streams, true, false));
                        })
                        .await;
                    match outcome {
                        Ok(streams) => search.apply(publisher, answer(streams, false, false)),
                        Err(_) => search.apply(publisher, answer(Vec::new(), false, true)),
                    }
                }
                .boxed(),
            );
        }
        while sources.next().await.is_some() {}
        finish(publisher);
    }
}

/// `DeferredStreamBadges`: results are shown at once and get their badges as they are matched, a
/// part of the group at a time. A large pack tries thousands of patterns on every result.
fn match_badges(
    publisher: &watch::Sender<State>,
    group: &str,
    mut streams: Rows,
    rules: &CompiledBadgeRules,
) {
    let filters = rules.filters();
    if filters.is_empty() {
        return;
    }
    let part = streams.len().div_ceil(8).max(24);
    for start in (0..streams.len()).step_by(part) {
        let end = (start + part).min(streams.len());
        let mut next = None;
        for index in start..end {
            let found = matched_badges(&streams[index], &filters);
            if !found.is_empty() {
                let row = with_badges((*streams[index]).clone(), &found);
                next.get_or_insert_with(|| (*streams).clone())[index] = Arc::new(row);
            }
        }
        // Without a badge in this part there is nothing new to show.
        let next = next.map_or_else(|| streams.clone(), Arc::new);
        let same = Arc::ptr_eq(&next, &streams);
        let mut current = false;
        publisher.send_if_modified(|state| {
            let Some(shown) = state.groups.iter_mut().find(|shown| shown.id == group) else {
                return false;
            };
            // The source answered again since: that answer has its own matching.
            if !Arc::ptr_eq(&shown.streams, &streams) {
                return false;
            }
            shown.streams = next.clone();
            current = true;
            !same
        });
        if !current || publisher.is_closed() {
            return;
        }
        streams = next;
    }
}

fn finish(publisher: &watch::Sender<State>) {
    publisher.send_modify(|state| {
        for group in &mut state.groups {
            group.loading = false;
        }
        state.complete = true;
        state.completed_at = Some(Instant::now());
    });
}

/// Results are held with their badges, so other packs need another search.
fn badge_setup(rules: &StreamBadgeRules) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(rules).unwrap_or_default().hash(&mut hasher);
    format!("badges:{:x}", hasher.finish())
}

/// A state that will not change: one source that already answered.
fn settled(group: Group) -> watch::Receiver<State> {
    let (publisher, state) = watch::channel(State {
        groups: vec![group],
        ..Default::default()
    });
    finish(&publisher);
    state
}

impl Data {
    /// The search for a title or episode, joined or started. Must be called on the app's runtime.
    /// `force` is the Refresh button: held results are dropped and caches in front of the addons
    /// are asked to answer afresh.
    pub(crate) async fn search_streams(
        &self,
        meta: &Arc<MetaDetails>,
        video: &str,
        force: bool,
    ) -> Result<watch::Receiver<State>> {
        if ServerItemRef::is_server_id(Some(&meta.id)) || ServerItemRef::is_server_id(Some(video)) {
            // A private server id is never sent as lookup input to remote addons.
            let streams = self.media_server_streams(meta, video).await?;
            let first = streams.first();
            return Ok(settled(Group {
                id: first.map(|row| row.addon_id.clone()).unwrap_or_default(),
                name: first.map(|row| row.addon_name.clone()).unwrap_or_default(),
                streams: shared(streams),
                loading: false,
                failed: false,
            }));
        }
        // `StreamsRepository.load`: the title's own streams are the only group, with no search.
        let embedded = embedded_streams(meta, video);
        if let Some(first) = embedded.first() {
            return Ok(settled(Group {
                id: EMBEDDED_GROUP_ID.into(),
                name: first.addon_name.clone(),
                streams: shared(embedded),
                loading: false,
                failed: false,
            }));
        }
        let addons = addon_targets(
            self.addons().active_addons().map_err(err)?,
            &meta.kind,
            video,
        );
        let usenet = self.usenet_stream_target(meta, video);
        // Their code is read from the database; keep that off the async workers.
        let plugins = {
            let (data, kind) = (self.clone(), meta.kind.clone());
            tokio::task::spawn_blocking(move || data.plugin_groups(&kind))
                .await
                .map_err(|_| "The installed plugins could not be read.")??
        };
        let debrid = self.debrid_settings();
        let names: Vec<_> = addons.iter().map(|addon| addon.name.clone()).collect();
        let urls: Vec<_> = addons.iter().map(|addon| addon.url.clone()).collect();
        let installed_order = source_order(
            &names,
            &urls,
            usenet.as_ref().map(|_| BUILT_IN_USENET_GROUP_NAME),
            usenet.as_ref().and_then(|target| target.addons_above()),
        );
        // Compiled once for the whole app, on a thread of its own while the sources answer.
        let rules = self.stream_badge_rules();
        let badges = rules.has_import().then(|| compiled_rules(&rules));
        if let Some(rules) = &badges {
            rules.prepare();
        }
        let episode = meta.videos.iter().find(|episode| episode.id == video);
        let numbers = episode.map_or((None, None), |episode| (episode.season, episode.episode));
        let servers = {
            let (data, kind, video) = (self.clone(), meta.kind.clone(), video.to_owned());
            let find = move || {
                let (season, episode) = numbers;
                data.tracking().server_sources(&kind, &video, season, episode)
            };
            tokio::task::spawn_blocking(find).await.unwrap_or_default()
        };
        // `sourceConfiguration`: changes whenever the queried sources or the debrid account do.
        let mut setup: Vec<String> = addons.iter().map(|addon| addon.id.clone()).collect();
        setup.extend(servers.iter().map(|server| server.id.clone()));
        setup.extend(usenet.as_ref().map(StreamTarget::configuration_key));
        setup.extend(plugins.iter().map(|group| {
            let scrapers: Vec<_> = group.scrapers.iter().map(|scraper| scraper.id.as_str()).collect();
            format!("{}:{}", group.id, scrapers.join(","))
        }));
        setup.push(badge_setup(&rules));
        if let Some(account) = availability::cache_check_account(&debrid) {
            setup.push(format!("debrid:{}:{}", account.provider.id, account.api_key));
        }
        let key = Key {
            kind: meta.kind.clone(),
            title: meta.id.clone(),
            video: video.to_owned(),
            setup: setup.join("|"),
        };
        // The search owns no session store: dropping the profile's store stops it.
        let mut data = self.clone();
        data.searches = Sessions::default();
        let search = Search {
            data,
            meta: meta.clone(),
            video: video.to_owned(),
            addons,
            usenet,
            plugins,
            servers,
            numbers,
            debrid,
            badges,
            installed_order,
            force,
        };
        let (access, servers) = (self.engines.usenet.clone(), self.engines.servers.clone());
        Ok(self.searches.join(
            key,
            force,
            Instant::now(),
            // Built-in Usenet rows stand for releases kept in a bounded list of their own, and those
            // of media servers for what was found on them.
            move |state| {
                let mut answered = state.groups.iter().filter(|group| !group.loading);
                answered.all(|group| {
                    let usenet = group.id == BUILT_IN_USENET_GROUP_ID;
                    let server = group.id.starts_with("server:");
                    let known = |row: &Arc<StreamItem>| {
                        (!usenet || access.can_play(row)) && (!server || servers.can_play(row))
                    };
                    group.streams.iter().all(known)
                })
            },
            move |publisher| {
                publisher.send_modify(|state| state.groups = search.placeholders());
                tokio::spawn(search.run(Arc::new(publisher))).abort_handle()
            },
        ))
    }

    /// Every result at once, for callers that choose without showing a list.
    pub async fn streams(&self, meta: &Arc<MetaDetails>, video: &str) -> Result<(Vec<StreamItem>, usize)> {
        let mut search = self.search_streams(meta, video, false).await?;
        let state = search
            .wait_for(|state| state.complete)
            .await
            .map_err(|_| "The stream search was interrupted. Try again.")?;
        Ok((state.copies(), state.failures().0))
    }
}

#[cfg(test)]
mod tests;
