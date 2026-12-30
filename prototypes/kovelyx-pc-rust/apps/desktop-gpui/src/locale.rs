//! Native labels are keyed by the same resources as the shipping desktop. Request-specific
//! provider names, titles, queries and credentials are never passed to a translation lookup.
use gpui::{App, AppContext, Global};
use std::path::PathBuf;
include!(concat!(env!("OUT_DIR"), "/locale.rs"));
#[path = "locale_codes.rs"]
mod codes;
pub(crate) use codes::OPTIONS;
#[derive(Clone)]
pub(crate) struct Locale {
    path: PathBuf,
    device: String,
    pub(crate) selected: &'static str,
    effective: &'static str,
}
impl Global for Locale {}
fn option(code: &str) -> Option<&'static str> {
    OPTIONS
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(code))
        .map(|(k, _)| *k)
}
fn effective(device: &str) -> &'static str {
    let normalized = device.replace('_', "-").to_ascii_lowercase();
    let mut parts = normalized.split('-');
    match parts.next().unwrap_or("") {
        "zh" if parts.any(|p| matches!(p, "hant" | "tw" | "hk" | "mo")) => "zh-Hant",
        "pt" if parts.any(|p| p == "br") => "pt-BR",
        lang => option(lang).filter(|k| *k != "device").unwrap_or("en"),
    }
}
fn lookup(code: &str, key: &str) -> Option<&'static str> {
    MESSAGES
        .binary_search_by(|(c, k, _)| (*c, *k).cmp(&(code, key)))
        .ok()
        .map(|i| MESSAGES[i].2)
}
impl Locale {
    pub(crate) fn load(path: PathBuf, device: String) -> Self {
        let selected = nuvio_storage::app_language::load(&path)
            .as_deref()
            .and_then(option)
            .unwrap_or("device");
        Self {
            path,
            selected,
            effective: if selected == "device" {
                effective(&device)
            } else {
                selected
            },
            device,
        }
    }
    pub(crate) fn save(&self, which: &str) -> Result<Self, String> {
        let selected = option(which).ok_or("Unsupported app language.")?;
        nuvio_storage::app_language::save(&self.path, selected)
            .map_err(|_| "Could not save your app language.".to_string())?;
        let mut next = self.clone();
        next.selected = selected;
        next.effective = if selected == "device" {
            effective(&self.device)
        } else {
            selected
        };
        Ok(next)
    }
    fn text(&self, key: &str) -> Option<&'static str> {
        text_in(self.effective, key)
    }
}
fn text_in(code: &str, key: &str) -> Option<&'static str> {
    lookup(code, key)
        .or_else(|| match code {
            "pt-BR" => lookup("pt", key),
            "zh-Hant" => lookup("zh", key),
            _ => None,
        })
        .or_else(|| lookup("en", key))
}
/// The language of the interface, for what is written away from it.
static SPOKEN: std::sync::RwLock<&str> = std::sync::RwLock::new("en");
/// A release resource without the interface at hand.
pub(crate) fn spoken(key: &str) -> Option<&'static str> {
    let code = *SPOKEN.read().unwrap_or_else(std::sync::PoisonError::into_inner);
    text_in(code, key)
}
/// The shipped AppLanguage direction set. Device mode uses the already resolved
/// supported locale; unsupported device languages retain the English LTR fallback.
fn is_rtl_language(code: &str) -> bool {
    matches!(code, "ar" | "he" | "ur")
}

pub(crate) fn is_rtl(cx: &App) -> bool {
    cx.try_global::<Locale>()
        .is_some_and(|locale| is_rtl_language(locale.effective))
}

/// The language the interface is shown in.
pub(crate) fn code(cx: &App) -> &'static str {
    cx.try_global::<Locale>().map_or("en", |locale| locale.effective)
}

pub(crate) fn tr(cx: &App, key: &str, fallback: &'static str) -> &'static str {
    cx.try_global::<Locale>()
        .and_then(|l| l.text(key))
        .unwrap_or(fallback)
}
/// Release resource, also available before the profile's locale has loaded.
pub(crate) fn resource(cx: &App, key: &str, fallback: &'static str) -> &'static str {
    cx.try_global::<Locale>()
        .and_then(|l| l.text(key))
        .or_else(|| lookup("en", key))
        .unwrap_or(fallback)
}
pub(crate) fn initialize(cx: &mut App) {
    cx.observe_global::<Locale>(|cx| {
        *SPOKEN.write().unwrap_or_else(std::sync::PoisonError::into_inner) = code(cx);
    })
    .detach();
    let loading = cx.background_spawn(async {
        crate::services::app_data_root().ok().map(|r| {
            Locale::load(
                r.join(nuvio_storage::app_language::FILE_NAME),
                sys_locale::get_locale().unwrap_or_else(|| "en".into()),
            )
        })
    });
    cx.spawn(async move |cx| {
        if let Some(language) = loading.await {
            cx.update(|cx| {
                if cx.try_global::<Locale>().is_none() {
                    cx.set_global(language);
                    cx.refresh_windows();
                }
            });
        }
    })
    .detach();
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_rtl_languages_and_device_do_not_guess_unsupported_direction() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(nuvio_storage::app_language::FILE_NAME);
        for code in ["ar", "he", "ur"] {
            let device = Locale::load(path.clone(), format!("{code}-test"));
            assert!(is_rtl_language(device.effective));
            assert_ne!(
                device.text("compose_nav_search"),
                lookup("en", "compose_nav_search")
            );
        }
        let base = Locale::load(path.clone(), "en-US".into());
        base.save("ar").unwrap();
        assert!(is_rtl_language(
            Locale::load(path.clone(), "en-US".into()).effective
        ));
        base.save("device").unwrap();
        assert!(!is_rtl_language(Locale::load(path, "fa-IR".into()).effective));
    }

    /// A text that is missing from `locales.keys` would stay in English in every language.
    #[test]
    fn every_text_the_app_names_is_shipped() {
        fn sources(dir: &std::path::Path, found: &mut String) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    sources(&path, found);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    found.push_str(&std::fs::read_to_string(path).unwrap());
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let english = root.join("../../assets/i18n/en.json");
        let english: serde_json::Map<String, serde_json::Value> =
            serde_json::from_slice(&std::fs::read(english).unwrap()).unwrap();
        let mut source = String::new();
        sources(&root.join("src"), &mut source);
        // What the shared code says names its texts as well (`nuvio_core::ui_text`).
        let mut shared = Vec::new();
        for entry in std::fs::read_dir(root.join("../../crates")).unwrap() {
            let mut code = String::new();
            sources(&entry.unwrap().path().join("src"), &mut code);
            shared.push(code);
        }
        for name in ["usenet_platform.rs", "servers.rs", "party.rs"] {
            let file = root.join("shared/src").join(name);
            shared.push(std::fs::read_to_string(file).unwrap());
        }
        source.extend(shared);
        let missing: std::collections::BTreeSet<_> = source
            .split('"')
            .filter(|word| word.contains('_'))
            .filter(|word| english.contains_key(word.split('.').next().unwrap_or_default()))
            .filter(|word| lookup("en", word).is_none())
            .collect();
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn release_dictionaries_and_device_fallback_are_real() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join(nuvio_storage::app_language::FILE_NAME);
        let s = Locale::load(p.clone(), "zh_TW".into());
        assert_eq!(s.effective, "zh-Hant");
        assert_eq!(s.selected, "device");
        let s = s.save("nl").unwrap();
        assert_eq!(s.text("compose_nav_search"), Some("Zoeken"));
        assert_eq!(Locale::load(p, "de-DE".into()).selected, "nl");
        assert_eq!(s.save("device").unwrap().effective, "zh-Hant");
        assert!(s.save("xx").is_err());
        assert_eq!(effective("pt-BR"), "pt-BR");
        assert_eq!(effective("fr-FR"), "fr");
        assert_eq!(effective("x-fake"), "en");
        assert!(OPTIONS.len() >= 30 && lookup("en", "lang_dutch").is_some());
    }
}
