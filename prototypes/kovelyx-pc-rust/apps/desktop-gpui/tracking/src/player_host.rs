//! What plays, as seen by the shared service modules.
//!
//! `subtitles.rs` is that app's own file: which subtitle a video starts with, what is remembered of
//! the last choice, the add-ons' lists, AutoSync and the speech fallback behind it. It works on the
//! same libmpv session as the native player and leaves what its panel shows in `subtitle_fields`.
use crate::{AppHandle, Manager, Profile};
use nuvio_core::{MpvTrack, streams::StreamSubtitle};
pub use nuvio_player::audiosync::SpeechModelState;
use nuvio_player::{NativePlayer, autosync::AutoSyncSyncedSubtitle};
use nuvio_trackers::WatchProgressPlaybackSession;
use serde::Deserialize;
use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicU64, Ordering},
};

#[path = "../../shared/src/player_host/subtitles.rs"]
mod subtitles;

/// What decides whether an external player can open what is playing.
pub struct PlayerOpenRequest {
    pub source: String,
    pub source_audio_url: Option<String>,
    pub headers: Vec<(String, String)>,
    pub stream: Option<nuvio_core::streams::StreamItem>,
    pub progress: Option<nuvio_trackers::WatchProgressPlaybackSession>,
    pub behavior_hints: nuvio_core::streams::StreamBehaviorHints,
    pub torrent: Option<()>,
}

/// `styling.rs`: the native player keeps the style and the delay itself.
pub(crate) mod styling {
    use std::sync::Arc;

    pub enum Event {
        Delay(i32),
    }
    /// The part of a channel that `subtitles.rs` uses.
    #[derive(Clone)]
    pub struct Sender(pub(super) Arc<dyn Fn(i32) + Send + Sync>);
    impl Sender {
        pub fn send(&self, Event::Delay(delay): Event) -> Result<(), ()> {
            (self.0)(delay);
            Ok(())
        }
    }
}

type Call = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Controls {
    subtitle_fields: serde_json::Map<String, serde_json::Value>,
}

/// Only ever one video plays, in one profile.
#[derive(Default)]
pub struct PlayerHost {
    session: AtomicU64,
    subtitles: Mutex<subtitles::State>,
    styling: Mutex<Option<styling::Sender>>,
    external_subtitles: Mutex<Vec<StreamSubtitle>>,
    controls: Mutex<Controls>,
    player: Mutex<Option<Arc<NativePlayer>>>,
    progress: Mutex<Option<WatchProgressPlaybackSession>>,
    changed: Mutex<Option<Call>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn progress_session(host: &PlayerHost, session: u64) -> Option<WatchProgressPlaybackSession> {
    let current = host.session.load(Ordering::SeqCst) == session;
    lock(&host.progress).clone().filter(|_| current)
}

fn track_id_for_index(tracks: &[MpvTrack], index: i32) -> Option<i32> {
    tracks
        .iter()
        .find(|track| track.index == index)
        .or_else(|| usize::try_from(index).ok().and_then(|index| tracks.get(index)))
        .and_then(|track| track.id.parse().ok())
}

impl PlayerHost {
    fn current(&self) -> Option<Arc<NativePlayer>> {
        lock(&self.player).clone()
    }
    fn is_active(&self) -> bool {
        lock(&self.player).is_some()
    }
    fn push_controls(&self, _: bool) {
        let changed = lock(&self.changed).clone();
        if let Some(changed) = changed {
            changed();
        }
    }
    /// The player's own list of releases follows the search's in the native app.
    pub(crate) fn arrange_usenet_outcomes(&self, _: &AppHandle) {}
    /// The panel has its own translations, by the state's name.
    fn stream_info_label(&self, _key: &str, fallback: &str) -> String {
        fallback.to_owned()
    }
}

/// A video whose subtitles these are.
pub struct Playing {
    pub player: Arc<NativePlayer>,
    pub source: String,
    pub headers: Vec<(String, String)>,
    /// Without one there is nothing to remember and no add-on to ask.
    pub progress: Option<WatchProgressPlaybackSession>,
    pub hints: nuvio_core::streams::StreamBehaviorHints,
    /// Subtitles that came with the stream.
    pub subtitles: Vec<StreamSubtitle>,
    /// Sets the delay, and remembers it for the video.
    pub delay: Arc<dyn Fn(i32) + Send + Sync>,
    /// The panel shows something else now.
    pub changed: Arc<dyn Fn() + Send + Sync>,
}

/// The subtitles of what plays. They let go of the player when this is dropped.
pub struct Subtitles {
    app: AppHandle,
    session: u64,
    status: tokio::task::AbortHandle,
}

/// `window.playerControls`: what the subtitle panel shows.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitlePanel {
    #[serde(rename = "subtitleLanguageItems")]
    pub languages: Vec<SubtitleLanguage>,
    #[serde(rename = "subtitleOptionItems")]
    pub options: Vec<SubtitleOption>,
    pub selected_subtitle_language_key: String,
    pub is_loading_addon_subtitles: bool,
    pub has_selected_addon_subtitle: bool,
    /// The add-on subtitle on screen, its name and language.
    #[serde(skip)]
    pub selected_addon: Option<(String, String)>,
    /// Names the `autosync_status_*` text, or is empty.
    #[serde(rename = "subtitleSyncState")]
    pub sync: String,
    #[serde(rename = "subtitleAutoSyncCapturedPositionMs")]
    pub captured_ms: Option<i64>,
    #[serde(rename = "subtitleAutoSyncCues")]
    pub cues: Vec<SubtitleLine>,
    #[serde(rename = "subtitleAutoSyncIsLoading")]
    pub reading_lines: bool,
    #[serde(rename = "subtitleAutoSyncErrorMessage")]
    pub lines_error: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitleLanguage {
    pub key: String,
    pub label: String,
    pub count: usize,
    pub is_selected: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitleOption {
    pub id: String,
    pub language_key: String,
    pub kind: String,
    pub index: i32,
    pub source_label: String,
    pub title: String,
    pub metadata: String,
    pub format_badge: String,
    pub is_selected: bool,
    pub is_auto_synced: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitleLine {
    pub index: usize,
    pub time_label: String,
    pub text: String,
}

impl Profile {
    /// `PlayerHost::open`, as far as subtitles and the remembered tracks go.
    pub fn play(&self, playing: Playing) -> Subtitles {
        let host = self.app.state::<PlayerHost>();
        let session = host.session.fetch_add(1, Ordering::SeqCst) + 1;
        AutoSyncSyncedSubtitle::clear();
        crate::audiosync::sync_shell_from_api(&self.app);
        *lock(&host.player) = Some(playing.player);
        *lock(&host.styling) = Some(styling::Sender(playing.delay));
        *lock(&host.changed) = Some(playing.changed);
        *lock(&host.controls) = Controls::default();
        *lock(&host.external_subtitles) = playing.subtitles.clone();
        *lock(&host.progress) = playing.progress.clone();
        match playing.progress {
            Some(progress) => host.load_subtitles(
                &self.app,
                session,
                &progress,
                &playing.hints,
                playing.subtitles,
                (&playing.source, playing.headers),
            ),
            None => host.init_subtitle_preferences(&self.app, session, &playing.source, playing.headers),
        }
        // The status of a run is shown as it changes (`PlayerHost::open`).
        let app = self.app.clone();
        let mut changes = AutoSyncSyncedSubtitle::subscribe();
        let status = crate::async_runtime::spawn(async move {
            while changes.changed().await.is_ok() {
                let host = app.state::<PlayerHost>();
                if host.session.load(Ordering::SeqCst) != session {
                    break;
                }
                host.rebuild_controls_only(session);
            }
        });
        Subtitles {
            app: self.app.clone(),
            session,
            status: status.inner().abort_handle(),
        }
    }
}

impl Profile {
    /// The add-on subtitles of what plays, for another player to go on with: the one on screen, or
    /// those in the preferred languages.
    pub fn playing_subtitles(&self) -> Vec<crate::external_player::SubtitleInput> {
        self.app.state::<PlayerHost>().external_subtitle_inputs()
    }
    /// The speech model as it is now (`audiosync_state_get`).
    pub fn speech_model(&self) -> SpeechModelState {
        let state = crate::audiosync::audiosync_state_get(self.api(), self.app.state());
        futures::FutureExt::now_or_never(state)
            .and_then(Result::ok)
            .map(|state| state.model)
            .unwrap_or_default()
    }
    /// Downloads the speech model, or deletes the one that is there.
    pub fn change_speech_model(&self) -> Result<SpeechModelState, String> {
        if self.speech_model().downloaded {
            crate::audiosync::audiosync_model_delete(self.app(), self.app.state())
        } else {
            crate::audiosync::audiosync_model_download(self.app(), self.app.state())
        }
    }
}

impl Drop for Subtitles {
    fn drop(&mut self) {
        self.close();
    }
}

impl Subtitles {
    /// The host, while this is still what plays.
    fn host(&self) -> Option<crate::State<'_, PlayerHost>> {
        let host = self.app.state::<PlayerHost>();
        (host.session.load(Ordering::SeqCst) == self.session).then_some(host)
    }

    /// Before the session ends: nothing reaches it afterwards.
    pub fn close(&self) {
        self.status.abort();
        let Some(host) = self.host() else { return };
        host.session.fetch_add(1, Ordering::SeqCst);
        *lock(&host.player) = None;
        *lock(&host.styling) = None;
        *lock(&host.changed) = None;
        *lock(&host.progress) = None;
        host.release_audio_fallback();
        AutoSyncSyncedSubtitle::clear();
        *lock(&host.subtitles) = Default::default();
    }

    /// `PlayerEvent::TracksChanged`.
    pub fn tracks_changed(&self, audio: &[MpvTrack], subtitles: &[MpvTrack], loading: bool) {
        if let Some(host) = self.host() {
            host.update_subtitles(&self.app, self.session, audio, subtitles, Some(loading));
        }
    }
    /// `PlayerEvent::PlaybackState`.
    pub fn loading_changed(&self, loading: bool) {
        if let Some(host) = self.host() {
            host.on_playback_loading_changed(&self.app, self.session, loading);
        }
    }

    pub fn panel(&self) -> SubtitlePanel {
        let Some(host) = self.host() else {
            return SubtitlePanel::default();
        };
        let fields = lock(&host.controls).subtitle_fields.clone();
        let mut panel: SubtitlePanel = serde_json::from_value(fields.into()).unwrap_or_default();
        panel.captured_ms = panel.captured_ms.filter(|at| *at >= 0);
        panel.selected_addon = host.selected_addon_subtitle();
        panel
    }

    /// Selects one of the video's own subtitles by its place in the list, or none below zero.
    pub fn choose_built_in(&self, index: i32) {
        if let Some(host) = self.host()
            && let Some(player) = host.current()
        {
            host.select_builtin(&self.app, &player, index);
        }
    }
    pub fn choose_addon(&self, index: usize) {
        if let Some(host) = self.host() {
            host.select_addon(&self.app, index);
        }
    }
    /// The user chose this audio track, which the title remembers.
    pub fn remember_audio(&self, track: Option<&MpvTrack>) {
        if let Some(host) = self.host() {
            host.persist_audio_selection(&self.app, track);
        }
    }
    /// A delay the user sets ends an alignment (`control_cancels_alignment`).
    pub fn cancel_alignment(&self) {
        if let Some(host) = self.host() {
            host.cancel_alignment();
        }
    }
    /// The lines around a position, or around the last one again.
    pub fn read_lines(&self, position_ms: Option<i64>) {
        if let Some(host) = self.host() {
            host.capture_lines(&self.app, position_ms.map(|at| at.max(0)));
        }
    }
    /// This line is being spoken where the lines were read.
    pub fn apply_line(&self, index: usize) {
        if let Some(host) = self.host() {
            host.cancel_alignment();
            host.apply_line(index);
        }
    }
}
