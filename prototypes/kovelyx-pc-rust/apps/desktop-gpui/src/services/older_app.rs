//! What Nuvio Compose, the app before this one, has on this computer (`legacy_import`). Its folder is
//! only read. Nothing is brought in while an account is signed in: it would replace what the account
//! keeps for every device.
use super::{Data, Result, err, external_player, settings::HOME_CATALOG};
use nuvio_core::{addons::ManagedAddon, home_catalog::HomeCatalogSettings};
use nuvio_storage::{LegacyDesktopStorage, LegacySnapshot, StorageError, legacy::default_legacy_dir};
use nuvio_sync::Accounts;
use std::{collections::HashSet, path::PathBuf};

pub(crate) const SIGNED_IN: &str =
    "Sign out of your Nuvio account to import: imported data would replace what your account syncs.";
/// How many addons are asked for their manifest at once.
const AT_ONCE: usize = 4;

/// `LegacyImportSummary`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct OlderApp {
    pub(crate) folder: Option<String>,
    /// What is there to bring in, in one line. There is none without a folder of that app.
    pub(crate) found: Option<String>,
    pub(crate) signed_in: bool,
    pub(crate) imported: bool,
}

impl Data {
    /// Looks for the older app, and brings in what it has when `import` is set.
    pub(crate) async fn older_app(&self, accounts: Option<&Accounts>, import: bool) -> Result<OlderApp> {
        let user = match accounts {
            Some(accounts) => accounts.current_user().await,
            None => None,
        };
        let signed_in = user.is_some_and(|user| !user.is_anonymous);
        self.older_app_in(default_legacy_dir(), signed_in, import).await
    }

    async fn older_app_in(&self, folder: Option<PathBuf>, signed_in: bool, import: bool) -> Result<OlderApp> {
        if import && signed_in {
            return Err(SIGNED_IN.into());
        }
        let mut older = OlderApp {
            folder: folder.as_ref().map(|folder| folder.display().to_string()),
            signed_in,
            ..Default::default()
        };
        let storage = folder
            .map(LegacyDesktopStorage::new)
            .filter(LegacyDesktopStorage::exists);
        let Some(storage) = storage else {
            return Ok(older);
        };
        let mut there = storage.snapshot(self.profile).map_err(err)?;
        // A layout that cannot be read would be brought in as an empty one.
        there.home_catalog_settings = there
            .home_catalog_settings
            .filter(|saved| serde_json::from_str::<HomeCatalogSettings>(saved).is_ok());
        let failed = if import { self.bring_in(&there).await? } else { 0 };
        older.imported = import;
        older.found = Some(in_words(&there, failed));
        Ok(older)
    }

    /// Returns how many addons did not answer. They are installed all the same.
    async fn bring_in(&self, there: &LegacySnapshot) -> Result<usize> {
        let mut addons = Vec::new();
        for some in there.addons.chunks(AT_ONCE) {
            let asked = some.iter().map(|addon| async move {
                let (address, enabled) = (addon.url.clone(), addon.enabled);
                match self.client.fetch_manifest(&address, true).await {
                    Ok(manifest) => ManagedAddon {
                        manifest: Some(manifest.clone()),
                        ..ManagedAddon::pending(manifest.transport_url, enabled)
                    },
                    Err(why) => ManagedAddon {
                        error_message: Some(why.to_string()),
                        ..ManagedAddon::pending(address, enabled)
                    },
                }
            });
            addons.extend(futures::future::join_all(asked).await);
        }
        let mut seen = HashSet::new();
        addons.retain(|addon| seen.insert(addon.manifest_url.clone()));
        // An app without addons does not take away the ones there are here.
        if !addons.is_empty() {
            self.addons().replace_all(&addons).map_err(err)?;
        }
        let failed = addons
            .iter()
            .filter(|addon| addon.error_message.is_some())
            .count();

        let flag = |on: bool| on.to_string();
        let player = there.player_settings.as_ref();
        let writes = [
            ("theme.key", there.theme.map(|theme| theme.key().to_owned())),
            ("theme.amoled", there.amoled.map(flag)),
            (
                "theme.custom",
                there.custom_theme_colors.map(|colors| colors.encode()),
            ),
            (
                "desktop_navigation_layout",
                there.navigation_layout.map(|layout| layout.name().to_owned()),
            ),
            (
                "nav_bar_style",
                there.nav_bar_style.map(|style| style.key().to_owned()),
            ),
            (
                external_player::ENABLED,
                player.map(|player| flag(player.external_player_enabled)),
            ),
            (
                external_player::FORWARD_SUBTITLES,
                player.map(|player| flag(player.external_player_forward_subtitles)),
            ),
            (
                external_player::SELECTED,
                player.and_then(|player| player.external_player_id.clone()),
            ),
        ];
        let writes: Vec<_> = writes.into_iter().filter(|(_, value)| value.is_some()).collect();
        self.write_settings(&writes)?;
        if let Some(saved) = &there.home_catalog_settings {
            let layout = HomeCatalogSettings::decode(Some(saved)).encode();
            let layout = serde_json::from_str(&layout).map_err(err)?;
            let replace = |saved: &mut serde_json::Value| {
                *saved = layout;
                Ok::<_, StorageError>(())
            };
            debug_assert_eq!(HOME_CATALOG, "home_catalog_settings");
            self.db
                .update_native_home_catalog_payload(self.profile, replace)
                .map_err(err)?;
        }
        for title in &there.library {
            self.db.upsert_library_item(self.profile, title).map_err(err)?;
        }
        Ok(failed)
    }
}

fn in_words(there: &LegacySnapshot, failed: usize) -> String {
    let parts = [
        Some(format!("{} addons", there.addons.len())),
        Some(format!("{} library items", there.library.len())),
        there.theme.map(|theme| format!("theme {}", theme.key())),
        there
            .amoled
            .map(|on| format!("AMOLED {}", if on { "on" } else { "off" })),
        there
            .nav_bar_style
            .map(|style| format!("nav bar {}", style.key())),
        there
            .home_catalog_settings
            .is_some()
            .then(|| "home catalog settings".into()),
        there.player_settings.is_some().then(|| "player settings".into()),
        (failed > 0).then(|| format!("{failed} addons could not be refreshed")),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn older(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("nuvio-gpui-older-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let store = |name: &str, text: &str| {
            std::fs::write(folder.join(format!("{name}.properties")), text).unwrap();
        };
        // Nothing listens there, so the addon does not answer.
        store(
            "nuvio_addons",
            "installed_addon_urls_1=[\"http\\://127.0.0.1\\:9/manifest.json\"]\n\
             addon_enabled_states_1={\"http\\://127.0.0.1\\:9/manifest.json\"\\:false}\n",
        );
        store(
            "nuvio_theme_settings",
            "selected_theme_1=OCEAN\namoled_enabled_1=true\nnav_bar_style_1=compact\n",
        );
        store(
            "nuvio_library",
            "library_1={\"items\"\\:[{\"id\"\\:\"made-up\",\"type\"\\:\"movie\",\"name\"\\:\"Made up\",\"savedAtEpochMs\"\\:5}]}\n",
        );
        store(
            "nuvio_home_catalog_settings",
            "home_catalog_settings_1={\"heroEnabled\"\\:false,\"items\"\\:[]}\n",
        );
        store("nuvio_player_settings", "external_player_enabled_1=true\n");
        folder
    }
    fn data() -> Data {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let data = Data::new(db, 1, 1).unwrap();
        data.set("pause_overlay_enabled", true);
        data
    }

    #[tokio::test]
    async fn everything_the_older_app_has_is_brought_in_and_nothing_else_changes() {
        let (folder, data) = (older("guest"), data());
        let look = data
            .older_app_in(Some(folder.clone()), false, false)
            .await
            .unwrap();
        let there = "1 addons · 1 library items · theme OCEAN · AMOLED on · nav bar compact · home catalog settings · player settings";
        assert_eq!((look.found.as_deref(), look.imported), (Some(there), false));
        assert!(data.addon_list().unwrap().is_empty());
        assert_eq!(data.preference("theme.key").unwrap(), None);

        let done = data
            .older_app_in(Some(folder.clone()), false, true)
            .await
            .unwrap();
        let failed = format!("{there} · 1 addons could not be refreshed");
        assert_eq!((done.found, done.imported), (Some(failed), true));
        let addons = data.addon_list().unwrap();
        assert_eq!((addons.len(), addons[0].enabled), (1, false));
        assert!(!data.native_home_settings().unwrap().hero_enabled);
        assert_eq!(data.db.load_library(1).unwrap().len(), 1);
        let said = |key| data.preference(key).unwrap();
        assert_eq!(said("theme.key").as_deref(), Some("OCEAN"));
        assert_eq!(said(external_player::ENABLED).as_deref(), Some("true"));
        assert_eq!(said("pause_overlay_enabled").as_deref(), Some("true"));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[tokio::test]
    async fn an_account_and_a_computer_without_that_app_change_nothing() {
        let (folder, data) = (older("account"), data());
        let refused = data.older_app_in(Some(folder.clone()), true, true).await;
        assert_eq!(refused, Err(SIGNED_IN.into()));
        assert!(data.addon_list().unwrap().is_empty());
        std::fs::remove_dir_all(&folder).unwrap();
        let nothing = data.older_app_in(Some(folder), false, true).await.unwrap();
        assert_eq!((nothing.found, nothing.imported), (None, false));
    }
}
