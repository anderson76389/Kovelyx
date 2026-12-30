//! Audio-based subtitle sync models, settings, and pinned ASR model metadata.
//!
//! Mirrors `AudioSyncSettings.kt` and `AsrModelFiles.kt` in `NuvioDesktop`.

use serde::{Deserialize, Serialize};

pub const ASR_MODEL_DOWNLOAD_MB: u32 = 74;
pub const ASR_MODEL_ORT_VERSION: &str = "gigaspeech-2023-12-12-ort-v1";
pub const ASR_MODEL_ORT_BASE_URL: &str =
    "https://github.com/NuvioMedia/speech-models/releases/download/gigaspeech-2023-12-12-ort-v1/";

#[derive(Debug, Clone, Copy)]
pub struct AsrModelAsset {
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

pub const PINNED_ORT_ASSETS: &[AsrModelAsset] = &[
    AsrModelAsset {
        name: "encoder.int8.ort",
        size: 72_881_256,
        sha256: "c35d7f458e9c0dd87e3d0b4399cc19c5345549d0b8bc9947aec902b82afb5bb2",
    },
    AsrModelAsset {
        name: "decoder.int8.ort",
        size: 547_512,
        sha256: "ec8ef35b880d1dfaf665bd790ce80b416e5334a78d45527f2049ee30a65cd60b",
    },
    AsrModelAsset {
        name: "joiner.int8.ort",
        size: 262_152,
        sha256: "e02f89cd9a95afc7d02bcadf466cc9003ca5b2b1fd88ee7e6ffd14c35e713639",
    },
    AsrModelAsset {
        name: "tokens.txt",
        size: 5_020,
        sha256: "0ef7d736bf4de3ef947292e4b119ef13f6808cd5f3aec225a843a7135ac1c2ce",
    },
];

pub fn total_pinned_model_bytes() -> u64 {
    PINNED_ORT_ASSETS.iter().map(|a| a.size).sum()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AudioSamplingMode {
    Off,
    #[default]
    Low,
    High,
}

impl AudioSamplingMode {
    /// On desktop, `OFF` normalizes to `LOW` just like `AudioSyncPlaybackSettings.kt`.
    pub fn desktop_normalized(self) -> Self {
        match self {
            Self::Off => Self::Low,
            other => other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSyncSettings {
    #[serde(default)]
    pub fallback_enabled: bool,
    #[serde(default)]
    pub sampling_mode: AudioSamplingMode,
}

impl Default for AudioSyncSettings {
    fn default() -> Self {
        Self {
            fallback_enabled: false,
            sampling_mode: AudioSamplingMode::Low,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechModelState {
    pub supported: bool,
    pub size_mb: u32,
    pub downloaded: bool,
    pub downloading: bool,
    pub progress: f32,
    pub error: Option<String>,
}

impl Default for SpeechModelState {
    fn default() -> Self {
        Self {
            supported: false,
            size_mb: 0,
            downloaded: false,
            downloading: false,
            progress: 0.0,
            error: None,
        }
    }
}

/// `AsrModelFiles.Format`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsrModelFormat {
    Ort,
    Onnx,
}

impl AsrModelFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Ort => "ort",
            Self::Onnx => "onnx",
        }
    }
}

/// Upstream ONNX fallback assets (`AsrModelFiles.legacy`).
pub const ASR_LEGACY_ASSETS: &[AsrModelAsset] = &[
    AsrModelAsset {
        name: "encoder.int8.onnx",
        size: 72_850_738,
        sha256: "d3eff4b1bd747bd781a47966795988539227d05638524b0313f26d3a166962d7",
    },
    AsrModelAsset {
        name: "decoder.int8.onnx",
        size: 540_688,
        sha256: "2b0580feb757696fa929922670b7126aaee609630349a1809fd5a2aee926d56e",
    },
    AsrModelAsset {
        name: "joiner.int8.onnx",
        size: 259_417,
        sha256: "80160e45cca71dd52f6b0a6d3d12be18126f5308b2d4ba03f001300fea377c64",
    },
    AsrModelAsset {
        name: "tokens.txt",
        size: 5_020,
        sha256: "0ef7d736bf4de3ef947292e4b119ef13f6808cd5f3aec225a843a7135ac1c2ce",
    },
];

/// Port of `AsrModelFiles` (files, versions, download sources and provider settings).
pub struct AsrModelFiles;

impl AsrModelFiles {
    pub const DOWNLOAD_MB: u32 = 74;
    pub const ONNX_VERSION: &'static str = "gigaspeech-2023-12-12";
    pub const ORT_VERSION: &'static str = "gigaspeech-2023-12-12-ort-v1";
    pub const TOKENS: &'static str = "tokens.txt";
    pub const ORT_DOWNLOAD: &'static str =
        "https://github.com/NuvioMedia/speech-models/releases/download/gigaspeech-2023-12-12-ort-v1/";
    pub const ONNX_DOWNLOAD: &'static str = "https://huggingface.co/k2-fsa/sherpa-onnx-zipformer-gigaspeech-2023-12-12/resolve/f7515a672ffb69232794aaaa44a0a360f7f25cd1/";
    pub const ONNX_UPSTREAM_NAMES: &'static [(&'static str, &'static str)] = &[
        ("encoder.int8.onnx", "encoder-epoch-30-avg-1.int8.onnx"),
        ("decoder.int8.onnx", "decoder-epoch-30-avg-1.int8.onnx"),
        ("joiner.int8.onnx", "joiner-epoch-30-avg-1.int8.onnx"),
        ("tokens.txt", "tokens.txt"),
    ];

    pub fn optimized() -> &'static [AsrModelAsset] {
        PINNED_ORT_ASSETS
    }
    pub fn legacy() -> &'static [AsrModelAsset] {
        ASR_LEGACY_ASSETS
    }
    pub fn provider_settings(format: AsrModelFormat, low_memory: bool) -> Vec<&'static str> {
        let mut settings = Vec::new();
        if format == AsrModelFormat::Ort {
            settings.push("GraphOptimizationLevel=0");
            settings.push("SessionConfig.session.use_memory_mapped_ort_model=1");
            settings.push("SessionConfig.session.use_ort_model_bytes_for_initializers=1");
        }
        if low_memory {
            settings.push("EnableCpuMemArena=0");
        }
        settings
    }
}
