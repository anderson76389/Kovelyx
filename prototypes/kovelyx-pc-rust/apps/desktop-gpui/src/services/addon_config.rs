//! The installed provider's own configuration page. Derive only from the active profile's
//! stored manifest, not from an untrusted outgoing link in the manifest body.
use super::{Data, ManagedAddon, Result};
use url::Url;

pub(crate) fn configurable(addon: &ManagedAddon) -> bool {
    addon
        .manifest
        .as_ref()
        .is_some_and(|m| m.behavior_hints.configurable || m.behavior_hints.configuration_required)
}

fn page(input: &str) -> Option<String> {
    if input.len() > 8192
        || input.contains('\\')
        || input.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let mut u = Url::parse(input).ok()?;
    if !matches!(u.scheme(), "http" | "https")
        || !u.has_host()
        || !u.username().is_empty()
        || u.password().is_some()
    {
        return None;
    }
    u.set_query(None);
    u.set_fragment(None);
    let path = u.path().trim_end_matches('/');
    let prefix = path
        .strip_suffix("/manifest.json")
        .unwrap_or(path)
        .trim_end_matches('/');
    let path = format!("{prefix}/configure");
    u.set_path(&path);
    Some(u.into())
}
impl Data {
    pub(crate) fn addon_configuration(&self, selected: &str) -> Result<String> {
        self.own_addons()?;
        let row = self
            .addon_list()?
            .into_iter()
            .find(|r| r.manifest_url == selected)
            .ok_or("That addon is no longer installed.")?;
        if !configurable(&row) {
            return Err("This addon does not offer a configuration page.".into());
        }
        page(&row.manifest_url).ok_or_else(|| "This addon's configuration address cannot be opened.".into())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    #[test]
    fn configuration_drops_query_and_fragment_preserves_installed_origin() {
        let selected = "https://installed.example:444/prefix%20one/sub/manifest.json?private=example#discard";
        assert_eq!(
            page(selected).as_deref(),
            Some("https://installed.example:444/prefix%20one/sub/configure")
        );
        assert_eq!(
            page("http://127.0.0.1:8888/nested/").as_deref(),
            Some("http://127.0.0.1:8888/nested/configure")
        );
        for bad in [
            "file:///tmp/manifest.json",
            "app:other",
            "https://name:password@installed.test/manifest.json",
            "https://installed.test/\\other",
            "https://installed.test/\nnext",
        ] {
            assert_eq!(page(bad), None);
        }
    }
    #[test]
    fn configuration_requires_current_capability_and_owned_installed_profile() {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let d = Data::new(db.clone(), 1, 1).unwrap();
        let inherited = Data::new(db.clone(), 2, 1).unwrap();
        let other = Data::new(db, 2, 2).unwrap();
        let url = "https://provider.test/manifest.json?session=discard";
        let mut row = ManagedAddon::pending(url, true);
        row.manifest=Some(nuvio_addons::parse_manifest(url,r#"{"id":"fixture.config","name":"Fixture","version":"1","behaviorHints":{"configurationRequired":true}}"#).unwrap());
        d.addons().replace_all(&[row.clone()]).unwrap();
        assert_eq!(
            d.addon_configuration(url).unwrap(),
            "https://provider.test/configure"
        );
        assert!(inherited.addon_configuration(url).is_err());
        assert!(other.addon_configuration(url).is_err());
        row.manifest
            .as_mut()
            .unwrap()
            .behavior_hints
            .configuration_required = false;
        d.addons().replace_all(&[row]).unwrap();
        assert!(d.addon_configuration(url).is_err());
        d.addons().replace_all(&[]).unwrap();
        assert!(d.addon_configuration(url).is_err());
    }
}
