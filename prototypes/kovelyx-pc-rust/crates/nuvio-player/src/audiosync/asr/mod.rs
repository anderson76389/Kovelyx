//! Desktop ASR matching modules (`asr/` at 3bc13a527).

mod asr_sync_engine;
mod asr_tokens;
mod speech_segmenter;
mod subtitle_bridge;
mod word_anchor_matcher;

pub use asr_sync_engine::{AsrLock, AsrSyncEngine, ReferenceSubtitle, SpeechToText};
pub use asr_tokens::AsrTokens;
pub use speech_segmenter::SpeechSegmenter;
pub use subtitle_bridge::{BridgeFit, SubtitleBridge};
pub use word_anchor_matcher::{AnchorFit, HeardWord, MAX_SHIFT_SEC, Votes, WordAnchorMatcher};
