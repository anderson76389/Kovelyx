//! `DesktopPlayerVolumeStorage`: the volume is kept for the next video, also after a restart. It is
//! the same file and key as the other desktop app, written 250 ms after the last change.
use gpui::AppContext as _;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

const FILE: &str = "nuvio_player_runtime.properties";
const KEY: &str = "volume_level";
const PERSIST_DELAY: Duration = Duration::from_millis(250);

pub(crate) struct RememberedVolume {
    /// None for a standalone player and in tests: nothing is read or written.
    folder: Option<PathBuf>,
    level: Option<f64>,
    write: Option<gpui::Task<()>>,
}

fn valid(level: f64) -> f64 {
    if level.is_finite() {
        level.clamp(0., 2.)
    } else {
        1.
    }
}

impl RememberedVolume {
    pub(crate) fn new(folder: Option<PathBuf>) -> Self {
        Self {
            folder,
            level: None,
            write: None,
        }
    }

    pub(crate) fn level(&mut self) -> f64 {
        let folder = &self.folder;
        *self.level.get_or_insert_with(|| {
            folder
                .as_deref()
                .and_then(|folder| load(&folder.join(FILE)))
                .map_or(1., valid)
        })
    }

    pub(crate) fn remember<T: 'static>(&mut self, level: f64, cx: &mut gpui::Context<T>) {
        let level = valid(level);
        self.level = Some(level);
        let Some(folder) = self.folder.clone() else { return };
        // Replacing the task drops the previous change if it was not written yet.
        self.write = Some(cx.background_spawn({
            let wait = cx.background_executor().timer(PERSIST_DELAY);
            async move {
                wait.await;
                if save(&folder, level).is_err() {
                    eprintln!("Could not save the player volume.");
                }
            }
        }));
    }
}

fn load(file: &Path) -> Option<f64> {
    std::fs::read_to_string(file).ok()?.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == KEY).then(|| value.trim().parse().ok()).flatten()
    })
}

fn save(folder: &Path, level: f64) -> std::io::Result<()> {
    let file = folder.join(FILE);
    let previous = std::fs::read_to_string(&file).unwrap_or_default();
    let mut text = String::new();
    for line in previous.lines() {
        if line.split_once('=').is_none_or(|(key, _)| key.trim() != KEY) {
            text.push_str(line);
            text.push('\n');
        }
    }
    text.push_str(&format!("{KEY}={level}\n"));
    let next = file.with_extension("tmp");
    std::fs::write(&next, text)?;
    std::fs::rename(next, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_volume_is_read_back_and_other_values_are_kept() {
        let folder = tempfile::tempdir().unwrap();
        let read = || RememberedVolume::new(Some(folder.path().into())).level();
        assert_eq!(read(), 1.);
        std::fs::write(folder.path().join(FILE), "other=7\nvolume_level=0.2\n").unwrap();
        assert_eq!(read(), 0.2);
        save(folder.path(), 0.35).unwrap();
        assert_eq!(read(), 0.35);
        let text = std::fs::read_to_string(folder.path().join(FILE)).unwrap();
        assert_eq!(text, "other=7\nvolume_level=0.35\n");
        save(folder.path(), 9.).unwrap();
        assert_eq!(read(), 2.);
        assert_eq!(RememberedVolume::new(None).level(), 1.);
    }
}
