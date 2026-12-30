//! `ControllerSoundPlayer.kt` + `DesktopControllerSound.kt`: controller/keyboard navigation sounds.
//!
//! New, locally synthesized controller feedback. These earcons are not the upstream recording.
//! Clips play at -15 dB; stopped clips restart at frame zero, navigation is debounced for 60 ms.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::State;

const ENABLED_KEY: &str = "enabled";
const NAVIGATE_DEBOUNCE_MS: u64 = 60;
const MASTER_GAIN_DB: f32 = -15.0;

const SAMPLE_RATE: u32 = 48_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SoundKind {
    Navigate,
    Select,
    Back,
}

impl SoundKind {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "navigate" => Some(Self::Navigate),
            "select" => Some(Self::Select),
            "back" => Some(Self::Back),
            _ => None,
        }
    }

    fn tone(self) -> (u32, f32, f32) {
        match self {
            Self::Navigate => (40, 740.0, 620.0),
            Self::Select => (76, 550.0, 950.0),
            Self::Back => (70, 660.0, 330.0),
        }
    }

    fn samples(self) -> Vec<f32> {
        let (duration_ms, start_hz, end_hz) = self.tone();
        let count = (SAMPLE_RATE * duration_ms / 1000) as usize;
        let attack = (SAMPLE_RATE * 4 / 1000) as usize;
        let release = (SAMPLE_RATE * 18 / 1000) as usize;
        (0..count)
            .map(|index| {
                let t = index as f32 / SAMPLE_RATE as f32;
                let duration = count as f32 / SAMPLE_RATE as f32;
                let phase =
                    std::f32::consts::TAU * (start_hz * t + (end_hz - start_hz) * t * t / (2.0 * duration));
                let rise = (index as f32 / attack as f32).min(1.0);
                let fall = ((count - 1 - index) as f32 / release as f32).min(1.0);
                let envelope = rise * rise * fall * fall;
                0.6 * envelope * phase.sin()
            })
            .collect()
    }
}

enum SoundCommand {
    Play(SoundKind),
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControllerSoundState {
    pub supported: bool,
    pub enabled: bool,
}

pub struct ControllerSoundShell {
    store_path: PathBuf,
    enabled: AtomicBool,
    sender: Mutex<Option<Sender<SoundCommand>>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl ControllerSoundShell {
    pub fn new(data_dir: PathBuf) -> Self {
        let store_path = data_dir.join("nuvio_controller_sound.properties");
        let enabled = load_enabled(&store_path).unwrap_or(true);
        let (sender, receiver) = mpsc::channel::<SoundCommand>();
        let thread = std::thread::Builder::new()
            .name("NuvioControllerSound".into())
            .spawn(move || run_audio_thread(receiver))
            .ok();
        Self {
            store_path,
            enabled: AtomicBool::new(enabled),
            sender: Mutex::new(Some(sender)),
            thread: Mutex::new(thread),
        }
    }

    pub fn state(&self) -> ControllerSoundState {
        ControllerSoundState {
            supported: true,
            enabled: self.enabled.load(Ordering::Relaxed),
        }
    }

    pub fn set_enabled(&self, enabled: bool) -> Result<ControllerSoundState, String> {
        save_enabled(&self.store_path, enabled).map_err(|error| error.to_string())?;
        self.enabled.store(enabled, Ordering::Relaxed);
        Ok(self.state())
    }

    pub fn play(&self, kind: SoundKind) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        let sender = self.sender.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(sender) = sender.as_ref() {
            let _ = sender.send(SoundCommand::Play(kind));
        }
    }

    pub fn shutdown(&self) {
        self.sender
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(thread) = self
            .thread
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            let _ = thread.join();
        }
    }
}

fn run_audio_thread(receiver: mpsc::Receiver<SoundCommand>) {
    let Ok(sink) = rodio::DeviceSinkBuilder::open_default_sink() else {
        log::warn!("controller sounds disabled: no default audio output");
        return;
    };
    let gain = 10f32.powf(MASTER_GAIN_DB / 20.0);
    let mut players: std::collections::HashMap<SoundKind, rodio::Player> = std::collections::HashMap::new();
    let mut last_navigate: Option<Instant> = None;
    while let Ok(SoundCommand::Play(kind)) = receiver.recv() {
        if kind == SoundKind::Navigate {
            let now = Instant::now();
            if last_navigate
                .is_some_and(|last| now.duration_since(last) < Duration::from_millis(NAVIGATE_DEBOUNCE_MS))
            {
                continue;
            }
            last_navigate = Some(now);
        }
        let source = rodio::buffer::SamplesBuffer::new(
            std::num::NonZero::new(1).unwrap(),
            std::num::NonZero::new(SAMPLE_RATE).unwrap(),
            kind.samples(),
        );
        // Dropping the previous player stops the clip before restarting it at frame 0.
        players.remove(&kind);
        let player = rodio::Player::connect_new(sink.mixer());
        player.set_volume(gain);
        player.append(source);
        players.insert(kind, player);
    }
}

fn load_enabled(path: &Path) -> Option<bool> {
    let content = std::fs::read_to_string(path).ok()?;
    content.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == ENABLED_KEY).then(|| value.trim() == "true")
    })
}

fn save_enabled(path: &Path, enabled: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, format!("{ENABLED_KEY}={enabled}\n"))
}

#[tauri::command]
pub fn controller_sound_state(shell: State<'_, ControllerSoundShell>) -> ControllerSoundState {
    shell.state()
}

#[tauri::command]
pub fn controller_sound_set_enabled(
    shell: State<'_, ControllerSoundShell>,
    enabled: bool,
) -> Result<ControllerSoundState, String> {
    shell.set_enabled(enabled)
}

#[tauri::command]
pub fn controller_sound_play(shell: State<'_, ControllerSoundShell>, kind: String) {
    if let Some(kind) = SoundKind::parse(&kind) {
        shell.play(kind);
    }
}

#[cfg(test)]
mod tests {
    use super::{SAMPLE_RATE, SoundKind};

    #[test]
    fn earcons_are_bounded_and_fade_to_silence() {
        for kind in [SoundKind::Navigate, SoundKind::Select, SoundKind::Back] {
            let samples = kind.samples();
            let (duration_ms, _, _) = kind.tone();
            assert_eq!(samples.len(), (SAMPLE_RATE * duration_ms / 1000) as usize);
            assert_eq!(samples[0], 0.0);
            assert_eq!(*samples.last().unwrap(), 0.0);
            assert!(samples.iter().all(|s| s.is_finite() && s.abs() <= 0.6));
            assert!(samples.iter().any(|s| s.abs() > 0.4));
            assert!(samples[..48].iter().all(|s| s.abs() < 0.05));
            assert!(samples[samples.len() - 48..].iter().all(|s| s.abs() < 0.05));
        }
    }

    #[test]
    fn earcons_are_distinguishable() {
        let navigate = SoundKind::Navigate.samples();
        let select = SoundKind::Select.samples();
        let back = SoundKind::Back.samples();
        assert_ne!(navigate, select);
        assert_ne!(navigate, back);
        assert_ne!(select, back);
    }
}
