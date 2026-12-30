//! The short sounds of moving around with the arrows or the gamepad. The sounds, their switch and
//! its file are the release's (`controller_sound.rs`).
//!
//! The release keeps the audio device open for as long as it runs, which also keeps the computer from
//! going to sleep. Here it is open from the first sound until a minute without any.
use gpui::App;
use nuvio_gpui_tracking::controller_sound::ControllerSoundShell;
pub(super) use nuvio_gpui_tracking::controller_sound::SoundKind as Sound;
use std::{path::Path, time::Duration};

const IDLE: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Sounds {
    shell: Option<ControllerSoundShell>,
    /// Read from the file the first time.
    enabled: Option<bool>,
    idle: Option<gpui::Task<()>>,
}
impl gpui::Global for Sounds {}
impl Drop for Sounds {
    fn drop(&mut self) {
        close(self.shell.take());
    }
}

/// On until it was turned off.
fn saved(root: &Path) -> bool {
    let text = std::fs::read_to_string(root.join("nuvio_controller_sound.properties"));
    let text = text.unwrap_or_default();
    let mut lines = text.lines().filter_map(|line| line.split_once('='));
    lines
        .find(|(key, _)| key.trim() == "enabled")
        .is_none_or(|(_, value)| value.trim() == "true")
}

/// Waits for its thread, elsewhere.
fn close(shell: Option<ControllerSoundShell>) {
    if let Some(shell) = shell {
        std::thread::spawn(move || shell.shutdown());
    }
}

pub(super) fn is_on(cx: &App) -> bool {
    let known = cx.try_global::<Sounds>().and_then(|sounds| sounds.enabled);
    known.unwrap_or_else(|| crate::services::app_data_root().is_ok_and(|root| saved(&root)))
}

pub(super) fn set(on: bool, cx: &mut App) -> Result<(), String> {
    let root = crate::services::app_data_root().map_err(|error| error.to_string())?;
    let sounds = cx.default_global::<Sounds>();
    let shell = sounds
        .shell
        .get_or_insert_with(|| ControllerSoundShell::new(root));
    shell.set_enabled(on)?;
    sounds.enabled = Some(on);
    if !on {
        close(sounds.shell.take());
    } else {
        wait(cx);
    }
    Ok(())
}

pub(super) fn play(sound: Sound, cx: &mut App) {
    // Tests run where nobody listens.
    if cfg!(test) || !is_on(cx) {
        return;
    }
    let Ok(root) = crate::services::app_data_root() else {
        return;
    };
    let sounds = cx.default_global::<Sounds>();
    sounds.enabled = Some(true);
    let shell = sounds
        .shell
        .get_or_insert_with(|| ControllerSoundShell::new(root));
    shell.play(sound);
    wait(cx);
}

fn wait(cx: &mut App) {
    let idle = cx.spawn(async move |cx| {
        cx.background_executor().timer(IDLE).await;
        cx.update(|cx| close(cx.default_global::<Sounds>().shell.take()));
    });
    cx.default_global::<Sounds>().idle = Some(idle);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_are_on_until_turned_off() {
        let root = tempfile::tempdir().unwrap();
        assert!(saved(root.path()));
        let file = root.path().join("nuvio_controller_sound.properties");
        std::fs::write(&file, "enabled=false\n").unwrap();
        assert!(!saved(root.path()));
        std::fs::write(&file, "enabled=true\n").unwrap();
        assert!(saved(root.path()));
    }
}
