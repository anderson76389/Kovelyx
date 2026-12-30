//! Trakt, Simkl and MDBList for the open profile. The rules are the release's own
//! (`nuvio-gpui-tracking`); this file gives them the profile's data and carries back what changed.
pub(crate) mod library;
mod playback;
pub(crate) use playback::{Look, Watching};

use super::{Data, Result, sync::Pulled};
use nuvio_core::meta::MetaDetails;
use nuvio_gpui_tracking::{Host, Profile};
use nuvio_trackers::{WatchProgressEntry, WatchedState, tracking::WatchProgressSource};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// What the tracking services tell the screens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    /// Rows a screen may show are different.
    Changed(Pulled),
    /// An addon does not answer, which is news where none of them did yet.
    Unreachable,
    /// A sign-in moved on, or a service finished reading.
    Accounts,
    /// The user's own ratings are different.
    Ratings,
    /// The debrid accounts, their settings or a sign-in are different.
    Debrid,
    /// The plugin repositories or their providers are different.
    Plugins,
    /// Built-in Usenet tries another release (`usenet::Access::attempt`).
    Attempt,
    /// The tuner of the Usenet providers is further (`nuvio_gpui_tracking::tuning`).
    Tuning,
    /// The Usenet statistics, the limits of its indexers or the last start are different.
    Usenet,
    /// A Usenet release played, or failed for good.
    Outcomes,
    /// "Start a rewatch?" is asked before a playback, or was answered.
    Rewatch(bool),
    /// Something could not be done, by the name of its text.
    Toast(&'static str),
    /// What another player waits for before it opens a stream.
    Step(Option<&'static str>),
    /// The dates of the calendar are being read, or some are there. The flag says that it is done.
    Calendar(bool),
    /// The speech model is being downloaded, or is there or gone.
    Speech,
}

type Listener = Arc<Mutex<Option<UnboundedSender<Event>>>>;

/// The services of a profile, opened when they are first needed.
#[derive(Default)]
pub(crate) struct Slot {
    open: OnceLock<Profile>,
    listener: Listener,
}

/// The profile as the services see it.
struct Bridge {
    data: Data,
    listener: Listener,
}
impl Host for Bridge {
    fn details(
        &self,
        kind: String,
        id: String,
    ) -> futures::future::BoxFuture<'static, std::result::Result<MetaDetails, String>> {
        let data = self.data.clone();
        Box::pin(async move { data.meta(&kind, &id).await })
    }
    fn event(&self, name: &str, payload: serde_json::Value) {
        if name == "debrid-changed" {
            self.data.debrid.changed(&payload);
        }
        let Some(event) = event(name, &payload) else {
            return;
        };
        let listener = self.listener.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(listener) = listener.as_ref() {
            let _ = listener.send(event);
        }
    }
    fn cache_dir(&self) -> Option<std::path::PathBuf> {
        let cache = dirs::cache_dir()?;
        Some(nuvio_core::paths::app_dir(
            &cache,
            nuvio_core::paths::HostOs::current(),
        ))
    }
}

const STEPS: [&str; 3] = [
    "streams_loading_subtitles",
    "player_external_loading_subtitles",
    "player_external_downloading_subtitles",
];
fn event(name: &str, payload: &serde_json::Value) -> Option<Event> {
    let flag = |name: &str| payload.get(name).and_then(serde_json::Value::as_bool) == Some(true);
    let none = Pulled::default();
    let changed = match name {
        "watch-progress" => Pulled { progress: true, ..none },
        "watched" => Pulled { watched: true, ..none },
        "library-changed" => Pulled { library: true, ..none },
        "cloud-sync" => Pulled {
            settings: flag("settings"),
            library: flag("library"),
            progress: flag("progress"),
            ..none
        },
        "trakt-auth-changed" | "simkl-auth-changed" | "mdblist-auth-changed" => {
            return Some(Event::Accounts);
        }
        "tracking-ratings" => return Some(Event::Ratings),
        "debrid-changed" => return Some(Event::Debrid),
        "plugins-state" => return Some(Event::Plugins),
        "usenet-tune-progress" => return Some(Event::Tuning),
        "usenet-stats" | "usenet-indexer-status" | "usenet-startup-report" => return Some(Event::Usenet),
        "simkl-rewatch-question" => return Some(Event::Rewatch(payload.as_bool() == Some(true))),
        "usenet-outcomes" => return Some(Event::Outcomes),
        "servers-toast" => {
            const FAILED: &str = "servers_watched_failed";
            return (payload.as_str() == Some(FAILED)).then_some(Event::Toast(FAILED));
        }
        "external-player-overlay" => {
            let step = payload
                .as_str()
                .and_then(|step| STEPS.into_iter().find(|known| *known == step));
            return Some(Event::Step(step));
        }
        "audiosync-model-changed" => return Some(Event::Speech),
        "calendar-changed" => return Some(Event::Calendar(!flag("isRefreshing"))),
        _ => return None,
    };
    (changed != none).then_some(Event::Changed(changed))
}

impl Slot {
    /// Tells the screens of something that the services do not tell themselves.
    pub(crate) fn tell(&self, event: Event) {
        let listener = self.listener.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(listener) = listener.as_ref() {
            let _ = listener.send(event);
        }
    }
}

impl Data {
    pub(crate) fn tracking(&self) -> &Profile {
        self.tracking.open.get_or_init(|| {
            let bridge = Bridge {
                // Details are read without the services, which would otherwise hold themselves open.
                data: Self {
                    tracking: Arc::default(),
                    ..self.clone()
                },
                listener: self.tracking.listener.clone(),
            };
            Profile::open(
                self.db.clone(),
                self.profile,
                self.addon_profile,
                self.client.clone(),
                self.client.http().clone(),
                Arc::new(bridge),
            )
        })
    }

    /// What the services change from now on. A new listener takes the place of the last one.
    pub(crate) fn tracking_events(&self) -> UnboundedReceiver<Event> {
        let (events, listener) = unbounded_channel();
        *self
            .tracking
            .listener
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(events);
        listener
    }

    /// The progress a screen shows: from the service that keeps it, else this profile's own.
    pub(crate) fn shown_progress(&self) -> Result<Vec<WatchProgressEntry>> {
        if self.tracking().progress_source() == WatchProgressSource::NuvioSync {
            return Ok(self.progress()?.entries());
        }
        Ok(self.tracking().progress())
    }

    /// The watched history a screen shows, read through the service that keeps it.
    pub(crate) fn shown_history(&self) -> Result<WatchedState> {
        // Fail on a closed profile rather than showing an empty history.
        self.db
            .watched_payload(self.profile)
            .map_err(|error| error.to_string())?;
        Ok(self.tracking().watched())
    }
}

#[cfg(test)]
#[path = "tracking_tests.rs"]
mod tests;
