//! Shell-side non-blocking addon event dispatcher (`AddonEventDispatcher` in `AddonEvents.kt`).

use crate::auth::Shell;
use nuvio_addons::events::{
    ADDON_LIBRARY_RESOURCE, ADDON_PLAYER_RESOURCE, AddonLibraryAction, AddonPlayerAction,
    library_video_id_chunks, matching_event_urls, send_event_urls,
};
use tauri::{AppHandle, Manager};

fn dispatch(
    app: &AppHandle,
    resource: &'static str,
    kind: String,
    id: String,
    extra: Vec<(&'static str, String)>,
) {
    if kind.trim().is_empty() || id.trim().is_empty() {
        return;
    }
    let Some(api) = app.state::<Shell>().active() else {
        return;
    };
    let Ok(manifests) = api.manifests_for(resource, &kind, &id) else {
        return;
    };
    if manifests.is_empty() {
        return;
    }
    let pairs: Vec<_> = manifests
        .into_iter()
        .map(|m| (m.transport_url.clone(), m))
        .collect();
    let urls = matching_event_urls(&pairs, resource, &kind, &id, &extra);
    if urls.is_empty() {
        return;
    }
    let http = api.addon_client().http().clone();
    tauri::async_runtime::spawn(async move {
        send_event_urls(&http, &urls).await;
    });
}

pub fn dispatch_player(
    app: &AppHandle,
    kind: &str,
    video_id: &str,
    action: AddonPlayerAction,
    current_time_ms: i64,
    duration_ms: i64,
) {
    dispatch(
        app,
        ADDON_PLAYER_RESOURCE,
        kind.to_string(),
        video_id.to_string(),
        vec![
            ("action", action.wire_value().to_string()),
            ("currentTime", current_time_ms.max(0).to_string()),
            ("duration", duration_ms.max(0).to_string()),
        ],
    );
}

pub fn dispatch_library(app: &AppHandle, kind: &str, id: &str, action: AddonLibraryAction) {
    dispatch(
        app,
        ADDON_LIBRARY_RESOURCE,
        kind.to_string(),
        id.to_string(),
        vec![("action", action.wire_value().to_string())],
    );
}

pub fn dispatch_library_videos(
    app: &AppHandle,
    kind: &str,
    id: &str,
    action: AddonLibraryAction,
    video_ids: &[String],
) {
    for chunk in library_video_id_chunks(video_ids) {
        dispatch(
            app,
            ADDON_LIBRARY_RESOURCE,
            kind.to_string(),
            id.to_string(),
            vec![
                ("action", action.wire_value().to_string()),
                ("videoId", chunk.join(",")),
            ],
        );
    }
}
