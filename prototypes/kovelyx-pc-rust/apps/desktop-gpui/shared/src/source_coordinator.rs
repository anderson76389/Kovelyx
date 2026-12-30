//! `WatchProgressSourceCoordinator` (`WatchProgressSourceCoordinator.kt`) outside the account
//! sync. With a Nuvio account the activity pulls (`SyncManager`, `cloud.rs`) already refresh the
//! active source; this module covers what upstream drives from the coordinator itself:
//!
//! - `ensureStarted` (Home, Tracking settings): the first context, and every change of profile or
//!   effective source, refreshes the active source once (`refreshIfUnchanged = false`).
//! - `refreshActiveSource`: the network reconnect of a signed-out app (`MainAppContent`).
//!
//! `refreshProviderAndActiveSource` lives with each provider's "Sync now" (`mdblist_sync_now`,
//! `simkl_sync_now`).
//!
//! The Nuvio source is left to the account sync, which owns its snapshot and delta cursors.

use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Manager};

use crate::api::ApiState;
use crate::auth::ActiveApi;

/// `WatchProgressSourceContext` without the auth flag: the profile and the effective provider
/// (`None` for Nuvio Sync).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct SourceContext {
    profile: i32,
    provider: Option<&'static str>,
}

/// The transition runner's `lastAppliedContext`.
#[derive(Default)]
pub struct SourceCoordinator {
    last_applied: Mutex<Option<SourceContext>>,
    transition: tokio::sync::Mutex<()>,
}

fn context(api: &ApiState) -> SourceContext {
    SourceContext {
        profile: api.profile(),
        provider: crate::watched::active_source(api),
    }
}

/// `WatchProgressSourceTransitionResult.succeeded`.
async fn refresh_read_models(app: &AppHandle, api: &Arc<ApiState>, force: bool) -> bool {
    let progress = {
        let app = app.clone();
        let api = Arc::clone(api);
        async move { crate::watch_progress::refresh_provider_source(&app, &api, force).await }
    };
    let watched = crate::watched::refresh_provider_source(app);
    let (progress, watched) = futures::join!(progress, watched);
    progress && watched
}

/// `runner.transition`: refreshes the provider source when the context differs from the last
/// one that refreshed, or always with `refresh_if_unchanged`; records it when both succeed.
async fn transition(app: &AppHandle, api: &Arc<ApiState>, refresh_if_unchanged: bool, force: bool) -> bool {
    let coordinator = app.state::<SourceCoordinator>();
    let _guard = coordinator.transition.lock().await;
    let current = context(api);
    if current.provider.is_none() {
        // Nuvio Sync: the account sync owns the refresh.
        *coordinator.last_applied.lock().expect("source coordinator") = Some(current);
        return true;
    }
    let unchanged = *coordinator.last_applied.lock().expect("source coordinator") == Some(current);
    if unchanged && !refresh_if_unchanged {
        return true;
    }
    let succeeded = refresh_read_models(app, api, force).await;
    if succeeded && context(api) == current {
        *coordinator.last_applied.lock().expect("source coordinator") = Some(current);
    } else if !succeeded {
        log::warn!(
            "source refresh incomplete for profile {}: source={:?}",
            current.profile,
            current.provider
        );
    }
    succeeded
}

/// `ensureStarted` + the observer's first emission: refreshes the active source once per profile
/// and effective source.
#[tauri::command]
pub async fn watch_source_ensure_started(app: AppHandle, api: ActiveApi) -> Result<(), String> {
    let api = api.shared();
    transition(&app, &api, false, true).await;
    Ok(())
}

/// `refreshActiveSource(force = true)` for a signed-out app coming back online.
#[tauri::command]
pub async fn watch_source_refresh_active(app: AppHandle, api: ActiveApi) -> Result<bool, String> {
    let api = api.shared();
    Ok(transition(&app, &api, true, true).await)
}
