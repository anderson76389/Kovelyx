//! Native application adapter. Reuses the existing SQLite databases.
//! Production never uses a test fixture or the Compose data folder.
pub(crate) mod addon_config;
pub(crate) mod addon_manifests;
pub(crate) mod backend;
pub(crate) mod badge_packs;
pub(crate) mod calendar;
pub(crate) mod catalog_settings;
pub(crate) mod cloud_library;
pub(crate) mod comments;
pub(crate) mod continue_watching;
pub(crate) mod debrid;
pub(crate) mod details;
pub(crate) mod disk;
pub(crate) mod downloads;
pub(crate) mod engine;
pub(crate) mod episode_ratings;
pub(crate) mod external_player;
pub(crate) mod fresh_link;
pub(crate) mod home;
pub(crate) mod last_link;
pub(crate) mod library;
pub(crate) mod media_servers;
pub(crate) mod membership;
pub(crate) mod meta_layout;
pub(crate) mod older_app;
pub(crate) mod own_posters;
pub(crate) mod people;
pub(crate) mod performance;
pub(crate) mod plugins;
pub(crate) mod poster;
pub(crate) mod profiles;
pub(crate) mod ratings;
pub(crate) mod resume_launch;
pub(crate) mod search;
pub(crate) mod setting_values;
pub(crate) mod settings;
pub(crate) mod shuffle;
pub(crate) mod stream_policy;
pub(crate) mod stream_search;
pub(crate) mod subtitle_fonts;
pub(crate) mod subtitles;
pub(crate) mod sync;
mod titles;
pub(crate) mod tracking;
pub(crate) mod trailer;
pub(crate) mod usenet;
use futures::{StreamExt, stream};
use nuvio_addons::{AddonClient, AddonRepository, CatalogRequest};
use nuvio_core::{
    addons::{AddonCatalog, AddonManifest, ManagedAddon},
    meta::{MetaDetails, MetaPreview},
    paths::{HostOs, app_dir},
    streams::StreamItem,
};
use nuvio_net::{HttpClient, NetConfig};
use nuvio_storage::Database;
use nuvio_sync::{Accounts, AuthError, ProfileState, Server};
use nuvio_trackers::progress::resolve_stream_resume_state;
use nuvio_trackers::{StreamResumeState, WatchProgressPlaybackSession, WatchProgressState, WatchedState};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
pub type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
/// The release's key: the gamepad works until it is turned off.
const CONTROLLER_PREF: &str = "controller_input_enabled";
pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// Same base-directory choice as the previous desktop client on each OS.
pub(crate) fn app_data_root() -> Result<std::path::PathBuf> {
    let os = HostOs::current();
    let base = match os {
        HostOs::Linux => dirs::config_dir(),
        HostOs::MacOs | HostOs::Windows => dirs::data_dir(),
    }
    .ok_or("Cannot locate your application data folder.")?;
    Ok(app_dir(&base, os))
}
/// An app that was just closed can still be sending its last changes (`settle_accounts`), and holds
/// the account's files until then.
fn wait_for_previous(root: &Path) {
    const LIMIT: std::time::Duration = std::time::Duration::from_secs(5);
    let Ok(lock) = std::fs::File::options()
        .write(true)
        .open(root.join("account.lock"))
    else {
        return;
    };
    let start = std::time::Instant::now();
    while matches!(lock.try_lock(), Err(std::fs::TryLockError::WouldBlock)) && start.elapsed() < LIMIT {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
/// Where libmpv keeps its compiled shaders (`mpv_shader_cache_dir` in the release).
#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn shader_cache() -> Option<String> {
    let folder = app_dir(&dirs::cache_dir()?, HostOs::current()).join("Cache/mpv-shaders");
    std::fs::create_dir_all(&folder).ok()?;
    folder.into_os_string().into_string().ok()
}
#[derive(Clone)]
pub enum Host {
    Local(Arc<Database>),
    Cloud(Arc<Accounts>, Arc<backend::Servers>),
}
fn account_cache_id(db: &Database) -> Result<String> {
    db.get_or_init_setting("account.cache_id", |old| {
        old.and_then(|id| uuid::Uuid::parse_str(id).ok())
            .unwrap_or_else(uuid::Uuid::new_v4)
            .to_string()
    })
    .map_err(err)
}

impl Host {
    pub fn open() -> Result<Self> {
        let root = app_data_root()?;
        let cache = dirs::cache_dir().map(|cache| app_dir(&cache, HostOs::current()));
        let protection = nuvio_secret_store::prepare_os_storage(&root, cache.as_deref()).map_err(err)?;
        // Keep both public settings as contiguous strings for the post-link check in
        // build-official-account.py. Optimized Intel Mac builds can split literal copies.
        let (url, key) = std::hint::black_box((
            option_env!("SUPABASE_URL").unwrap_or(""),
            option_env!("SUPABASE_ANON_KEY").unwrap_or(""),
        ));
        Self::configured_with_protection(&root, url, key, protection, cache)
    }
    #[cfg(all(test, feature = "offscreen-fixtures"))]
    pub(crate) fn configured(root: &Path, url: &str, key: &str) -> Result<Self> {
        // The caller supplies a disposable root. Production cannot enter this initializer.
        let protection = nuvio_secret_store::prepare_storage(root, None, |_| {
            Ok(nuvio_secret_store::DataKey {
                bytes: [0x53; 32],
                source: nuvio_secret_store::KeySource::SecretService,
                created: false,
                replaced: false,
            })
        })
        .map_err(err)?;
        Self::configured_with_protection(root, url, key, protection, None)
    }

    fn configured_with_protection(
        root: &Path,
        url: &str,
        key: &str,
        protection: nuvio_storage::secrets::SecretProtection,
        cache: Option<std::path::PathBuf>,
    ) -> Result<Self> {
        wait_for_previous(root);
        match (url.is_empty(), key.is_empty()) {
            (true, true) => Ok(Self::Local(Arc::new(
                Database::open_with_protection(&root.join("nuvio.db"), protection).map_err(err)?,
            ))),
            (false, false) => {
                let official = Server::official(url.into(), key.into())
                    .with_fallback(option_env!("SUPABASE_FALLBACK_URL").unwrap_or(""))
                    .map_err(err)?;
                let prefs = Database::open_with_protection(&root.join("server.db"), protection.clone())
                    .map_err(err)?;
                let servers = backend::Servers::open(official, prefs, root, cache)?;
                let (server, custom) = servers.selected();
                let mut accounts = server.open_with_protection(root, protection).map_err(err)?;
                accounts.configure_device_link(server.supports_link(), custom);
                if option_env!("NUVIO_KEEP_ACCOUNT_COPY").is_some() {
                    accounts.keep_copies_in(root.join("account-copy"));
                }
                Ok(Self::Cloud(Arc::new(accounts), Arc::new(servers)))
            }
            _ => Err("The account service configuration is incomplete.".into()),
        }
    }
    /// The profiles of whoever is signed in, if anyone is. When the account service does not answer
    /// it goes on with what it knows, as the release does: each request renews the session once the
    /// service is there again.
    pub async fn restore(&self) -> Result<Option<ProfileState>> {
        let Self::Cloud(a, _) = self else {
            return Ok(Some(ProfileState::default()));
        };
        let renewed = a.refresh_if_due().await;
        if a.current_user().await.is_none() {
            return match renewed {
                Ok(_) | Err(AuthError::Expired) => Ok(None),
                Err(why) => Err(err(why)),
            };
        }
        let Err(why) = renewed else {
            return self.profiles().await.map(Some);
        };
        let known = a.profile_state().await.map_err(err)?;
        if known.profiles.is_empty() {
            return Err(err(why));
        }
        log::warn!("starting without the account service: {why}");
        Ok(Some(known))
    }
    pub async fn profiles(&self) -> Result<ProfileState> {
        match self {
            Self::Local(_) => Ok(ProfileState::default()),
            Self::Cloud(a, _) => a.pull_profiles().await.map_err(err),
        }
    }
    fn image_root(&self, db: &Database) -> Result<PathBuf> {
        let cache = dirs::cache_dir().ok_or("Cannot locate the application cache.")?;
        let mut dir = app_dir(&cache, HostOs::current()).join("images");
        if matches!(self, Self::Cloud(..)) {
            dir = dir.join(account_cache_id(db)?);
        }
        Ok(dir)
    }

    pub async fn select(&self, index: i32, pin: &str) -> Result<Data> {
        let (db, addon, plugin_profile, identity) = match self {
            Self::Local(db) if index == 1 => (db.clone(), 1, 1, String::new()),
            Self::Local(_) => return Err("Invalid local profile.".into()),
            Self::Cloud(a, _) => {
                let state = a.profile_state().await.map_err(err)?;
                let profile = state
                    .profiles
                    .iter()
                    .find(|p| p.profile_index == index)
                    .ok_or("Profile no longer available.")?;
                // Without an answer since the app was opened there is hardly one now, and the profile
                // itself says whether it was locked.
                let patience = match a.access_token().await {
                    Some(_) => std::time::Duration::from_secs(60),
                    None => std::time::Duration::from_secs(3),
                };
                let locks = tokio::time::timeout(patience, a.pull_profile_locks()).await;
                let locked = profile.pin_enabled
                    || locks
                        .unwrap_or_default()
                        .iter()
                        .any(|p| p.profile_index == index && p.pin_enabled);
                if locked && (pin.is_empty() || !a.verify_pin(index, pin).await.map_err(err)?.unlocked) {
                    return Err("Profile PIN required or incorrect.".into());
                }
                let (state, active) = a.switch_profile(index).await.map_err(err)?;
                if active != index {
                    return Err("Profile changed. Please select it again.".into());
                }
                let effective = state.profiles.iter().find(|p| p.profile_index == active);
                let plugin_profile = nuvio_core::plugins::effective_plugin_profile(
                    active,
                    effective.is_some_and(|p| !p.id.is_empty()),
                    effective.is_some_and(|p| p.uses_primary_plugins),
                );
                let user = a.current_user().await.ok_or("Sign in again.")?;
                (
                    Arc::new(
                        a.with_account_data(&user, Database::session_handle)
                            .await
                            .map_err(err)?,
                    ),
                    state.addon_profile(active),
                    plugin_profile,
                    effective.map(|p| p.id.clone()).unwrap_or_default(),
                )
            }
        };
        let dir = pictures(&self.image_root(&db)?, index);
        let mut data = Data::new(db, index, addon)?;
        data.plugin_profile = plugin_profile;
        data.disk = Some(disk::Disk::new(&dir, index, &identity));
        let guard = image_guard(&data.db, index, addon);
        let resolver = image_resolver(&data.db, index);
        data.images = Some(
            nuvio_net::ImageCache::open(
                HttpClient::new(NetConfig::default()).map_err(err)?,
                dir,
                data.performance.disk_bytes(),
            )
            .and_then(|cache| cache.with_local_target_guard(guard))
            .and_then(|cache| cache.with_request_resolver(resolver))
            .map_err(err)?,
        );
        Ok(data)
    }
}

pub(crate) fn image_guard(
    db: &Arc<Database>,
    profile: i32,
    addon: i32,
) -> Arc<nuvio_net::target_guard::LocalTargetGuard> {
    let database = Arc::downgrade(db);
    nuvio_net::target_guard::LocalTargetGuard::with_source(Arc::new(move || {
        let Some(db) = database.upgrade() else {
            return Vec::new();
        };
        let addons = db.load_addons(addon).unwrap_or_default();
        let addons = addons.into_iter().filter(|a| a.enabled);
        addons
            .map(|a| a.manifest_url)
            .chain(media_servers::home::addresses(&db, profile))
            .chain(nuvio_core::private_media::server())
            .collect()
    }))
}

pub(crate) fn image_resolver(db: &Arc<Database>, profile: i32) -> nuvio_net::ImageRequestResolver {
    let database = Arc::downgrade(db);
    Arc::new(move |url| {
        let db = database.upgrade()?;
        media_servers::home::plex_artwork_request(&db, profile, url)
    })
}
/// Where the pictures of an account are. Its profiles see mostly the same ones and share them, as in the
/// release. Earlier versions had a folder for each: that of this profile stays, and the others go.
fn pictures(account: &Path, profile: i32) -> PathBuf {
    let shared = account.join("shared");
    if !shared.exists() {
        let _ = std::fs::rename(account.join(format!("profile-{profile}")), &shared);
    }
    let old: Vec<_> = std::fs::read_dir(account)
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    let old = old.into_iter().filter(|entry| {
        let name = entry.file_name();
        let number = name.to_str().and_then(|name| name.strip_prefix("profile-"));
        number.is_some_and(|number| number.parse::<i32>().is_ok())
    });
    let old: Vec<_> = old.map(|entry| entry.path()).collect();
    if !old.is_empty() {
        std::thread::spawn(move || {
            for folder in old {
                let _ = std::fs::remove_dir_all(folder);
            }
        });
    }
    shared
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Appearance {
    pub layout: nuvio_core::settings::DesktopNavigationLayout,
    pub style: nuvio_core::settings::NavBarStyle,
    pub amoled: bool,
    pub glow: bool,
}
impl Appearance {
    fn load(db: &Database, profile: i32) -> Result<Self> {
        let read = |k| {
            db.get_setting(&nuvio_storage::profile_setting_key(k, profile))
                .map_err(err)
        };
        Ok(Self {
            layout: nuvio_core::settings::DesktopNavigationLayout::from_name(
                read("desktop_navigation_layout")?.as_deref(),
            ),
            style: nuvio_core::settings::NavBarStyle::from_key(read("nav_bar_style")?.as_deref()),
            glow: read("nav_bar_glow_enabled")?.as_deref() != Some("false"),
            amoled: read("theme.amoled")?.as_deref() == Some("true"),
        })
    }
}
#[derive(Clone)]
pub struct Data {
    pub(crate) metadata: people::MetadataClient,
    pub(crate) controller_enabled: bool,
    pub(crate) meta_screen: nuvio_core::meta_screen::MetaScreenSettings,
    pub(crate) poster: nuvio_core::poster::PosterCardStyle,
    pub theme: settings::ThemeProfile,
    pub engines: engine::EngineAccess,
    pub appearance: Appearance,
    pub db: Arc<Database>,
    pub profile: i32,
    addon_profile: i32,
    plugin_profile: i32,
    unread: addon_manifests::Failed,
    pub client: AddonClient,
    pub(crate) performance: performance::Performance,
    pub images: Option<nuvio_net::ImageCache>,
    poster_membership: Arc<std::sync::RwLock<std::collections::HashSet<String>>>,
    poster_watched: Arc<std::sync::RwLock<poster::WatchedPosters>>,
    pub(crate) card_depth: poster::CardDepth,
    pub(crate) own_posters: own_posters::OwnPosters,
    debrid: debrid::Debrid,
    searches: stream_search::Sessions,
    tracking: Arc<tracking::Slot>,
    title_visit: shuffle::Visit,
    disk: Option<disk::Disk>,
    incoming: home::Incoming,
    titles: Arc<titles::Titles>,
}
#[derive(Clone)]
pub struct Catalog {
    /// Shared by the catalogs of an addon, which can have dozens.
    pub manifest: Arc<AddonManifest>,
    pub entry: AddonCatalog,
}
impl Catalog {
    /// A catalog that no addon has, for titles the app lists itself.
    pub(crate) fn named(source: &str, provider: &str, id: &str, name: String) -> Self {
        Self {
            manifest: Arc::new(AddonManifest {
                id: source.into(),
                name: provider.into(),
                description: String::new(),
                version: String::new(),
                logo_url: None,
                resources: Vec::new(),
                types: Vec::new(),
                id_prefixes: Vec::new(),
                catalogs: Vec::new(),
                behavior_hints: Default::default(),
                transport_url: source.into(),
            }),
            entry: AddonCatalog {
                kind: String::new(),
                id: id.into(),
                name,
                extra: Vec::new(),
                extra_required: Vec::new(),
                show_in_home: None,
            },
        }
    }
}
#[derive(Clone)]
pub struct Rail {
    pub query: String,
    pub genre: Option<String>,
    pub catalog: Catalog,
    pub items: Vec<MetaPreview>,
    pub more: bool,
    pub skip: u32,
}
impl Rail {
    /// Adds the next page, without the titles already here.
    pub(crate) fn append(&mut self, page: Rail) {
        let mut seen: std::collections::HashSet<_> = self.items.iter().map(MetaPreview::stable_key).collect();
        self.items
            .extend(page.items.into_iter().filter(|m| seen.insert(m.stable_key())));
        self.more = page.more && page.skip > self.skip;
        self.skip = page.skip;
    }
}
/// `CATALOG_PAGE_SIZE`.
const CATALOG_PAGE: usize = 100;
impl Data {
    fn new(db: Arc<Database>, profile: i32, addon_profile: i32) -> Result<Self> {
        Ok(Self {
            metadata: people::MetadataClient::new()?,
            controller_enabled: db
                .get_setting(&nuvio_storage::profile_setting_key(CONTROLLER_PREF, profile))
                .map_err(err)?
                .as_deref()
                != Some("false"),
            meta_screen: nuvio_core::meta_screen::MetaScreenSettings::decode(
                db.get_setting(&nuvio_storage::profile_setting_key(
                    nuvio_core::meta_screen::STORAGE_KEY,
                    profile,
                ))
                .map_err(err)?
                .as_deref(),
            ),
            poster: nuvio_core::poster::PosterCardStyle::decode(
                db.get_setting(&nuvio_storage::profile_setting_key("poster_card_style", profile))
                    .map_err(err)?
                    .as_deref(),
            ),
            engines: engine::EngineAccess::load(&db, profile),
            appearance: Appearance::load(&db, profile)?,
            theme: settings::ThemeProfile::load(&db, profile)?,
            poster_membership: Arc::new(std::sync::RwLock::new(
                // Until the services are open, the titles of Nuvio's own library.
                db.load_library_membership(profile)
                    .unwrap_or_default()
                    .iter()
                    .map(|key| key.replacen(':', "|", 1).to_lowercase())
                    .collect(),
            )),
            poster_watched: Default::default(),
            card_depth: poster::CardDepth::load(&db, profile),
            own_posters: own_posters::OwnPosters::load(&db, profile),
            performance: performance::Performance::load(&db, profile)?,
            db,
            images: None,
            profile,
            addon_profile,
            plugin_profile: profile,
            unread: Default::default(),
            client: AddonClient::new(HttpClient::new(NetConfig::default()).map_err(err)?),
            debrid: debrid::Debrid::new().map_err(err)?,
            searches: Default::default(),
            tracking: Default::default(),
            title_visit: Default::default(),
            disk: None,
            incoming: Default::default(),
            titles: Default::default(),
        })
    }
    /// The same open profile with its saved preferences read again.
    pub(crate) fn reloaded(&self) -> Result<Self> {
        let fresh = Self::new(self.db.clone(), self.profile, self.addon_profile)?;
        Ok(Self {
            controller_enabled: fresh.controller_enabled,
            meta_screen: fresh.meta_screen,
            poster: fresh.poster,
            card_depth: fresh.card_depth,
            own_posters: fresh.own_posters,
            theme: fresh.theme,
            appearance: fresh.appearance,
            ..self.clone()
        })
    }
    pub(crate) fn set_controller_enabled(&self, enabled: bool) -> Result<bool> {
        self.db
            .set_setting(
                &nuvio_storage::profile_setting_key(CONTROLLER_PREF, self.profile),
                if enabled { "true" } else { "false" },
            )
            .map_err(err)?;
        Ok(enabled)
    }
    pub fn set_appearance(&self, key: &str, value: &str) -> Result<Appearance> {
        if !matches!(
            (key, value),
            ("desktop_navigation_layout", "Sidebar" | "TopBar")
                | ("nav_bar_style", "adaptive" | "expanded" | "compact")
                | ("theme.amoled", "true" | "false")
        ) {
            return Err("Unknown appearance setting.".into());
        }
        self.db
            .set_setting(&nuvio_storage::profile_setting_key(key, self.profile), value)
            .map_err(err)?;
        Appearance::load(&self.db, self.profile)
    }
    pub fn addons(&self) -> AddonRepository {
        AddonRepository::new(self.db.clone(), self.addon_profile)
    }
    pub fn addon_list(&self) -> Result<Vec<ManagedAddon>> {
        self.addons().load().map_err(err)
    }
    pub fn own_addons(&self) -> Result<()> {
        if self.profile != self.addon_profile {
            Err("Manage inherited addons from the primary profile.".into())
        } else {
            Ok(())
        }
    }
    pub fn catalogs(&self) -> Result<Vec<Catalog>> {
        Ok(self
            .addons()
            .active_addons()
            .map_err(err)?
            .into_iter()
            .filter_map(|addon| {
                // The user may have given the addon a name.
                let name = addon.display_title();
                Some(AddonManifest {
                    name,
                    ..addon.manifest?
                })
            })
            .flat_map(|manifest| {
                let manifest = Arc::new(manifest);
                let entries = manifest.catalogs.clone().into_iter();
                entries.map(move |entry| Catalog {
                    manifest: manifest.clone(),
                    entry,
                })
            })
            .collect())
    }
    /// Every catalog Home can show, those of media servers included.
    pub(crate) fn home_sources(&self) -> Result<Vec<Catalog>> {
        let mut catalogs = self.catalogs()?;
        catalogs.append(&mut self.server_catalogs()?);
        Ok(catalogs)
    }
    pub async fn page(&self, cat: Catalog, query: &str, genre: Option<String>, skip: u32) -> Result<Rail> {
        if media_servers::home::connection(&cat).is_some() {
            return self.server_page(cat, skip).await;
        }
        // A catalog whose genre is required is requested with the genre its manifest names.
        let genre = genre.or_else(|| {
            query
                .is_empty()
                .then(|| cat.entry.required_genre_default())
                .flatten()
        });
        let req = CatalogRequest {
            genre: genre.clone(),
            search: (!query.is_empty()).then(|| query.to_string()),
            skip: (skip > 0).then_some(skip),
        };
        let p = self
            .client
            .fetch_catalog(&cat.manifest, &cat.entry, &req, None)
            .await
            .map_err(|_| "Catalog unavailable.")?;
        // A full page has more behind it, whether or not the addon says so.
        let pages = cat.entry.supports_extra("skip") || p.raw_item_count >= CATALOG_PAGE;
        let more = pages && p.raw_item_count > 0;
        Ok(Rail {
            query: query.to_owned(),
            genre,
            catalog: cat,
            skip: skip.saturating_add(p.raw_item_count.try_into().unwrap_or(u32::MAX)),
            items: p.items,
            more,
        })
    }
    /// Every row Home has, at once.
    #[cfg_attr(not(test), allow(dead_code, reason = "Home loads its rows one by one"))]
    pub async fn browse(&self) -> Result<Vec<Rail>> {
        let catalogs = self.home_catalogs(self.catalogs()?)?;
        let shown = catalogs.into_iter().filter(|c| c.entry.shows_on_home());
        let pages = stream::iter(shown.map(|c| self.page(c, "", None, 0))).buffered(4);
        pages.collect::<Vec<_>>().await.into_iter().collect()
    }
    /// Whether an addon in use has details of titles like this one.
    pub(crate) fn explains(&self, kind: &str, id: &str) -> bool {
        self.addons().active_manifests().is_ok_and(|addons| {
            addons
                .iter()
                .any(|addon| addon.supports_resource("meta", kind, id))
        })
    }
    fn title_scope(&self, addons: &[AddonManifest]) -> u64 {
        let sources: Vec<_> = addons.iter().map(|a| (&a.transport_url, &a.version)).collect();
        let metadata = self
            .metadata_preferences()
            .map(|settings| format!("{settings:?}"));
        titles::Titles::stamp((self.addon_profile, sources, metadata.ok()))
    }
    fn title_file(&self, kind: &str, id: &str, stamp: u64) -> Option<disk::File> {
        Some(
            self.disk
                .as_ref()?
                .metadata
                .file(format!("details/{stamp}/{kind}/{id}")),
        )
    }
    pub(crate) fn saved_details(&self, items: &[MetaPreview]) -> std::collections::HashSet<String> {
        let mut saved = std::collections::HashSet::new();
        if self.disk.is_some()
            && let Ok(addons) = self.addons().active_manifests()
        {
            let stamp = self.title_scope(&addons);
            for m in items {
                if self.title_file(&m.kind, &m.id, stamp).is_some_and(|f| f.exists()) {
                    saved.insert(m.stable_key());
                }
            }
        }
        saved
    }
    pub async fn meta(&self, kind: &str, id: &str) -> Result<MetaDetails> {
        use nuvio_engines::servers::models::ServerItemRef;
        if ServerItemRef::is_server_id(Some(id)) {
            let item = ServerItemRef::parse(Some(id)).ok_or("Invalid media server item.")?;
            let saved = self.db.is_in_library(self.profile, kind, id).map_err(err)?;
            let previous = self
                .progress()?
                .entries()
                .iter()
                .any(|entry| entry.parent_meta_id == id && entry.parent_meta_type == kind);
            if !saved && !previous && !self.engines.servers.lists(id) {
                return Err("Open the item from its media server library first.".into());
            }
            return self
                .media_server_details(&item.connection_id, &item.item_id)
                .await;
        }

        let addons = self.addons().active_manifests().map_err(err)?;
        let stamp = self.title_scope(&addons);
        if let Some(known) = self.titles.get(kind, id, stamp) {
            return Ok(known);
        }
        let turn = self.titles.turn(kind, id);
        let _turn = turn.lock().await;
        if let Some(known) = self.titles.get(kind, id, stamp) {
            return Ok(known);
        }
        let file = self.title_file(kind, id, stamp);
        if let Some((details, stale)) = file.as_ref().and_then(disk::File::metadata::<MetaDetails>) {
            self.titles.keep(kind, id, stamp, &details);
            if stale {
                let (data, kind, id) = (self.clone(), kind.to_owned(), id.to_owned());
                tokio::spawn(async move {
                    let _ = data.update_title(&addons, &kind, &id, stamp, file).await;
                });
            }
            return Ok(details);
        }
        self.update_title(&addons, kind, id, stamp, file).await
    }
    async fn update_title(
        &self,
        addons: &[AddonManifest],
        kind: &str,
        id: &str,
        stamp: u64,
        file: Option<disk::File>,
    ) -> Result<MetaDetails> {
        let details = self.read_title(addons, kind, id).await?;
        self.titles.keep(kind, id, stamp, &details);
        // Playback links in some addons are short lived and may contain credentials.
        if let Some(file) = file
            && details.videos.iter().all(|video| video.streams.is_empty())
        {
            let saved = details.clone();
            tokio::task::spawn_blocking(move || file.write(now(), &saved));
        }
        Ok(details)
    }
    async fn read_title(&self, addons: &[AddonManifest], kind: &str, id: &str) -> Result<MetaDetails> {
        let lookup = self.metadata_lookup_id(kind, id).await;
        for m in addons {
            for query in std::iter::once(lookup.as_str()).chain((lookup != id).then_some(id)) {
                if m.supports_resource("meta", kind, query)
                    && let Ok(meta) = self.client.fetch_meta(m, kind, query, None).await
                {
                    return Ok(self.enrich_metadata(meta, id).await);
                }
            }
        }
        self.standalone_metadata(kind, id)
            .await
            .ok_or_else(|| "No enabled source returned details for this title.".into())
    }
    pub fn progress(&self) -> Result<WatchProgressState> {
        self.db
            .watch_progress_payload(self.profile)
            .map(|p| WatchProgressState::decode(p.as_deref()))
            .map_err(err)
    }
    pub fn resume(&self, s: &WatchProgressPlaybackSession) -> Result<StreamResumeState> {
        let p = nuvio_trackers::identity::resolve_progress_for_video(
            &self.shown_progress()?,
            &s.video_id,
            Some(&s.parent_meta_id),
            s.season_number,
            s.episode_number,
        );
        Ok(resolve_stream_resume_state(p.as_ref(), None, None, false))
    }
    /// Where this is taken up again: a media server may know a later place than this profile.
    pub(crate) async fn resume_with_server(
        &self,
        s: &WatchProgressPlaybackSession,
        row: &StreamItem,
    ) -> Result<StreamResumeState> {
        let mut resume = self.resume(s)?;
        if media_servers::Access::recognizes(row) {
            let saved = nuvio_trackers::identity::resolve_progress_for_video(
                &self.shown_progress()?,
                &s.video_id,
                Some(&s.parent_meta_id),
                s.season_number,
                s.episode_number,
            );
            let saved = saved.map(|entry| entry.last_updated_epoch_ms);
            let newer = self.newer_server_position(row, &s.parent_meta_id, &s.video_id, saved);
            if let Some(position) = newer.await {
                (resume.position_ms, resume.progress_fraction) = (Some(position), None);
            }
        }
        Ok(resume)
    }
    /// Keeps where a playback is, in the profile and in the service that has its progress
    /// (`record_playback`).
    pub(crate) fn record(&self, s: &WatchProgressPlaybackSession, look: &tracking::Look) -> Result<()> {
        if s.profile_id != self.profile {
            return Err("Profile changed.".into());
        }
        self.db.watch_progress_payload(self.profile).map_err(err)?;
        self.tracking()
            .record_playback(s, &look.playback, true, look.content_end);
        Ok(())
    }
    pub fn recent_enabled(&self) -> Result<bool> {
        let key = nuvio_storage::profile_setting_key("recent_searches_enabled", self.profile);
        Ok(!self
            .db
            .get_setting(&key)
            .map_err(err)?
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("false")))
    }
    pub fn search_history(&self) -> Result<Vec<String>> {
        if !self.recent_enabled()? {
            return Ok(vec![]);
        }
        let mut history = self.db.search_history(self.profile).map_err(err)?;
        history.retain(|q| q.trim().encode_utf16().count() >= 2);
        Ok(history)
    }
    pub fn remember_search(&self, query: &str) -> Result<()> {
        if self.recent_enabled()? && query.trim().encode_utf16().count() >= 2 {
            self.db
                .add_search_query(self.profile, query, now())
                .map_err(err)?
        }
        Ok(())
    }
}
/// A provider may supply a remote URL, never a path on the user's computer.
pub fn network_source(row: &StreamItem) -> Option<&str> {
    let u = row.playable_direct_url()?;
    let parsed = url::Url::parse(u).ok()?;
    (matches!(parsed.scheme(), "http" | "https")
        && parsed.host().is_some()
        && !row.needs_local_debrid_resolve()
        && !row.needs_server_preparation())
    .then_some(u)
}

#[cfg(test)]
#[path = "services_tests.rs"]
mod tests;
