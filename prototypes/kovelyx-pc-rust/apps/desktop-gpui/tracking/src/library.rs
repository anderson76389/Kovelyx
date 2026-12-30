//! The library of the open profile, wherever it is kept. The rules here are those of the `library_*`
//! commands in the fallback app's `api.rs`, which has too much around them to be compiled.
use crate::{
    AppHandle, Manager, Profile, addon_events,
    api::emit_library_changed,
    host::ApiState,
    library_membership::{self, LIBRARY_SERVER_TITLE_UNSUPPORTED, MembershipResolution},
    library_status, mdblist_library, simkl_library,
    trakt_library::{self, TraktLibrary},
};
use futures::FutureExt;
use nuvio_addons::events::AddonLibraryAction;
use nuvio_core::library::{LibraryItem, is_server_item_id};
use nuvio_trackers::{
    tracking::{LibrarySourceMode, TrackingProviderId},
    tracking_media::{TrackingLibraryTab, TrackingRefreshIntent},
    trakt_library::normalize_type,
};
use std::sync::Arc;

/// The account or the source of the library changed under a list manager.
pub const LISTS_CHANGED: &str = mdblist_library::LIST_CONTEXT_CHANGED;

/// The titles of a service's library, one section for each of its lists that has any.
pub struct Library {
    pub source: LibrarySourceMode,
    pub items: Vec<LibraryItem>,
    pub sections: Vec<Section>,
    pub loaded: bool,
    pub loading: bool,
    pub error: Option<String>,
}
pub struct Section {
    pub key: String,
    pub title: String,
    pub items: Vec<LibraryItem>,
}

/// The lists of a title by their keys, and whether it is in them.
pub type Lists = indexmap::IndexMap<String, bool>;

/// What a save did besides adding the title (`TrackingMembershipApplyResult`).
#[derive(Default)]
pub struct Saved {
    pub rewrites: Vec<MembershipResolution>,
    /// The status a title new to Nuvio's own library starts with.
    pub status: Option<&'static str>,
}

fn privacy(public: bool) -> &'static str {
    if public { "PUBLIC" } else { "PRIVATE" }
}

fn provider(api: &Arc<ApiState>) -> Option<TrackingProviderId> {
    if trakt_library::is_active(api) {
        Some(TrackingProviderId::Trakt)
    } else if mdblist_library::is_active(api) {
        Some(TrackingProviderId::MdbList)
    } else if simkl_library::is_active(api) {
        Some(TrackingProviderId::Simkl)
    } else {
        None
    }
}

fn kept_by(app: &AppHandle, api: &Arc<ApiState>, provider: TrackingProviderId, id: &str, kind: &str) -> bool {
    match provider {
        TrackingProviderId::Trakt => {
            let trakt = app.state::<TraktLibrary>().snapshot(api);
            trakt.contains(id, Some(kind))
        }
        TrackingProviderId::MdbList => mdblist_library::contains(app, api, id, Some(kind)),
        TrackingProviderId::Simkl => simkl_library::contains(app, api, id, Some(kind)),
    }
}

/// `withAddonLibraryEvent`: the addons that follow the library hear of it.
fn tell_addons(app: &AppHandle, kind: &str, id: &str, saved: bool) {
    let action = if saved {
        AddonLibraryAction::LibraryAdd
    } else {
        AddonLibraryAction::LibraryRemove
    };
    addon_events::dispatch_library(app, kind, id, action);
}

/// `toggleSaved` on the service that keeps the library, unless it is like that already: a second
/// click before the first is through does not take it back.
async fn toggle(
    app: &AppHandle,
    api: &Arc<ApiState>,
    provider: TrackingProviderId,
    item: &LibraryItem,
    wanted: bool,
    confirmed: &[String],
) -> Result<Vec<MembershipResolution>, String> {
    let kept = confirmed.iter().any(|name| name == provider.storage_id());
    let before = kept_by(app, api, provider, &item.id, &item.kind);
    if before == wanted {
        return Ok(Vec::new());
    }
    let rewrites = match provider {
        TrackingProviderId::Trakt => {
            let trakt = app.state::<TraktLibrary>();
            trakt.toggle_saved(app, api, item).await.map(|()| None)?
        }
        TrackingProviderId::MdbList => mdblist_library::toggle_saved(app, api, item)
            .await
            .map(|()| None)?,
        TrackingProviderId::Simkl => simkl_library::toggle_saved(app, api, item, kept).await?,
    };
    let after = kept_by(app, api, provider, &item.id, &item.kind);
    if before != after {
        tell_addons(app, &item.kind, &item.id, after);
    }
    emit_library_changed(app);
    Ok(rewrites.into_iter().collect())
}

impl Profile {
    /// `LibraryRepository.uiState`, for a library that a service keeps. Asking for it brings it up
    /// to date in the background.
    pub fn remote_library(&self) -> Option<Library> {
        let (app, api) = (&self.app, &self.api);
        Some(match provider(api)? {
            TrackingProviderId::Trakt => {
                trakt_library::spawn_refresh(app, false);
                let mut now = app.state::<TraktLibrary>().snapshot(api);
                let lists = std::mem::take(&mut now.list_tabs);
                let sections = lists.into_iter().filter_map(|tab| {
                    let items = now.entries_by_list.get(&tab.key)?.clone();
                    (!items.is_empty()).then_some(Section {
                        key: tab.key,
                        title: tab.title,
                        items,
                    })
                });
                Library {
                    source: LibrarySourceMode::Trakt,
                    sections: sections.collect(),
                    items: now.all_items,
                    loaded: now.has_loaded,
                    loading: now.is_loading,
                    error: now.error_message,
                }
            }
            TrackingProviderId::MdbList => {
                mdblist_library::spawn_refresh(app, false);
                let now = mdblist_library::snapshot(app, api);
                let sections = now.sections.into_iter().map(|(tab, items)| Section {
                    key: tab.key,
                    title: tab.title,
                    items,
                });
                Library {
                    source: LibrarySourceMode::MdbList,
                    sections: sections.collect(),
                    items: now.items,
                    loaded: now.has_loaded,
                    loading: now.is_loading,
                    error: now.error_message,
                }
            }
            TrackingProviderId::Simkl => {
                let now = simkl_library::snapshot(app, api);
                let sections = now.projection.sections.iter().map(|section| Section {
                    key: section.key.clone(),
                    title: section.title.clone(),
                    items: section.items.clone(),
                });
                Library {
                    source: LibrarySourceMode::Simkl,
                    sections: sections.collect(),
                    items: now.projection.items.clone(),
                    loaded: now.has_loaded,
                    loading: now.is_loading,
                    error: now.error_message,
                }
            }
        })
    }

    /// `LibraryMembershipLookup`: every name of the saved titles, as `type|id` in small letters.
    pub fn saved_keys(&self) -> std::collections::HashSet<String> {
        library_membership::library_membership_lookup(self.app(), self.api())
            .now_or_never()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .collect()
    }
    /// `LibraryRepository.isSaved`.
    pub fn is_saved(&self, kind: &str, id: &str) -> Result<bool, String> {
        let (app, api) = (&self.app, &self.api);
        Ok(match provider(api) {
            Some(provider) => kept_by(app, api, provider, id, kind),
            None => api
                .database()
                .is_in_library(api.profile(), kind, id)
                .map_err(|error| error.to_string())?,
        })
    }

    /// Adds a title to the library in use. `confirmed` names the services that may forget more than
    /// the membership; one that is missing answers with [`crate::REMOVAL_CONFIRMATION_REQUIRED`].
    pub async fn save(&self, mut item: LibraryItem, confirmed: &[String]) -> Result<Saved, String> {
        let (app, api) = (&self.app, &self.api);
        if let Some(provider) = provider(api) {
            if is_server_item_id(Some(&item.id)) {
                return Err(LIBRARY_SERVER_TITLE_UNSUPPORTED.into());
            }
            let rewrites = toggle(app, api, provider, &item, true, confirmed).await?;
            return Ok(Saved { rewrites, status: None });
        }
        let mut status = None;
        if library_membership::local_item(api, &item.kind, &item.id)?.is_none() {
            item.saved_at_epoch_ms = nuvio_core::release_date::now_epoch_ms();
            item.status_updated_at = 0;
            let first = library_status::initial_status(app, api, &item);
            item.status = Some(first);
            status = Some(first.wire_value());
        }
        api.database()
            .upsert_library_item(api.profile(), &item)
            .map_err(|error| error.to_string())?;
        tell_addons(app, &item.kind, &item.id, true);
        emit_library_changed(app);
        Ok(Saved {
            rewrites: Vec::new(),
            status,
        })
    }

    /// Takes a title out of the library in use.
    pub async fn unsave(&self, kind: &str, id: &str, confirmed: &[String]) -> Result<(), String> {
        let (app, api) = (&self.app, &self.api);
        let Some(provider) = provider(api) else {
            let removed = api.database().remove_library_item(api.profile(), kind, id);
            if removed.map_err(|error| error.to_string())? {
                tell_addons(app, kind, id, false);
                emit_library_changed(app);
            }
            return Ok(());
        };
        if is_server_item_id(Some(id)) {
            return Err(LIBRARY_SERVER_TITLE_UNSUPPORTED.into());
        }
        let known = match provider {
            TrackingProviderId::Trakt => {
                let trakt = app.state::<TraktLibrary>().snapshot(api);
                let kept = trakt.find(id);
                kept.filter(|item| normalize_type(&item.kind) == normalize_type(kind))
                    .cloned()
            }
            TrackingProviderId::MdbList => mdblist_library::find(app, api, id, Some(kind)),
            TrackingProviderId::Simkl => simkl_library::find(app, api, id, Some(kind)),
        };
        let item = known.unwrap_or_else(|| LibraryItem {
            id: id.into(),
            kind: kind.into(),
            name: id.into(),
            imdb_id: id.starts_with("tt").then(|| id.into()),
            ..LibraryItem::default()
        });
        toggle(app, api, provider, &item, false, confirmed)
            .await
            .map(drop)
    }

    /// Every list a title can be in: Nuvio's statuses, then those of the connected services.
    pub async fn lists_for(&self, item: &LibraryItem) -> Vec<library_membership::LibraryListTab> {
        library_membership::list_tabs(&self.app, &self.api, Some(item), None).await
    }
    /// The lists a title is in.
    pub async fn lists_with(&self, item: &LibraryItem) -> Result<Lists, String> {
        library_membership::membership_snapshot(&self.app, &self.api, item).await
    }
    pub async fn set_lists(
        &self,
        item: &LibraryItem,
        lists: &Lists,
        confirmed: &[String],
    ) -> Result<Vec<MembershipResolution>, String> {
        let done = library_membership::apply_membership(&self.app, &self.api, item, lists, confirmed);
        let rewrites = done.await?;
        emit_library_changed(&self.app);
        Ok(rewrites)
    }
    /// Takes a title out of one list and leaves the others alone.
    pub async fn leave_list(
        &self,
        item: &LibraryItem,
        list: &str,
        confirmed: &[String],
    ) -> Result<(), String> {
        library_membership::remove_from_list(&self.app, &self.api, item, list, confirmed).await?;
        emit_library_changed(&self.app);
        Ok(())
    }

    /// The order MDBList gives a list for a sort it offers (`library_provider_order`).
    pub async fn list_order(&self, list: &str, sort: &str) -> Result<Option<Vec<String>>, String> {
        mdblist_library::order_keys(&self.app, &self.api, list, sort).await
    }
    /// The MDBList lists that can be edited, and what an edit has to name as its context.
    pub fn managed_lists(&self) -> (Vec<TrackingLibraryTab>, Option<String>) {
        (
            mdblist_library::tabs(&self.app, &self.api),
            mdblist_library::management_context(&self.app, &self.api),
        )
    }

    pub async fn create_list(&self, context: &str, name: &str, public: bool) -> Result<(), String> {
        mdblist_library::create_list(&self.app, &self.api, context, name, privacy(public)).await
    }
    pub async fn change_list(
        &self,
        context: &str,
        list: &str,
        name: &str,
        public: bool,
    ) -> Result<(), String> {
        mdblist_library::update_list(&self.app, &self.api, context, list, name, privacy(public)).await
    }
    pub async fn delete_list(&self, context: &str, list: &str) -> Result<(), String> {
        mdblist_library::delete_list(&self.app, &self.api, context, list).await
    }

    /// Reads the services that keep the progress, the history and the library again, as the account
    /// sync does for a profile of an account (`pull_library`, `watch_progress::pull`).
    pub async fn refresh_sources(&self) {
        let (app, api) = (&self.app, &self.api);
        let progress = async {
            if crate::watched::active_source(api).is_some() {
                crate::watch_progress::refresh_provider_source(app, api, false).await;
                crate::watched::refresh_provider_source(app).await;
            }
        };
        let library = async {
            let automatic = TrackingRefreshIntent::Automatic;
            match provider(api) {
                Some(TrackingProviderId::Trakt) => {
                    app.state::<TraktLibrary>().refresh(app, api, false).await;
                }
                Some(TrackingProviderId::MdbList) => mdblist_library::refresh(app, api, automatic).await,
                Some(TrackingProviderId::Simkl) => simkl_library::refresh(app, api, automatic).await,
                None => {}
            }
        };
        futures::join!(progress, library);
    }
}
