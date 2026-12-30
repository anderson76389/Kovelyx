//! Close to the Windows notification area (`tray.rs` in the release, which writes the same file). Off
//! until it is chosen. While it is on there is an icon, and closing the window only hides it: what
//! plays and downloads go on. The menu of the icon opens the window again, or quits.
use gpui::App;
#[cfg(any(windows, test))]
use std::path::Path;
use std::path::PathBuf;

/// Only Windows has it, as in the release.
pub(crate) const SUPPORTED: bool = cfg!(windows);
#[cfg(any(windows, test))]
const KEY: &str = "close_to_tray";

fn file() -> Option<PathBuf> {
    let root = crate::services::app_data_root().ok()?;
    Some(root.join("nuvio_desktop_tray_settings.properties"))
}

#[cfg(any(windows, test))]
fn chosen(file: &Path) -> bool {
    std::fs::read_to_string(file).is_ok_and(|text| {
        let mut lines = text.lines().filter_map(|line| line.split_once('='));
        lines.any(|(key, value)| key.trim() == KEY && value.trim() == "true")
    })
}
#[cfg(any(windows, test))]
fn choose(file: &Path, on: bool) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(file, format!("{KEY}={on}\n"))
}

/// The icon is there, so there is a way back to a hidden window.
#[derive(Default)]
struct Installed(bool);
impl gpui::Global for Installed {}

pub(crate) fn is_on(cx: &App) -> bool {
    cx.try_global::<Installed>().is_some_and(|installed| installed.0)
}

/// Shows the icon if it was chosen, and again when the language changes.
pub(crate) fn start(cx: &mut App) {
    #[cfg(windows)]
    {
        let on = file().is_some_and(|file| chosen(&file));
        apply(on, cx);
        cx.observe_global::<crate::locale::Locale>(|cx| {
            if is_on(cx) {
                apply(true, cx);
            }
        })
        .detach();
    }
    #[cfg(not(windows))]
    let _ = cx;
}

/// What the switch in the settings does. An icon that cannot be shown turns it off again.
pub(crate) fn set(on: bool, cx: &mut App) {
    #[cfg(windows)]
    {
        apply(on, cx);
        let on = is_on(cx);
        if let Some(file) = file()
            && choose(&file, on).is_err()
        {
            eprintln!("Nuvio could not save what closing the window does.");
        }
    }
    #[cfg(not(windows))]
    let _ = (on, cx, file());
}

#[cfg(windows)]
fn apply(on: bool, cx: &mut App) {
    use crate::{instance::Tray, locale::tr};
    let there = if on {
        let menu = Tray {
            open: tr(cx, "desktop_tray_open", "Open Nuvio").into(),
            quit: tr(cx, "desktop_tray_quit", "Quit").into(),
        };
        let app = cx.to_async();
        menu.show(move || app.update(|cx| cx.quit()))
    } else {
        Tray::remove();
        false
    };
    cx.set_global(Installed(there));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_off_until_chosen_and_stays_chosen() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings/tray.properties");
        assert!(!chosen(&file));
        choose(&file, true).unwrap();
        assert!(chosen(&file));
        choose(&file, false).unwrap();
        assert!(!chosen(&file));
    }
}
