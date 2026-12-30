//! libmpv audio spot reader for AudioSync (`LibmpvSpotReader.kt`).

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use crate::audiosync::spot::{
    AudioSyncSpotReader, AudioSyncSpotRequest, AudioSyncSpotResult, AudioSyncSpotSink,
};
use crate::mpv_ffi::{self, MpvEvent, MpvHandle};

const SAMPLE_RATE: usize = 16_000;
const BYTES_PER_SAMPLE: usize = 4;
const CHUNK_SAMPLES: usize = SAMPLE_RATE;
const READAHEAD_MS: i64 = 2_000;
const MAX_SEEK_MISS_MS: f64 = 30_000.0;
const MIN_SPEED_RATIO: f64 = 3.0;
const WAIT_SECONDS: f64 = 0.1;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);

pub struct LibmpvSpotReader {
    cache_dir: PathBuf,
}

struct Spot {
    decoded_ms: i64,
    failure: Option<String>,
}

impl LibmpvSpotReader {
    pub fn new(cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            cache_dir: cache_dir.into(),
        }
    }

    fn library() -> Option<&'static mpv_ffi::MpvApi> {
        if let Some(api) = mpv_ffi::global_api() {
            return Some(api);
        }
        let candidates = mpv_ffi::library_candidates(mpv_ffi::libmpv_path_override().as_deref(), &[]);
        let api = mpv_ffi::load_global(&candidates).ok();
        if api.is_none() {
            log::warn!("libmpv is not available for audio sampling");
        }
        api
    }

    fn temp_pcm(directory: &Path) -> Option<PathBuf> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // libmpv takes a UTF-8 output filename. Do not write to a lossy alias
            // or let the process umask make decoded audio readable by other users.
            directory.to_str()?;
            options.mode(0o600);
        }
        for _ in 0..100 {
            let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let path = directory.join(format!("spot-{}-{id}.pcm", std::process::id()));
            match options.open(&path) {
                Ok(_) => return Some(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return None,
            }
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn read_spot(
        request: &AudioSyncSpotRequest,
        spot_start_ms: i64,
        pcm: &Path,
        sink: &dyn AudioSyncSpotSink,
        length_for: &mut dyn FnMut(f64) -> i64,
    ) -> Spot {
        let Some(api) = Self::library() else {
            return Spot {
                decoded_ms: 0,
                failure: Some("audio decoder unavailable".to_string()),
            };
        };
        let Ok(handle) = MpvHandle::create(api) else {
            return Spot {
                decoded_ms: 0,
                failure: Some("audio decoder unavailable".to_string()),
            };
        };
        let mut options: Vec<(&str, String)> = vec![
            ("config", "no".into()),
            ("terminal", "no".into()),
            ("idle", "no".into()),
            ("vid", "no".into()),
            ("sid", "no".into()),
            ("ytdl", "no".into()),
            ("load-scripts", "no".into()),
            ("audio-display", "no".into()),
            ("input-default-bindings", "no".into()),
            ("cache", "no".into()),
            ("demuxer-readahead-secs", (READAHEAD_MS / 1_000).to_string()),
            ("network-timeout", "20".into()),
            ("hr-seek", "yes".into()),
            ("ao", "pcm".into()),
            ("ao-pcm-file", pcm.to_string_lossy().into_owned()),
            ("ao-pcm-waveheader", "no".into()),
            ("audio-format", "float".into()),
            ("audio-samplerate", SAMPLE_RATE.to_string()),
            ("audio-channels", "mono".into()),
            ("start", seconds(spot_start_ms)),
            ("end", seconds(spot_start_ms + request.spot_ms)),
        ];
        if let Some(language) = request
            .audio_language
            .as_deref()
            .filter(|language| !language.trim().is_empty())
        {
            options.push(("alang", language.to_string()));
        }
        for (name, value) in &request.headers {
            if name.eq_ignore_ascii_case("User-Agent") {
                options.push(("user-agent", value.clone()));
            } else if name.eq_ignore_ascii_case("Referer") {
                options.push(("referrer", value.clone()));
            } else {
                options.push(("http-header-fields-append", format!("{name}: {value}")));
            }
        }
        for (name, value) in options {
            let _ = handle.set_option_string(name, &value);
        }
        if handle.initialize().is_err() {
            return Spot {
                decoded_ms: 0,
                failure: Some("audio decoder unavailable".to_string()),
            };
        }
        let _ = handle.command(&["loadfile", &request.url]);
        let mut length_ms = request.spot_ms;
        let mut started = false;
        loop {
            if sink.is_cancelled() {
                return Spot {
                    decoded_ms: 0,
                    failure: None,
                };
            }
            let event = handle.wait_event(WAIT_SECONDS);
            match event {
                MpvEvent::FileLoaded => {
                    if property(&handle, "seekable").as_deref() == Some("no") {
                        return Spot {
                            decoded_ms: 0,
                            failure: Some("stream cannot seek".to_string()),
                        };
                    }
                    let size = property(&handle, "file-size")
                        .and_then(|value| value.parse::<i64>().ok())
                        .unwrap_or(0);
                    let duration_ms = property(&handle, "duration")
                        .and_then(|value| value.parse::<f64>().ok())
                        .map(|value| value * 1_000.0)
                        .unwrap_or(0.0);
                    length_ms = length_for(if size > 0 && duration_ms > 0.0 {
                        size as f64 / duration_ms
                    } else {
                        0.0
                    });
                    if length_ms <= 0 {
                        return Spot {
                            decoded_ms: 0,
                            failure: None,
                        };
                    }
                }
                MpvEvent::PlaybackRestart => {
                    if !started {
                        started = true;
                        let position_ms = property(&handle, "time-pos")
                            .and_then(|value| value.parse::<f64>().ok())
                            .map(|value| value * 1_000.0);
                        if let Some(position_ms) = position_ms
                            && (position_ms - spot_start_ms as f64).abs() > MAX_SEEK_MISS_MS
                        {
                            return Spot {
                                decoded_ms: 0,
                                failure: Some("stream cannot seek".to_string()),
                            };
                        }
                    }
                }
                MpvEvent::EndFile { .. } | MpvEvent::Shutdown => break,
                _ => {}
            }
            if started
                && file_len(pcm) / BYTES_PER_SAMPLE as u64
                    >= (length_ms.max(0) as u64) * SAMPLE_RATE as u64 / 1_000
            {
                break;
            }
        }
        let decoded_ms = (file_len(pcm) / BYTES_PER_SAMPLE as u64) as i64 * 1_000 / SAMPLE_RATE as i64;
        Spot {
            decoded_ms: decoded_ms.min(length_ms),
            failure: None,
        }
    }

    fn emit(pcm: &Path, spot_start_ms: i64, sink: &dyn AudioSyncSpotSink) -> bool {
        let Ok(mut file) = File::open(pcm) else {
            return false;
        };
        let total = (file_len(pcm) / BYTES_PER_SAMPLE as u64) as usize;
        if total == 0 {
            return false;
        }
        let mut bytes = vec![0u8; CHUNK_SAMPLES * BYTES_PER_SAMPLE];
        let mut offset = 0usize;
        while offset < total {
            if sink.is_cancelled() {
                return false;
            }
            let count = CHUNK_SAMPLES.min(total - offset);
            if file.read_exact(&mut bytes[..count * BYTES_PER_SAMPLE]).is_err() {
                return false;
            }
            let mut samples = Vec::with_capacity(count);
            let (chunks, _) = bytes[..count * BYTES_PER_SAMPLE].as_chunks::<4>();
            for chunk in chunks {
                samples.push(f32::from_le_bytes(*chunk));
            }
            let time_us = spot_start_ms * 1_000 + offset as i64 * 1_000_000 / SAMPLE_RATE as i64;
            sink.on_pcm(&samples, count, SAMPLE_RATE as i32, time_us);
            offset += count;
        }
        true
    }
}

impl AudioSyncSpotReader for LibmpvSpotReader {
    fn is_unmetered(&self) -> bool {
        true
    }

    fn read(&self, request: &AudioSyncSpotRequest, sink: &dyn AudioSyncSpotSink) -> AudioSyncSpotResult {
        if Self::library().is_none() {
            return AudioSyncSpotResult {
                sampled: 0,
                bytes: 0,
                failure: Some("audio decoder unavailable".to_string()),
            };
        }
        let directory = self.cache_dir.join("audiosync");
        let _ = std::fs::create_dir_all(&directory);
        let started_at = Instant::now();
        let mut bytes = 0i64;
        let mut sampled = 0i32;
        let mut failure = None;
        let mut bytes_per_ms = 0.0f64;
        for (index, spot_start_ms) in request.spots_ms.iter().copied().enumerate() {
            if sink.is_cancelled() || bytes >= request.max_bytes {
                break;
            }
            let remaining_spots = (request.spots_ms.len() - index) as i64;
            let share = (request.target_bytes - bytes).max(0) / remaining_spots;
            let elapsed_ms = started_at.elapsed().as_secs_f64() * 1_000.0;
            let fast = bytes_per_ms <= 0.0
                || elapsed_ms <= 0.0
                || bytes as f64 / elapsed_ms >= MIN_SPEED_RATIO * bytes_per_ms;
            let Some(pcm) = Self::temp_pcm(&directory) else {
                failure = Some("audio decoder unavailable".to_string());
                break;
            };
            let spot = Self::read_spot(request, spot_start_ms, &pcm, sink, &mut |rate| {
                bytes_per_ms = rate;
                if rate <= 0.0 {
                    return request.spot_ms;
                }
                let budget_ms = ((share.min(request.max_bytes - bytes) as f64 / rate) as i64) - READAHEAD_MS;
                if budget_ms >= request.spot_ms {
                    request.spot_ms
                } else if budget_ms >= request.min_spot_ms {
                    budget_ms
                } else if fast {
                    request.min_spot_ms
                } else {
                    0
                }
            });
            if let Some(message) = spot.failure {
                failure = Some(message);
                let _ = std::fs::remove_file(&pcm);
                break;
            }
            if spot.decoded_ms > 0 {
                if bytes_per_ms > 0.0 {
                    bytes += ((spot.decoded_ms + READAHEAD_MS) as f64 * bytes_per_ms) as i64;
                }
                if Self::emit(&pcm, spot_start_ms, sink) {
                    sampled += 1;
                    sink.on_spot_end();
                }
            }
            let _ = std::fs::remove_file(&pcm);
        }
        AudioSyncSpotResult {
            sampled,
            bytes,
            failure,
        }
    }
}

fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

fn property(handle: &MpvHandle, name: &str) -> Option<String> {
    handle.get_property_string(name)
}

fn seconds(ms: i64) -> String {
    format!("{:.3}", ms as f64 / 1_000.0)
}

#[cfg(test)]
mod tests {
    use super::seconds;

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_audio_spots_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let path = super::LibmpvSpotReader::temp_pcm(&std::env::temp_dir()).unwrap();
        let permissions = std::fs::metadata(&path).unwrap().permissions();
        std::fs::remove_file(path).unwrap();
        assert_eq!(permissions.mode() & 0o077, 0);
    }

    #[test]
    fn seconds_format_uses_three_decimals() {
        assert_eq!(seconds(0), "0.000");
        assert_eq!(seconds(1_234), "1.234");
        assert_eq!(seconds(30_000), "30.000");
    }
}
