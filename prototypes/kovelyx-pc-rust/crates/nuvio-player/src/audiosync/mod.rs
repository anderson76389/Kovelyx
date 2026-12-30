//! Audio-based subtitle synchronization engine (`AudioSyncSettings`, ASR model metadata, FFT,
//! speech timeline, Silero VAD, analyzer, subtitle track and cross-correlation aligner).

pub mod aligner;
pub mod analyzer;
pub mod asr;
pub mod fft;
pub mod models;
pub mod planner;
pub mod pool;
#[cfg(test)]
mod reliability_tests;
mod sdh;
pub mod sherpa;
pub mod silero;
pub mod spot;
pub mod spot_reader;
pub mod status;
pub mod timeline;
pub mod track;
pub mod tracker;

#[cfg(test)]
pub(crate) mod test_support;

pub use aligner::{Estimate, JointMatch, JointStarts, PreparedSpeech, SubtitleAudioAligner};
pub use analyzer::{ChunkListener, SpeechAnalyzer};
pub use fft::{Fft, fft_for, fft_size_for};
pub use models::{
    ASR_LEGACY_ASSETS, ASR_MODEL_DOWNLOAD_MB, ASR_MODEL_ORT_BASE_URL, ASR_MODEL_ORT_VERSION, AsrModelAsset,
    AsrModelFiles, AsrModelFormat, AudioSamplingMode, AudioSyncSettings, PINNED_ORT_ASSETS, SpeechModelState,
    total_pinned_model_bytes,
};
pub use planner::DialogueSpotPlanner;
pub use pool::{SubtitleCandidatePool, Winner};
pub use sherpa::{
    DesktopAudioSyncRecognizers, DesktopSharedRecognizer, DesktopSpeechToText, RecognizerFiles,
    configure_runtime_dir,
};
pub use silero::{SileroVad, SileroVadWeights, load_weights};
pub use spot::{
    AudioSyncRecognizers, AudioSyncReference, AudioSyncSpotReader, AudioSyncSpotRequest, AudioSyncSpotResult,
    AudioSyncSpotSink, SpotAudioSyncEngine,
};
pub use spot_reader::LibmpvSpotReader;
pub use status::{AudioSyncStatus, SpeechModelActions, SubtitleSyncStatus};
pub use timeline::{FRAME_DURATION_MS, FRAME_DURATION_US, SpeechSegment, SpeechTimeline};
pub use track::SubtitleSpeechTrack;
pub use tracker::{
    AudioSyncTracker, MAX_ANALYSIS_FRAMES, MAX_SHIFT_MS, Outcome, ProvisionalPolicy, SubtitleSyncModel,
    SubtitleSyncSegment,
};
