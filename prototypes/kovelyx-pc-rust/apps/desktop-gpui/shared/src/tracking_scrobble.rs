//! `TrackingScrobbleCoordinator.kt` at `upstream/Dev` @ `7ecfd69ec`: sends one player event to
//! every connected tracker (Trakt, Simkl, MDBList) that takes it.

use nuvio_trackers::tracking::TrackingProviderId;
use nuvio_trackers::tracking_media::{TrackingScrobbleAction, TrackingScrobbleEvent};
use tauri::AppHandle;

const SCROBBLERS: [TrackingProviderId; 3] = [
    TrackingProviderId::Trakt,
    TrackingProviderId::Simkl,
    TrackingProviderId::MdbList,
];

/// `TrackingScrobbler.acceptsSessionlessScrobbles`: whether an event of a playback no session owns
/// is welcome. For Trakt a pause is a stop, and a stop past the completion bar records a watch, so
/// such an event would write a viewing that never happened.
fn accepts_sessionless_scrobbles(provider: TrackingProviderId) -> bool {
    match provider {
        // Simkl's pause carries the completion threshold, so the account answers whether the playback
        // was paused or finished.
        TrackingProviderId::MdbList | TrackingProviderId::Simkl => true,
        TrackingProviderId::Trakt => false,
    }
}

/// `TrackingSeekScrobblePolicy.STOP_AND_RESTART`: Trakt and MDBList; Simkl has no seek policy.
fn restarts_after_seek(provider: TrackingProviderId) -> bool {
    provider != TrackingProviderId::Simkl
}

/// `dispatchTrackingScrobble`: the scrobblers of an event.
fn receivers(event: &TrackingScrobbleEvent) -> impl Iterator<Item = TrackingProviderId> {
    let sessionless = event.sessionless;
    SCROBBLERS
        .into_iter()
        .filter(move |provider| !sessionless || accepts_sessionless_scrobbles(*provider))
}

async fn send(
    app: &AppHandle,
    provider: TrackingProviderId,
    profile_id: i32,
    action: TrackingScrobbleAction,
    event: &TrackingScrobbleEvent,
) {
    match provider {
        TrackingProviderId::Trakt => crate::trakt::scrobble_now(app, profile_id, action, event).await,
        TrackingProviderId::Simkl => crate::simkl::scrobble_now(app, profile_id, action, event).await,
        TrackingProviderId::MdbList => crate::mdblist::scrobble_now(app, profile_id, action, event).await,
    }
}

/// `dispatchTrackingScrobble`: one event to its trackers side by side, waiting for all of them.
pub(crate) async fn dispatch(
    app: &AppHandle,
    profile_id: i32,
    action: TrackingScrobbleAction,
    event: &TrackingScrobbleEvent,
) {
    let sends = receivers(event).map(|provider| send(app, provider, profile_id, action, event));
    futures::future::join_all(sends).await;
}

/// `scrobble`, without waiting: the trackers of an event run side by side, and the events of one
/// call in order (a pause reaches a tracker before the stop that follows it).
pub(crate) fn scrobble(
    app: &AppHandle,
    profile_id: i32,
    events: Vec<(TrackingScrobbleAction, TrackingScrobbleEvent)>,
) {
    if events.is_empty() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        for (action, event) in events {
            dispatch(&app, profile_id, action, &event).await;
        }
    });
}

/// The receivers of a seek's stop and start: the `STOP_AND_RESTART` trackers among them.
fn seek_receivers(event: &TrackingScrobbleEvent) -> impl Iterator<Item = TrackingProviderId> {
    receivers(event).filter(|provider| restarts_after_seek(*provider))
}

/// `scrobbleSeek`: the `STOP_AND_RESTART` trackers side by side, waiting for all of them.
pub(crate) async fn scrobble_seek(
    app: &AppHandle,
    profile_id: i32,
    action: TrackingScrobbleAction,
    event: &TrackingScrobbleEvent,
) {
    let sends = seek_receivers(event).map(|provider| send(app, provider, profile_id, action, event));
    futures::future::join_all(sends).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_trackers::tracking_media::build_tracking_media_reference;

    #[test]
    fn a_sessionless_event_reaches_only_the_trackers_that_take_it() {
        let media =
            build_tracking_media_reference("movie", "tt0111161", None, Some("Movie"), None, None, None, None);
        let mut event = TrackingScrobbleEvent::new(media, 90.0);
        assert_eq!(receivers(&event).collect::<Vec<_>>(), SCROBBLERS);
        // Simkl has no seek scrobble.
        assert_eq!(
            seek_receivers(&event).collect::<Vec<_>>(),
            [TrackingProviderId::Trakt, TrackingProviderId::MdbList]
        );
        event.sessionless = true;
        assert_eq!(
            receivers(&event).collect::<Vec<_>>(),
            [TrackingProviderId::Simkl, TrackingProviderId::MdbList]
        );
        // REV-04: a seek of a playback without a session either.
        assert_eq!(
            seek_receivers(&event).collect::<Vec<_>>(),
            [TrackingProviderId::MdbList]
        );
    }
}
