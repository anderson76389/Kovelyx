//! The badge packs of the open profile (`StreamBadgeSettingsRepository`): sets of patterns with the
//! image each shows, imported from an address. One of them is active, and the player may use another.
use super::{Data, Result, err, setting_values::Write};
use nuvio_core::{
    badges::{self, STREAM_BADGE_IMPORT_LIMIT, StreamBadgeRules},
    ui_text::{marker, marker_with},
};
use nuvio_net::{HttpClient, NetConfig};

pub(crate) const PACKS: &str = "stream_badge_rules";
/// Where debrid results kept them before.
pub(crate) const OLD_PACKS: &str = "debrid_stream_badge_rules";
pub(crate) const IN_PLAYER: &str = "show_badges_in_player";
/// The address of the player's own pack. Without one it uses the active pack.
pub(crate) const PLAYER_PACK: &str = "player_badge_source";

pub(crate) fn packs(read: impl Fn(&str) -> Option<String>) -> StreamBadgeRules {
    [PACKS, OLD_PACKS]
        .into_iter()
        .find_map(|key| badges::parse_stream_badge_rules(&read(key)?))
        .unwrap_or_default()
}

/// `saveStreamBadgeRules`.
pub(crate) fn stored(packs: &StreamBadgeRules) -> Result<Vec<Write>> {
    let packs = packs.normalized();
    let text = if packs.has_import() {
        serde_json::to_string(&packs).map_err(err)?
    } else {
        String::new()
    };
    Ok(vec![(PACKS, Some(text)), (OLD_PACKS, None)])
}

impl Data {
    pub(super) fn stream_badge_rules(&self) -> StreamBadgeRules {
        packs(|key| self.preference(key).ok().flatten())
    }

    /// The pack the player matches what it plays against, when it shows badges at all.
    pub(crate) fn player_badge_pack(&self) -> Option<StreamBadgeRules> {
        let read = |key| self.preference(key).ok().flatten();
        let shown = read(IN_PLAYER).is_some_and(|on| on.trim().eq_ignore_ascii_case("true"));
        let pack = || {
            self.stream_badge_rules()
                .for_player(&read(PLAYER_PACK).unwrap_or_default())
        };
        shown.then(pack).filter(StreamBadgeRules::has_import)
    }

    /// Downloads the pack at an address, again if it is there already, and makes it the active one.
    pub(crate) async fn import_badge_pack(&self, address: &str) -> Result<()> {
        let address = address.trim();
        if address.is_empty() {
            return Err(marker("settings_stream_badge_enter_url"));
        }
        let lower = address.to_ascii_lowercase();
        if !lower.starts_with("https://") && !lower.starts_with("http://") {
            return Err(marker("settings_stream_badge_url_scheme_invalid"));
        }
        let saved = self.stream_badge_rules().normalized();
        let known = |pack: &badges::StreamBadgeImport| pack.source_url.eq_ignore_ascii_case(address);
        if !saved.imports.iter().any(known) && saved.imports.len() >= STREAM_BADGE_IMPORT_LIMIT {
            let limit = STREAM_BADGE_IMPORT_LIMIT.to_string();
            return Err(marker_with("settings_stream_badge_import_limit", &[&limit]));
        }
        let failed = |message: String| {
            if message.trim().is_empty() {
                marker("settings_stream_badge_import_failed")
            } else {
                message
            }
        };
        let http = HttpClient::new(NetConfig::default()).map_err(err)?;
        let text = http.get_text(address, &[], false).await;
        let text = text.map_err(|error| failed(error.to_string()))?;
        let pack = badges::parse_stream_badge_import(address, &text).map_err(failed)?;
        // They may have changed while it was on its way.
        self.write_settings(&stored(&self.stream_badge_rules().upsert(pack, true))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn data() -> Data {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        Data::new(db, 1, 1).unwrap()
    }
    fn pack(source_url: &str) -> badges::StreamBadgeImport {
        let payload = r#"{"filters":[{"name":"4K","pattern":"2160p","imageURL":"https://img.test/4k.png"}]}"#;
        badges::parse_stream_badge_import(source_url, payload).unwrap()
    }

    #[tokio::test]
    async fn an_address_is_checked_before_it_is_fetched() {
        let data = data();
        for (address, says) in [
            (" ", "settings_stream_badge_enter_url"),
            ("ftp://a.test/b.json", "settings_stream_badge_url_scheme_invalid"),
        ] {
            let error = data.import_badge_pack(address).await.unwrap_err();
            assert_eq!(error, marker(says));
        }
        let mut full = StreamBadgeRules::default();
        for name in ["a", "b", "c"] {
            full = full.upsert(pack(&format!("https://{name}.test/badges.json")), true);
        }
        data.write_settings(&stored(&full).unwrap()).unwrap();
        let error = data.import_badge_pack("https://d.test/badges.json").await;
        let limit = marker_with("settings_stream_badge_import_limit", &["3"]);
        assert_eq!(error.unwrap_err(), limit);
    }

    #[test]
    fn packs_saved_under_the_old_key_move_with_the_next_change() {
        let data = data();
        let old = StreamBadgeRules::default().upsert(pack("https://a.test/badges.json"), true);
        data.set(OLD_PACKS, serde_json::to_string(&old).unwrap());
        assert_eq!(data.stream_badge_rules(), old);
        data.write_settings(&stored(&old.remove_source("https://a.test/badges.json")).unwrap())
            .unwrap();
        assert!(!data.stream_badge_rules().has_import());
        assert_eq!(data.preference(OLD_PACKS).unwrap(), None);
        assert_eq!(data.preference(PACKS).unwrap().as_deref(), Some(""));
    }

    #[test]
    fn the_player_can_use_a_pack_of_its_own() {
        let data = data();
        let both = StreamBadgeRules::default()
            .upsert(pack("https://a.test/badges.json"), true)
            .upsert(pack("https://b.test/badges.json"), true);
        data.write_settings(&stored(&both).unwrap()).unwrap();
        assert!(data.player_badge_pack().is_none(), "not switched on");
        data.set(IN_PLAYER, true);
        let used = |data: &Data| {
            let packs = data.player_badge_pack().unwrap();
            packs.active_import().unwrap().source_url.clone()
        };
        assert_eq!(used(&data), "https://b.test/badges.json");
        data.set(PLAYER_PACK, "https://a.test/badges.json");
        assert_eq!(used(&data), "https://a.test/badges.json");
    }
}
