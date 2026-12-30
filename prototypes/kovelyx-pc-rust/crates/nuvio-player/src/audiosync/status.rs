//! Audio-sync progress status and speech-model status (`AudioSyncStatus.kt`,
//! `SubtitleSyncStatus.kt`).

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use super::models::SpeechModelState;

/// Progress worth showing to the user.
#[derive(Debug, Clone, PartialEq)]
pub enum AudioSyncStatus {
    Failed,
    /// A subtitle was picked and the audio is being analysed.
    Listening,
    /// No second decoder for this codec: syncing uses the playing audio only, without look-ahead.
    LiveOnly {
        mime_type: String,
    },
    /// The early estimate could not be confirmed; subtitles are back on the file's own timing.
    Withdrawn,
    /// An early, unconfirmed estimate was applied; it keeps adjusting until confirmed.
    Estimated {
        offset_ms: i64,
    },
    /// Subtitles now follow the audio; `offset_ms` is the applied delay at the playhead.
    Synced {
        offset_ms: i64,
        rate_corrected: bool,
    },
    /// The subtitle timing changed partway through (a different cut).
    Adjusted {
        offset_ms: i64,
    },
}

/// Download state and actions for the optional on-device English speech model.
pub trait SpeechModelActions: Send + Sync {
    fn download(&self);
    fn delete(&self);
}

struct SubtitleSyncState {
    speech_model: SpeechModelState,
    model_actions: Option<Arc<dyn SpeechModelActions>>,
}

fn state() -> &'static Mutex<SubtitleSyncState> {
    static STATE: OnceLock<Mutex<SubtitleSyncState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(SubtitleSyncState {
            speech_model: SpeechModelState::default(),
            model_actions: None,
        })
    })
}

fn lock() -> MutexGuard<'static, SubtitleSyncState> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

/// Upstream `SubtitleSyncStatus` object, reusing `models::SpeechModelState`.
pub struct SubtitleSyncStatus;

impl SubtitleSyncStatus {
    pub fn speech_model() -> SpeechModelState {
        lock().speech_model.clone()
    }
    pub fn publish_speech_model(state: SpeechModelState) {
        lock().speech_model = state;
    }
    pub fn model_actions() -> Option<Arc<dyn SpeechModelActions>> {
        lock().model_actions.clone()
    }
    pub fn set_model_actions(actions: Option<Arc<dyn SpeechModelActions>>) {
        lock().model_actions = actions;
    }
}
