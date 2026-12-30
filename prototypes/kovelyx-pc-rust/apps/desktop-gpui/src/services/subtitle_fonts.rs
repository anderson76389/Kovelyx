//! Fonts the user added for subtitles. The shared store gives a font the same ID on every device.
use super::{Result, app_data_root, err};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

#[path = "../../shared/src/player_host/styling/fonts.rs"]
#[allow(dead_code)]
mod store;
pub(crate) use store::Font;

fn root() -> Result<PathBuf> {
    Ok(app_data_root()?.join("subtitle-fonts"))
}
pub(crate) fn installed() -> Vec<Font> {
    let fonts = root().ok().and_then(|root| store::installed(&root).ok());
    fonts.unwrap_or_default()
}
pub(crate) fn import(file: &Path) -> Result<String> {
    store::import(&root()?, file).map_err(err)
}
pub(crate) fn remove(id: &str) -> Result<()> {
    store::remove(&root()?, id).map_err(err)
}

/// A font of the user as the player needs it: its family, and a folder with nothing but that font.
/// It is there for as long as the folder is kept.
pub(crate) fn prepare(id: &str) -> Option<(String, tempfile::TempDir)> {
    if !id.starts_with("custom-") {
        return None;
    }
    let root = root().ok()?;
    let font = store::installed(&root)
        .ok()?
        .into_iter()
        .find(|font| font.id == id)?;
    let bytes = std::fs::read(root.join(&font.id)).ok()?;
    let family = store::family(&bytes).ok()?;
    let folder = tempfile::tempdir_in(&root).ok()?;
    std::fs::write(folder.path().join(format!("{}.ttf", font.id)), bytes).ok()?;
    Some((family, folder))
}

/// The fonts the interface can already draw with: the family of each id.
static SHOWN: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

pub(crate) struct Unseen {
    id: String,
    family: String,
    bytes: Vec<u8>,
}
/// Reads the fonts the interface cannot draw with yet.
pub(crate) fn unseen() -> Vec<Unseen> {
    let Ok(root) = root() else { return Vec::new() };
    let shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let shown = shown.unwrap_or_default();
    let missing = installed()
        .into_iter()
        .filter(|font| !shown.contains_key(&font.id));
    let read = |font: Font| {
        let bytes = std::fs::read(root.join(&font.id)).ok()?;
        let family = store::family(&bytes).ok()?;
        Some(Unseen {
            id: font.id,
            family,
            bytes,
        })
    };
    missing.filter_map(read).collect()
}
pub(crate) fn show(fonts: Vec<Unseen>, cx: &gpui::App) {
    let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let shown = shown.get_or_insert_default();
    for font in fonts {
        if cx.text_system().add_fonts(vec![font.bytes.into()]).is_ok() {
            shown.insert(font.id, font.family);
        }
    }
}

/// What the interface draws a font with, close to what a browser picks for the same kind.
pub(crate) fn family(id: &str) -> gpui::SharedString {
    let kind = match id {
        "serif" => 1,
        "mono" => 2,
        _ => 0,
    };
    let shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(family) = shown.as_ref().and_then(|shown| shown.get(id)) {
        return family.clone().into();
    }
    let families = if cfg!(windows) {
        ["Arial", "Times New Roman", "Consolas"]
    } else if cfg!(target_os = "macos") {
        ["Helvetica", "Times", "Menlo"]
    } else {
        ["DejaVu Sans", "DejaVu Serif", "DejaVu Sans Mono"]
    };
    families[kind].into()
}
