//! What the included modules expect of the app around them.
use nuvio_addons::{AddonClient, AddonRepository};
use nuvio_core::{
    addons::{AddonManifest, ManagedAddon},
    meta::MetaDetails,
};
use nuvio_metadata::tmdb::TmdbMetadataService;
use nuvio_storage::{Database, StorageError, profile_setting_key};
use nuvio_sync::Accounts;
use serde::Serialize;
use std::{
    any::{Any, TypeId},
    collections::HashMap,
    marker::PhantomData,
    ops::Deref,
    sync::{
        Arc, Mutex, PoisonError, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

/// The native app, as the tracking services see it.
pub trait Host: Send + Sync {
    /// A title's details from the profile's addons.
    fn details(
        &self,
        kind: String,
        id: String,
    ) -> futures::future::BoxFuture<'static, Result<MetaDetails, String>>;
    /// Something a screen may show has changed. The names are the fallback app's events.
    fn event(&self, name: &str, payload: serde_json::Value);
    /// Where files go that may be deleted at any time.
    fn cache_dir(&self) -> Option<std::path::PathBuf>;
}

/// `ApiState`: the open profile.
pub struct ApiState {
    session: u64,
    profile: i32,
    /// Whose settings are read and written: the open profile's.
    settings_profile: i32,
    addon_profile: i32,
    database: Arc<Database>,
    client: AddonClient,
    pub(crate) tmdb: Arc<TmdbMetadataService>,
    pub(crate) related: crate::related::Cache,
    /// The details read for shuffled episodes, newest last.
    details: Mutex<Vec<(String, MetaDetails)>>,
    pub(crate) host: Arc<dyn Host>,
}
impl ApiState {
    pub(crate) fn new(
        database: Arc<Database>,
        profile: i32,
        addon_profile: i32,
        client: AddonClient,
        tmdb: Arc<TmdbMetadataService>,
        host: Arc<dyn Host>,
    ) -> Self {
        static SESSION: AtomicU64 = AtomicU64::new(1);
        Self {
            session: SESSION.fetch_add(1, Ordering::Relaxed),
            profile,
            settings_profile: profile,
            addon_profile,
            database,
            client,
            tmdb,
            related: Default::default(),
            details: Mutex::default(),
            host,
        }
    }
    /// The same profile where it uses the plugin repositories of `owner`.
    pub(crate) fn on_plugins_of(&self, owner: i32) -> Self {
        Self {
            session: self.session,
            profile: owner,
            settings_profile: self.settings_profile,
            addon_profile: self.addon_profile,
            database: self.database.clone(),
            client: self.client.clone(),
            tmdb: self.tmdb.clone(),
            related: Default::default(),
            details: Mutex::default(),
            host: self.host.clone(),
        }
    }
    pub(crate) fn session_id(&self) -> u64 {
        self.session
    }
    pub fn profile(&self) -> i32 {
        self.profile
    }
    pub fn database(&self) -> &Arc<Database> {
        &self.database
    }
    pub fn addon_client(&self) -> &AddonClient {
        &self.client
    }
    pub(crate) fn addon_list(&self) -> Result<Vec<ManagedAddon>, nuvio_addons::AddonError> {
        self.repository().load()
    }
    /// Manifests of the enabled addons that declare `resource`.
    pub(crate) fn manifests_for(
        &self,
        resource: &str,
        kind: &str,
        id: &str,
    ) -> Result<Vec<AddonManifest>, String> {
        let active = self.repository().active_manifests();
        let mut active = active.map_err(|error| error.to_string())?;
        active.retain(|manifest| manifest.supports_resource(resource, kind, id));
        Ok(active)
    }
    pub(crate) fn repository(&self) -> AddonRepository {
        AddonRepository::new(self.database.clone(), self.addon_profile)
    }
    pub(crate) fn get_setting(&self, key: &str) -> Result<Option<String>, StorageError> {
        self.database
            .get_setting(&profile_setting_key(key, self.settings_profile))
    }
    pub(crate) fn set_setting(&self, key: &str, value: &str) -> Result<(), StorageError> {
        self.database
            .set_setting(&profile_setting_key(key, self.settings_profile), value)
    }
    pub(crate) fn remove_setting(&self, key: &str) -> Result<(), StorageError> {
        self.database
            .remove_setting(&profile_setting_key(key, self.settings_profile))
    }
    pub(crate) fn store_get(&self, key: &str) -> Result<Option<String>, StorageError> {
        self.database.get_setting(key)
    }
    pub(crate) fn store_set(&self, key: &str, value: &str) -> Result<(), StorageError> {
        self.database.set_setting(key, value)
    }
    pub(crate) fn store_remove(&self, key: &str) -> Result<(), StorageError> {
        self.database.remove_setting(key)
    }
    pub(crate) fn cache_meta(&self, kind: &str, id: &str, meta: &MetaDetails) {
        const KEPT: usize = 64;
        let key = format!("{kind}:{id}");
        let mut details = self.details.lock().unwrap_or_else(PoisonError::into_inner);
        details.retain(|(known, _)| *known != key);
        if details.len() >= KEPT {
            details.remove(0);
        }
        details.push((key, meta.clone()));
    }
    pub(crate) fn cached_meta(&self, kind: &str, id: &str) -> Option<MetaDetails> {
        self.shuffle_cached_meta(kind, id)
    }
    pub(crate) fn shuffle_cached_meta(&self, kind: &str, id: &str) -> Option<MetaDetails> {
        let key = format!("{kind}:{id}");
        let details = self.details.lock().unwrap_or_else(PoisonError::into_inner);
        details
            .iter()
            .find(|(known, _)| *known == key)
            .map(|(_, meta)| meta.clone())
    }
    /// The native account sync finds changes by itself (`services/sync.rs`).
    pub(crate) fn notify(&self, _: crate::api::Change) {}
}

/// The open profile as a command argument.
pub struct ActiveApi(Arc<ApiState>);
impl ActiveApi {
    pub fn shared(&self) -> Arc<ApiState> {
        self.0.clone()
    }
    pub(crate) fn from_shared(api: Arc<ApiState>) -> Self {
        Self(api)
    }
}
impl Deref for ActiveApi {
    type Target = ApiState;
    fn deref(&self) -> &ApiState {
        &self.0
    }
}

/// `Shell`: which profile is open, and the account that the calendar may use.
#[derive(Default)]
pub struct Shell {
    open: RwLock<Option<Arc<ApiState>>>,
    calendar: RwLock<Option<Arc<Accounts>>>,
}
impl Shell {
    pub fn active(&self) -> Option<Arc<ApiState>> {
        self.open.read().unwrap_or_else(PoisonError::into_inner).clone()
    }
    pub(crate) fn open(&self, api: Option<Arc<ApiState>>) {
        *self.open.write().unwrap_or_else(PoisonError::into_inner) = api;
    }
    fn lend(&self, accounts: Option<Arc<Accounts>>) {
        *self.calendar.write().unwrap_or_else(PoisonError::into_inner) = accounts;
    }
    /// The included modules would send to the account themselves. Here that is the native account
    /// sync's job, so they get none. Only the calendar does, while that sync runs: it reads the
    /// dates that another device already looked up right before it asks the addons, and sends the
    /// ones it found right after, so its exchange cannot be taken out of `calendar.rs`.
    #[track_caller]
    pub fn accounts(&self) -> Result<Arc<Accounts>, String> {
        let asks = std::panic::Location::caller().file();
        let lent = self.calendar.read().unwrap_or_else(PoisonError::into_inner);
        let lent = lent.clone().filter(|_| asks.ends_with("calendar.rs"));
        lent.ok_or_else(|| "The account belongs to the native sync.".into())
    }
}

/// The calendar can use the account for as long as this is kept.
pub struct CalendarAccount(AppHandle);
impl CalendarAccount {
    pub(crate) fn lend(app: AppHandle, accounts: Arc<Accounts>) -> Self {
        app.state::<Shell>().lend(Some(accounts));
        Self(app)
    }
}
impl Drop for CalendarAccount {
    fn drop(&mut self) {
        self.0.state::<Shell>().lend(None);
    }
}

type States = Mutex<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>;
type Listeners = Mutex<Vec<(String, Arc<dyn Fn(Event) + Send + Sync>)>>;

/// What shows the fallback app. There is only one here.
pub trait Runtime: Send + Sync + 'static {}
pub struct Native;
impl Runtime for Native {}

/// One open profile's shared state. Opening another profile makes a new one.
pub struct AppHandle<R: Runtime = Native> {
    states: Arc<States>,
    listeners: Arc<Listeners>,
    host: Arc<dyn Host>,
    runtime: PhantomData<R>,
}
impl<R: Runtime> Clone for AppHandle<R> {
    fn clone(&self) -> Self {
        Self {
            states: self.states.clone(),
            listeners: self.listeners.clone(),
            host: self.host.clone(),
            runtime: PhantomData,
        }
    }
}
impl AppHandle {
    pub fn new(host: Arc<dyn Host>) -> Self {
        Self {
            states: Arc::default(),
            listeners: Arc::default(),
            host,
            runtime: PhantomData,
        }
    }
}
impl<R: Runtime> AppHandle<R> {
    /// How this app names itself to the services it signs in to.
    pub(crate) fn package_info(&self) -> PackageInfo {
        PackageInfo {
            version: env!("CARGO_PKG_VERSION"),
        }
    }
    pub(crate) fn host(&self) -> &dyn Host {
        &*self.host
    }
    /// Lets the included modules know of something that happened outside them.
    pub(crate) fn tell(&self, event: &str) {
        let listeners = self.listeners.lock().unwrap_or_else(PoisonError::into_inner);
        let heard = listeners.iter().filter(|(name, _)| name == event);
        for listener in heard.map(|(_, listener)| listener.clone()).collect::<Vec<_>>() {
            listener(Event);
        }
    }
}

pub(crate) struct PackageInfo {
    pub(crate) version: &'static str,
}

/// An event the included modules listen to. None of them reads its payload.
pub struct Event;
pub trait Listener {
    fn listen_any(&self, event: &str, listener: impl Fn(Event) + Send + Sync + 'static);
}
impl<R: Runtime> Listener for AppHandle<R> {
    fn listen_any(&self, event: &str, listener: impl Fn(Event) + Send + Sync + 'static) {
        let mut listeners = self.listeners.lock().unwrap_or_else(PoisonError::into_inner);
        listeners.push((event.to_owned(), Arc::new(listener)));
    }
}

/// A piece of that state.
pub struct State<'a, T>(Arc<T>, PhantomData<&'a T>);
impl<T> Deref for State<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

pub trait Manager {
    fn state<T: Default + Send + Sync + 'static>(&self) -> State<'_, T>;
    /// Every state is there, since it is made when it is first asked for.
    fn try_state<T: Default + Send + Sync + 'static>(&self) -> Option<State<'_, T>> {
        Some(self.state())
    }
}
impl<R: Runtime> Manager for AppHandle<R> {
    fn state<T: Default + Send + Sync + 'static>(&self) -> State<'_, T> {
        let mut states = self.states.lock().unwrap_or_else(PoisonError::into_inner);
        let state = states
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Arc::new(T::default()))
            .clone();
        State(state.downcast().expect("kept by its type"), PhantomData)
    }
}

pub trait Emitter {
    fn emit<T: Serialize + Clone>(&self, event: &str, payload: T) -> Result<(), serde_json::Error>;
}
impl<R: Runtime> Emitter for AppHandle<R> {
    fn emit<T: Serialize + Clone>(&self, event: &str, payload: T) -> Result<(), serde_json::Error> {
        self.tell(event);
        self.host.event(event, serde_json::to_value(payload)?);
        Ok(())
    }
}

/// Background tasks, on the native app's own runtime.
pub mod async_runtime {
    use std::{cell::RefCell, sync::OnceLock};
    use tokio::task::AbortHandle;

    static RUNTIME: OnceLock<tokio::runtime::Handle> = OnceLock::new();
    thread_local!(static KEPT: RefCell<Option<Vec<AbortHandle>>> = const { RefCell::new(None) });

    /// Runs `start` and returns what ends the tasks it began, which would go on for as long as the
    /// app does in the fallback.
    pub fn kept(start: impl FnOnce()) -> Vec<AbortHandle> {
        KEPT.set(Some(Vec::new()));
        start();
        KEPT.take().unwrap_or_default()
    }

    pub(crate) fn set(handle: tokio::runtime::Handle) {
        let _ = RUNTIME.set(handle);
    }
    /// The native app's runtime, or one of its own in a test that has none.
    fn runtime() -> tokio::runtime::Handle {
        static OWN: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
        if let Some(runtime) = RUNTIME.get() {
            return runtime.clone();
        }
        tokio::runtime::Handle::try_current().unwrap_or_else(|_| {
            let own = OWN.get_or_init(|| {
                let mut own = tokio::runtime::Builder::new_multi_thread();
                own.worker_threads(1)
                    .enable_all()
                    .build()
                    .expect("tracking runtime")
            });
            own.handle().clone()
        })
    }

    pub struct RuntimeHandle(tokio::runtime::Handle);
    impl RuntimeHandle {
        pub fn inner(&self) -> &tokio::runtime::Handle {
            &self.0
        }
    }
    pub fn handle() -> RuntimeHandle {
        RuntimeHandle(runtime())
    }

    pub struct JoinHandle<T>(tokio::task::JoinHandle<T>);
    impl<T> JoinHandle<T> {
        pub fn abort(&self) {
            self.0.abort()
        }
        pub fn inner(&self) -> &tokio::task::JoinHandle<T> {
            &self.0
        }
    }
    impl<T> Future for JoinHandle<T> {
        type Output = Result<T, tokio::task::JoinError>;
        fn poll(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Self::Output> {
            std::pin::Pin::new(&mut self.0).poll(cx)
        }
    }
    /// Not from inside the runtime.
    pub fn block_on<F: Future>(work: F) -> F::Output {
        runtime().block_on(work)
    }
    pub fn spawn_blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
        JoinHandle(runtime().spawn_blocking(work))
    }
    pub fn spawn<F>(work: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let task = runtime().spawn(work);
        KEPT.with_borrow_mut(|kept| {
            if let Some(kept) = kept {
                kept.push(task.abort_handle());
            }
        });
        JoinHandle(task)
    }
}
