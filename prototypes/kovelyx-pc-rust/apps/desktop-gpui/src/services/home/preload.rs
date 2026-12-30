//! While the picker is open, drive just the last unlocked profile's first pages.
//! Selecting that profile transfers the futures themselves to the normal Home
//! queue. Dropping the picker cancels the driver, including outstanding requests.
use super::{Data, Definition, REQUESTS_AT_ONCE, Rail, configured, now, settings};
use crate::services::{Database, Host, disk::Disk, performance::Performance};
use futures::{
    FutureExt, StreamExt,
    future::{BoxFuture, Shared},
    stream,
};
use nuvio_sync::{NuvioProfile, ProfileState};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

type Page = Shared<BoxFuture<'static, Option<Arc<Rail>>>>;
type Pages = HashMap<Arc<str>, Page>;

#[derive(Clone, Default)]
pub(in crate::services) struct Incoming(Arc<Mutex<Pages>>);

impl Incoming {
    pub(super) fn take(&self) -> Pages {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

pub(crate) struct Preload {
    pub(crate) index: i32,
    started: Instant,
    ready: Arc<Mutex<Option<(Disk, Incoming)>>>,
    worker: tokio::task::JoinHandle<()>,
}

fn last_active(state: &ProfileState) -> Option<&NuvioProfile> {
    state.profiles.iter().find(|p| {
        state.has_ever_selected_profile
            && state.active_profile_index == p.profile_index
            && !p.id.is_empty()
            && !p.pin_enabled
            && p.pin_locked_until.is_none()
    })
}

impl Preload {
    pub(crate) fn start(host: Host, state: &ProfileState, rt: &tokio::runtime::Runtime) -> Option<Self> {
        let profile = last_active(state)?.clone();
        let index = profile.profile_index;
        let addon = state.addon_profile(index);
        let ready = Arc::new(Mutex::new(None));
        let output = ready.clone();
        let worker = rt.spawn(async move {
            let Some(data) = unlocked(&host, &profile, addon).await else {
                return;
            };
            let Some(disk) = data.disk.clone() else { return };
            let Some((incoming, pages)) = prepare(data) else {
                return;
            };
            *output.lock().unwrap_or_else(PoisonError::into_inner) = Some((disk, incoming));
            stream::iter(pages)
                .buffer_unordered(REQUESTS_AT_ONCE)
                .for_each(|_| async {})
                .await;
        });
        Some(Self {
            index,
            started: Instant::now(),
            ready,
            worker,
        })
    }

    pub(crate) fn transfer(self, data: &mut Data) {
        self.worker.abort();
        if self.index != data.profile
            || !data.performance.preload
            || self.started.elapsed() > Duration::from_secs(120)
        {
            return;
        }
        if let Some((disk, incoming)) = self.ready.lock().unwrap_or_else(PoisonError::into_inner).take()
            && data.disk.as_ref().is_some_and(|d| d.same_profile(&disk))
        {
            data.incoming = incoming;
        }
    }
}
impl Drop for Preload {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

async fn unlocked(host: &Host, profile: &NuvioProfile, addon: i32) -> Option<Data> {
    let Host::Cloud(account, _) = host else {
        return None;
    };
    let user = account.current_user().await?;
    if user.is_anonymous || (!profile.user_id.is_empty() && profile.user_id != user.id) {
        return None;
    }
    account.access_token().await?;
    let index = profile.profile_index;
    let db = Arc::new(
        account
            .with_account_data(&user, Database::session_handle)
            .await
            .ok()?,
    );
    if !Performance::load(&db, index).ok()?.preload {
        return None;
    }
    // A missing or failed lock response is not authorization to speculate.
    let locks = account.pull_profile_locks().await;
    let lock = locks.iter().find(|p| p.profile_index == index)?;
    if lock.pin_enabled || lock.pin_locked_until.is_some() || account.current_user().await?.id != user.id {
        return None;
    }
    let current = account.profile_state().await.ok()?;
    if last_active(&current)?.id != profile.id || current.addon_profile(index) != addon {
        return None;
    }
    let dir = host.image_root(&db).ok()?.join("shared");
    let mut data = Data::new(db, index, addon).ok()?;
    data.disk = Some(Disk::new(&dir, index, &profile.id));
    Some(data)
}

fn prepare(data: Data) -> Option<(Incoming, Vec<Page>)> {
    let settings = data.native_home_settings().ok()?;
    // No media server sessions, images, tracking or profile switch in the picker.
    let mut catalogs = data.catalogs().ok()?;
    let hero = data.native_home_hero_sources(&catalogs).ok()?;
    settings::order_catalogs(&settings, &mut catalogs);
    let mut definitions = configured(catalogs, &settings, &hero);
    let saved = data.snapshots(&definitions);
    let at = now();
    definitions.retain(|d| {
        saved
            .get(&d.id)
            .is_none_or(|s| data.performance.due(at.saturating_sub(s.at)))
    });
    definitions.sort_by_key(|d| !d.hero);
    let mut pending = HashMap::new();
    let mut pages = Vec::new();
    for Definition { id, catalog, .. } in definitions {
        let d = data.clone();
        let page = async move { d.page(catalog, "", None, 0).await.ok().map(Arc::new) }
            .boxed()
            .shared();
        pending.insert(id, page.clone());
        pages.push(page);
    }
    Some((Incoming(Arc::new(Mutex::new(pending))), pages))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::home::{HomeEvent, Request, fixture::source};

    #[test]
    fn never_guesses_another_profile_or_preloads_a_locked_one() {
        let mut state = ProfileState {
            active_profile_index: 2,
            ..Default::default()
        };
        for index in 1..=2 {
            state.profiles.push(NuvioProfile {
                id: index.to_string(),
                profile_index: index,
                ..Default::default()
            });
        }
        assert!(last_active(&state).is_none());
        state.has_ever_selected_profile = true;
        assert_eq!(last_active(&state).unwrap().profile_index, 2);
        state.profiles[1].pin_enabled = true;
        assert!(last_active(&state).is_none());
        state.active_profile_index = 3;
        assert!(last_active(&state).is_none());
    }

    #[tokio::test]
    async fn handoff_keeps_an_in_flight_page_and_is_scoped_to_the_same_profile() {
        let dir = tempfile::tempdir().unwrap();
        let mut data = Data::new(Arc::new(Database::open_in_memory().unwrap()), 1, 1).unwrap();
        data.disk = Some(Disk::new(dir.path(), 1, "one"));
        let preload = |id: &str| {
            let (sender, receiver) = tokio::sync::oneshot::channel::<Option<Arc<Rail>>>();
            let page = async move { receiver.await.unwrap() }.boxed().shared();
            let incoming = Incoming::default();
            incoming.0.lock().unwrap().insert("first".into(), page.clone());
            let ready = Arc::new(Mutex::new(Some((Disk::new(dir.path(), 1, id), incoming))));
            let worker = tokio::spawn(async move {
                let _ = page.await;
            });
            (
                Preload {
                    index: 1,
                    started: Instant::now(),
                    ready,
                    worker,
                },
                sender,
            )
        };
        let (other, _) = preload("other");
        other.transfer(&mut data);
        assert!(data.incoming.take().is_empty());
        let (active, answer) = preload("one");
        tokio::task::yield_now().await;
        active.transfer(&mut data);
        tokio::task::yield_now().await;
        let page = data.incoming.take().remove("first").unwrap();
        assert!(page.peek().is_none());
        assert!(answer.send(None).is_ok());
        assert!(page.await.is_none());
    }

    #[tokio::test]
    async fn entering_home_consumes_the_completed_first_page_once() {
        let mut data = Data::new(Arc::new(Database::open_in_memory().unwrap()), 1, 1).unwrap();
        let server = source(&data, "fixture.fast", "Fast", None);
        let definitions = data.native_home_spec().unwrap().definitions;
        let (incoming, pages) = prepare(data.clone()).unwrap();
        assert_eq!(pages.len(), 1);
        assert!(pages[0].clone().await.is_some());
        server.join().unwrap(); // No server remains to answer a duplicate.
        data.incoming = incoming;
        let requests = definitions
            .into_iter()
            .map(|definition| Request {
                definition,
                loaded: None,
            })
            .collect();
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        data.clone().home_feed(requests, tx).await;
        assert!(matches!(rx.recv().await, Some(HomeEvent::Loaded(_, _))));
        assert!(data.incoming.take().is_empty());
    }
}
