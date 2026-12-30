//! Shared libmpv playback, rendering, track selection and subtitle services.

pub mod audiosync;
pub mod autosync;
pub mod chapters;
pub mod content_end;
pub mod languages;
pub mod macos_config;
pub mod mpv_errors;
pub mod mpv_ffi;
pub mod mpv_session;
pub mod next_episode;
pub mod skip_intro;
pub mod skip_sources;
pub mod subtitle_cues;
pub mod subtitle_matching;
pub mod subtitle_selection;
pub mod track_selection;
pub mod tracks;

/// The native playback session used by the desktop service adapters.
pub type NativePlayer = mpv_session::MpvSession;
