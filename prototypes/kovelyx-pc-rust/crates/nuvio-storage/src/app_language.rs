//! Shared global (not per-account or per-profile) app language preference for both desktops.
//! Preserve all unrelated .properties keys; reject multi-line or unbounded values.
use crate::{StorageError, settings_file::write_atomically};
use std::path::Path;
pub const FILE_NAME: &str = "nuvio_theme_settings.properties";
const KEY: &str = "selected_app_language";
pub fn load(path: &Path) -> Option<String> {
    let s = std::fs::read_to_string(path).ok()?;
    crate::properties::parse_properties(&s)
        .remove(KEY)
        .filter(|s| valid(s))
}
fn valid(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 40
        && code
            .split(['-', '_'])
            .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_alphanumeric()))
}
pub fn save(path: &Path, code: &str) -> Result<(), StorageError> {
    let code = code.trim();
    if !valid(code) {
        return Err(StorageError::Io("Invalid language tag.".into()));
    }
    let old = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(StorageError::Io(e.to_string())),
    };
    let mut text = old
        .lines()
        .filter(|l| !l.split_once(['=', ':']).is_some_and(|(k, _)| k.trim() == KEY))
        .collect::<Vec<_>>()
        .join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(KEY);
    text.push('=');
    text.push_str(code);
    text.push('\n');
    write_atomically(path, text.as_bytes())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changes_only_the_global_language_and_rejects_property_injection() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join(FILE_NAME);
        std::fs::write(&p, "# theme\nnav_bar_style=adaptive\nselected_app_language=de\n").unwrap();
        save(&p, "pt-BR").unwrap();
        assert_eq!(load(&p).as_deref(), Some("pt-BR"));
        let original = std::fs::read(&p).unwrap();
        assert!(save(&p, "nl\nnew_prop=evil").is_err());
        assert_eq!(original, std::fs::read(&p).unwrap());
        assert!(
            String::from_utf8(original)
                .unwrap()
                .contains("nav_bar_style=adaptive")
        );
    }
}
