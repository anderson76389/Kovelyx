//! The profile's settings document (`ProfileSettingsSync`) and its service keys
//! (`ProviderCredentialSync`).
use super::{Halt, Link, Step};
use nuvio_storage::{StorageError, profile_setting_key};
use nuvio_sync::{
    provider_credentials::{self as keys, ProviderCredentialRow},
    settings_blob::{SettingsStore, apply_blob, export_blob},
};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::BTreeMap};

/// The profile's stored settings. A failure is kept until `check`, because a setting that could
/// not be read must not count as one that was removed.
struct Store<'a> {
    link: &'a Link,
    failed: RefCell<Option<StorageError>>,
}
impl<'a> Store<'a> {
    fn new(link: &'a Link) -> Self {
        Self {
            link,
            failed: RefCell::default(),
        }
    }
    fn check(&self) -> Step {
        match self.failed.take() {
            Some(error) => Err(error.into()),
            None => Ok(()),
        }
    }
    fn kept<T: Default>(&self, result: Result<T, StorageError>) -> T {
        result.unwrap_or_else(|error| {
            self.failed.replace(Some(error));
            T::default()
        })
    }
}
impl SettingsStore for Store<'_> {
    fn get(&self, key: &str) -> Option<String> {
        let data = &self.link.data;
        self.kept(data.db.get_setting(&profile_setting_key(key, data.profile)))
    }
    fn set(&self, key: &str, value: Option<&str>) {
        let data = &self.link.data;
        let key = profile_setting_key(key, data.profile);
        self.kept(match value {
            Some(value) => data.db.set_setting(&key, value),
            None => data.db.remove_setting(&key),
        })
    }
}

/// Every setting of a document on its own, by section and key. A section that is one value has an
/// empty key.
type Leaves = BTreeMap<(String, String), Value>;

fn leaves(document: &Value) -> Leaves {
    let mut out = Leaves::new();
    let sections = document.get("features").and_then(Value::as_object);
    for (section, value) in sections.into_iter().flatten() {
        match value.as_object() {
            Some(keys) => out.extend(
                keys.iter()
                    .map(|(key, value)| ((section.clone(), key.clone()), value.clone())),
            ),
            None => {
                out.insert((section.clone(), String::new()), value.clone());
            }
        }
    }
    out
}

/// What `now` has that `base` had not, or had otherwise. `None` is a removed setting.
fn edits(base: &Leaves, now: &Leaves) -> Vec<((String, String), Option<Value>)> {
    let mut out: Vec<_> = now
        .iter()
        .filter(|(key, value)| base.get(key) != Some(value))
        .map(|(key, value)| (key.clone(), Some(value.clone())))
        .collect();
    out.extend(
        base.keys()
            .filter(|key| !now.contains_key(key))
            .map(|key| (key.clone(), None)),
    );
    out
}

fn put(document: &mut Value, (section, key): &(String, String), value: Option<&Value>) {
    let Some(features) = document.get_mut("features").and_then(Value::as_object_mut) else {
        return;
    };
    if key.is_empty() {
        match value {
            Some(value) => features.insert(section.clone(), value.clone()),
            None => features.remove(section),
        };
        return;
    }
    let section = features.entry(section.clone()).or_insert_with(|| json!({}));
    if !section.is_object() {
        *section = json!({});
    }
    let section = section.as_object_mut().expect("an object section");
    match value {
        Some(value) => section.insert(key.clone(), value.clone()),
        None => section.remove(key),
    };
}

pub(super) struct Settings {
    pub ready: bool,
    pub changed: bool,
    /// The settings as the account knows them, as far as they were stored here.
    base: Leaves,
}
impl Settings {
    pub fn open(link: &Link) -> Step<Self> {
        Ok(Self {
            ready: false,
            changed: false,
            base: Self::stored(link)?,
        })
    }

    fn stored(link: &Link) -> Step<Leaves> {
        let store = Store::new(link);
        let now = leaves(&export_blob(&store, None));
        store.check()?;
        Ok(now)
    }

    pub async fn send(&mut self, link: &Link) -> Step {
        if !self.ready || edits(&self.base, &Self::stored(link)?).is_empty() {
            return Ok(());
        }
        self.sync(link).await
    }

    /// Reads the account's document, puts what was changed here over it, stores the result and
    /// sends it when it differs. What the account has and this app does not know stays as it is.
    pub async fn sync(&mut self, link: &Link) -> Step {
        let profile = link.data.profile;
        let remote = link.ask(link.accounts.pull_profile_settings(profile)).await?;
        if remote
            .as_ref()
            .is_some_and(|document| !document.get("features").is_some_and(Value::is_object))
        {
            return Err(Halt::Failed("the settings of the account could not be read"));
        }
        let store = Store::new(link);
        let edits = edits(&self.base, &leaves(&export_blob(&store, None)));
        store.check()?;
        let mut wanted = remote.clone().unwrap_or_else(|| export_blob(&store, None));
        for (key, value) in &edits {
            put(&mut wanted, key, value.as_ref());
        }
        if remote.is_some() && export_blob(&store, Some(&wanted)) != wanted {
            self.changed |= apply_blob(&store, &wanted);
        }
        store.check()?;
        let now = Self::stored(link)?;
        // Until they are sent, the edits stay different from what is remembered.
        let base = std::mem::replace(&mut self.base, now.clone());
        for (key, _) in &edits {
            match base.get(key) {
                Some(value) => self.base.insert(key.clone(), value.clone()),
                None => self.base.remove(key),
            };
        }
        self.ready = true;
        if !edits.is_empty() && remote.as_ref() != Some(&wanted) {
            link.ask(link.accounts.push_profile_settings(profile, &wanted))
                .await?;
        }
        self.base = now;
        Ok(())
    }
}

/// `(provider, field, setting)`.
const KEYS: &[(&str, &str, &str)] = &[
    (keys::PROVIDER_TMDB, keys::PROVIDER_API_KEY_FIELD, "tmdb_api_key"),
    (
        keys::PROVIDER_MDBLIST,
        keys::PROVIDER_API_KEY_FIELD,
        "mdblist_api_key",
    ),
    (
        keys::PROVIDER_DEBRID_TORBOX,
        keys::PROVIDER_API_KEY_FIELD,
        "debrid_torbox_api_key",
    ),
    (
        keys::PROVIDER_DEBRID_PREMIUMIZE,
        keys::PROVIDER_API_KEY_FIELD,
        "debrid_premiumize_api_key",
    ),
    (
        keys::PROVIDER_DEBRID_REALDEBRID,
        keys::PROVIDER_API_KEY_FIELD,
        "debrid_real_debrid_api_key",
    ),
    (
        keys::PROVIDER_ANIMESKIP,
        keys::PROVIDER_CLIENT_ID_FIELD,
        "animeskip_client_id",
    ),
    (
        keys::PROVIDER_INTRODB,
        keys::PROVIDER_API_KEY_FIELD,
        "introdb_api_key",
    ),
];

pub(super) struct Credentials {
    pub ready: bool,
    pub changed: bool,
    /// The value of each of [`KEYS`] at the last exchange.
    base: Vec<String>,
}
impl Credentials {
    pub fn open(link: &Link) -> Step<Self> {
        Ok(Self {
            ready: false,
            changed: false,
            base: Self::stored(link)?,
        })
    }

    fn stored(link: &Link) -> Step<Vec<String>> {
        let store = Store::new(link);
        let now = KEYS
            .iter()
            .map(|(_, _, key)| store.get(key).unwrap_or_default().trim().to_owned())
            .collect();
        store.check()?;
        Ok(now)
    }

    pub async fn send(&mut self, link: &Link) -> Step {
        if !self.ready || self.base == Self::stored(link)? {
            return Ok(());
        }
        self.sync(link).await
    }

    pub async fn sync(&mut self, link: &Link) -> Step {
        let profile = link.data.profile;
        let rows = link.ask(link.accounts.pull_provider_credentials(profile)).await?;
        // One row that cannot be read leaves every key as it is.
        let mut remote = Vec::with_capacity(KEYS.len());
        for (provider, field, _) in KEYS {
            remote.push(
                keys::resolve_remote_credential(&rows, provider, field)
                    .map_err(|_| Halt::Failed("a key of the account could not be read"))?,
            );
        }
        let now = Self::stored(link)?;
        let store = Store::new(link);
        let mut sent = Vec::new();
        for (i, (provider, field, key)) in KEYS.iter().enumerate() {
            if now[i] != self.base[i] {
                sent.push((i, ProviderCredentialRow::with_field(*provider, field, &now[i])));
            } else if now[i] != remote[i] && !(remote[i].is_empty() && link.accounts.only_read()) {
                store.set(
                    key,
                    Some(&remote[i])
                        .filter(|value| !value.is_empty())
                        .map(|v| v.as_str()),
                );
                store.check()?;
                self.base[i].clone_from(&remote[i]);
                self.changed = true;
            }
        }
        self.ready = true;
        if sent.is_empty() {
            return Ok(());
        }
        let updates: Vec<_> = sent.iter().map(|(_, row)| row.clone()).collect();
        let merged = keys::merge_credentials_for_push(&rows, &updates);
        if merged != rows {
            link.ask(link.accounts.push_provider_credentials(profile, &merged))
                .await?;
        }
        for (i, _) in sent {
            self.base[i].clone_from(&now[i]);
        }
        Ok(())
    }
}
