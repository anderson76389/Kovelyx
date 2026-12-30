//! `LibraryStatusAutomation.kt` (upstream PR #3021): watch activity moves the Nuvio library
//! statuses, app-wide. The rules are in `nuvio_trackers::library_status`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use nuvio_core::library::{LibraryItem, TrackingListStatus};
use nuvio_trackers::library_status;
use tauri::{AppHandle, Listener, Manager, Runtime};

use crate::api::ApiState;
use crate::auth::Shell;
use crate::cloud::{CloudSync, EVENT_LIBRARY_PULLED};

/// `DEBOUNCE_MS`.
const DEBOUNCE: Duration = Duration::from_millis(1_500);
/// What `combine` observes: the library, the progress entries and the watched history. And the
/// end of the profile's first library pull, which the automation waits for (REV-02).
const EVENTS: [&str; 5] = [
    "library-changed",
    "watch-progress",
    "watched",
    "cloud-sync",
    EVENT_LIBRARY_PULLED,
];

/// `LibraryStatusAutomation.started`.
#[derive(Default)]
pub(crate) struct LibraryStatusAutomation {
    started: AtomicBool,
}

/// `LibraryStatusAutomation.ensureStarted`, called by the main content as upstream does
/// (`MainAppContent.kt:589-592`). It therefore starts once a profile is chosen and its pull
/// requested, never at launch behind the profile picker, where it would mark titles for upload
/// from a local copy that no pull has refreshed (review REV-02).
#[tauri::command]
pub fn library_status_ensure_started(app: AppHandle) {
    ensure_started(&app, update);
}

/// Starts `update` on the first call; it runs after each quiet window that follows a change, the
/// first one counted from this call.
fn ensure_started<R: Runtime>(app: &AppHandle<R>, update: impl Fn(&AppHandle<R>) + Send + 'static) {
    if app
        .state::<LibraryStatusAutomation>()
        .started
        .swap(true, Ordering::SeqCst)
    {
        return;
    }
    let wake = Arc::new(tokio::sync::Notify::new());
    for event in EVENTS {
        let wake = Arc::clone(&wake);
        app.listen_any(event, move |_| wake.notify_one());
    }
    wake.notify_one();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            wake.notified().await;
            // `debounce`: waits until nothing changed for the whole window.
            loop {
                tokio::select! {
                    () = tokio::time::sleep(DEBOUNCE) => break,
                    () = wake.notified() => {}
                }
            }
            if awaiting_library_pull(&app) {
                continue;
            }
            update(&app);
        }
    });
}

/// A deviation from upstream (REV-02): the automation writes to the account, and a title removed
/// on another device came back when it marked the local copy before a slow first pull. The wait
/// ends when the pull succeeds or fails; without an account there is none.
fn awaiting_library_pull<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.try_state::<Shell>()
        .and_then(|shell| shell.active())
        .is_some_and(|api| {
            app.try_state::<CloudSync>()
                .is_some_and(|cloud| cloud.library_awaited(&api))
        })
}

fn update(app: &AppHandle) {
    let Some(api) = app.state::<Shell>().active() else {
        return;
    };
    let profile = api.profile();
    let items = match api.database().load_library(profile) {
        Ok(items) if !items.is_empty() => items,
        Ok(_) => return,
        Err(error) => {
            log::warn!("library statuses not updated: {error}");
            return;
        }
    };
    let entries = crate::watch_progress::current_entries(app, &api);
    let watched = crate::watched::load(&api, profile);
    let changes = library_status::status_changes(&items, &entries, &watched.items(), |kind, id| {
        watched.is_fully_watched_series(id, kind)
    });
    if changes.is_empty() || api.profile() != profile {
        return;
    }
    match api.database().set_library_statuses(profile, &changes) {
        Ok(0) => {}
        Ok(count) => {
            log::info!("updated {count} library statuses from watch activity");
            api.notify(crate::api::Change::Library);
            crate::api::emit_library_changed(app);
        }
        Err(error) => log::warn!("library statuses not updated: {error}"),
    }
}

/// `LibraryRepository.initialStatus`: what a title saved now starts with.
pub(crate) fn initial_status(app: &AppHandle, api: &Arc<ApiState>, item: &LibraryItem) -> TrackingListStatus {
    let entries = crate::watch_progress::current_entries(app, api);
    let watched = crate::watched::load(api, api.profile());
    library_status::initial_status(item, &entries, &watched.items(), |kind, id| {
        watched.is_fully_watched_series(id, kind)
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use tauri::Emitter;
    use tauri::test::{mock_builder, mock_context, noop_assets};

    use super::*;

    #[test]
    fn changes_are_followed_only_from_the_first_start_on_and_only_once() {
        let app = mock_builder()
            .manage(LibraryStatusAutomation::default())
            .build(mock_context(noop_assets()))
            .unwrap();
        let runs = Arc::new(AtomicUsize::new(0));
        let start = || {
            let runs = Arc::clone(&runs);
            ensure_started(app.handle(), move |_| {
                runs.fetch_add(1, Ordering::SeqCst);
            });
        };
        let quiet = || std::thread::sleep(DEBOUNCE + Duration::from_millis(600));

        // What happens before the main content shows is not followed.
        app.emit("library-changed", ()).unwrap();
        quiet();
        assert_eq!(runs.load(Ordering::SeqCst), 0);

        // The first start reads the library once, without waiting for a change.
        start();
        quiet();
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        // A remounted main content adds no second listener.
        start();
        app.emit("watch-progress", ()).unwrap();
        quiet();
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn nothing_is_updated_before_the_profiles_first_library_pull_answers() {
        let dir = tempfile::tempdir().unwrap();
        let shell = Shell::open_local(dir.path().join("data"), dir.path().join("cache")).unwrap();
        let profile = shell.active().expect("local account").profile();
        let app = mock_builder()
            .manage(shell)
            .manage(CloudSync::default())
            .manage(LibraryStatusAutomation::default())
            .build(mock_context(noop_assets()))
            .unwrap();
        let cloud = app.state::<CloudSync>();
        let runs = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&runs);
        let quiet = || std::thread::sleep(DEBOUNCE + Duration::from_millis(600));

        // `profiles_switch` selects the profile before the main content starts the automation.
        cloud.await_library(profile);
        ensure_started(app.handle(), move |_| {
            count.fetch_add(1, Ordering::SeqCst);
        });
        app.emit("library-changed", ()).unwrap();
        quiet();
        assert_eq!(runs.load(Ordering::SeqCst), 0, "the first pull has not answered");

        // Another profile's answer changes nothing.
        cloud.library_answered(app.handle(), profile + 1);
        quiet();
        assert_eq!(runs.load(Ordering::SeqCst), 0);

        cloud.library_answered(app.handle(), profile);
        quiet();
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        // Selecting the same profile again keeps the answer; another one waits for its own pull.
        cloud.await_library(profile);
        app.emit("watched", ()).unwrap();
        quiet();
        assert_eq!(runs.load(Ordering::SeqCst), 2);
        cloud.await_library(profile + 1);
        cloud.await_library(profile);
        app.emit("watched", ()).unwrap();
        quiet();
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }
}
