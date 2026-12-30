//! Round trips of the profile settings blob against upstream (cloud sync audit CS-01, CS-06, CS-09,
//! CS-11, review findings RCS-03, and the PLH-05 keys).
//!
//! `upstream_desktop_blob.json` is generated from upstream `9419c682c`: every key that each
//! desktop `exportToSyncPayload` (`ThemeSettingsStorage`, `PlayerSettingsStorage`,
//! `StreamBadgeSettingsStorage`, `DebridSettingsStorage`, `TmdbSettingsStorage`,
//! `MdbListSettingsStorage`, `TraktCommentsStorage` `.desktop.kt`) writes, with its
//! `encodeSync*` type, minus `profileCredentialKeys`, plus the `*_payload` strings, the
//! `trakt_settings_payload` of `TraktSettingsRepository.persist` and `notifications_settings`, and
//! `mdblist_rating_order` (UPS-19), `debrid_format_server_results` (UPS-23) and
//! `remember_brightness` (UPS-27) as `7ecfd69ec` writes them:
//! the blob an upstream desktop client pushes when every setting is stored.

use super::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;

#[derive(Default)]
struct Memory(RefCell<HashMap<String, String>>);

impl SettingsStore for Memory {
    fn get(&self, key: &str) -> Option<String> {
        self.0.borrow().get(key).cloned()
    }
    fn set(&self, key: &str, value: Option<&str>) {
        match value {
            Some(value) => self.0.borrow_mut().insert(key.into(), value.into()),
            None => self.0.borrow_mut().remove(key),
        };
    }
}

fn upstream_blob() -> Value {
    serde_json::from_str(include_str!("upstream_desktop_blob.json")).unwrap()
}

/// Round trip: a blob an upstream desktop client wrote, pulled by the port and pushed back
/// unchanged by a port save (owned keys re-encoded from local storage, the rest from the base):
/// no key dropped, renamed or retyped, no value changed, and a second pull changes nothing.
#[test]
fn upstream_desktop_blob_survives_a_pull_and_a_push() {
    let remote = upstream_blob();
    let store = Memory::default();
    assert!(apply_blob(&store, &remote));
    let pushed = export_blob(&store, Some(&remote));
    assert_eq!(pushed, remote);
    assert!(!apply_blob(&store, &remote));
    // CS-01: the selection is stored as the port's CSV and goes back as the sorted set.
    assert_eq!(
        store.get("auto_skip_segment_types").as_deref(),
        Some("intro,movie-credits")
    );
    // CS-06: the tracking payload and the comments flag are applied as upstream stores them.
    assert_eq!(
        store.get("trakt_settings").as_deref(),
        remote["features"]["trakt_settings_payload"].as_str()
    );
    assert!(store.get("trakt_comments_enabled").is_some());
}

/// Data written by the port is readable by upstream: a device that never pulled (no base) pushes
/// every value it stores with the type tag upstream decodes for that key, and no credential.
#[test]
fn port_push_uses_the_upstream_type_of_every_key() {
    let remote = upstream_blob();
    let store = Memory::default();
    apply_blob(&store, &remote);
    let pushed = export_blob(&store, None);
    let sections = remote["features"].as_object().unwrap();
    let mut checked = 0;
    for (name, section) in sections {
        let Some(section) = section.as_object() else {
            // Payloads this port owns (`collection_mobile_settings_payload` since RCOL-05) go
            // back as they were applied.
            if OWNED_PAYLOADS.iter().any(|(feature, _)| feature == name) {
                assert_eq!(pushed["features"][name], remote["features"][name], "{name}");
            }
            continue;
        };
        for (key, value) in &pushed["features"][name].as_object().unwrap().clone() {
            if name == "notifications_settings" {
                continue;
            }
            let upstream = section
                .get(key)
                .unwrap_or_else(|| panic!("{name}.{key} is not an upstream export key"));
            assert_eq!(value["type"], upstream["type"], "{name}.{key}");
            assert_eq!(value, upstream, "{name}.{key}");
            checked += 1;
        }
    }
    // Owned and preserved keys only: the base-only upstream keys are not on this device.
    assert!(checked > 60, "only {checked} keys checked");
    for (section, keys) in CREDENTIALS {
        for key in *keys {
            assert!(pushed["features"][section].get(*key).is_none(), "{section}.{key}");
        }
    }
}

/// `replaceFromSyncPayload` removes every `syncKeys` entry first: owned keys missing from the
/// pulled blob are cleared locally, and the next push does not bring them back.
#[test]
fn owned_keys_missing_from_a_pull_are_cleared() {
    let store = Memory::default();
    apply_blob(&store, &upstream_blob());
    let mut emptied = upstream_blob();
    emptied["features"]["player_settings"] = json!({});
    emptied["features"]["trakt_comments_settings"] = json!({});
    emptied["features"]["trakt_settings_payload"] = json!("");
    assert!(apply_blob(&store, &emptied));
    for owned in OWNED.iter().chain(PRESERVED) {
        if owned.section == "player_settings" || owned.section == "trakt_comments_settings" {
            assert!(store.get(owned.local).is_none(), "{}", owned.key);
        }
    }
    assert!(store.get("trakt_settings").is_none());
    let pushed = export_blob(&store, Some(&emptied));
    assert_eq!(pushed, emptied);
}

/// Review finding RCS-03 (CS-11): `booleanOrNull` is `toBooleanStrictOrNull`, which kotlinx-serialization-json
/// 1.10.0 (upstream `libs.versions.toml`) implements with `equals("true", ignoreCase = true)`
/// (`StringOpsKt`, checked with `javap`), so `"TRUE"` / `"False"` are booleans upstream.
#[test]
fn boolean_decode_ignores_case_like_kotlinx() {
    let boolean = |value: Value| json!({"type": "boolean", "value": value});
    assert_eq!(
        decode(SyncType::Boolean, Some(&boolean(json!("TRUE")))).as_deref(),
        Some("true")
    );
    assert_eq!(
        decode(SyncType::Boolean, Some(&boolean(json!("False")))).as_deref(),
        Some("false")
    );
}

/// Review finding RCS-03 (CS-11): `intOrNull` parses the content with kotlinx's numeric lexer
/// (`parseLongImpl` -> `consumeNumericLiteralFully`): an exponent is accepted (`1e3` is 1000)
/// and a leading `+` is "Unexpected symbol '+' in numeric literal".
#[test]
fn int_decode_uses_the_kotlinx_number_lexer() {
    let int = |value: Value| json!({"type": "int", "value": value});
    assert_eq!(
        decode(SyncType::Int, Some(&int(json!("1e3")))).as_deref(),
        Some("1000")
    );
    assert_eq!(decode(SyncType::Int, Some(&int(json!("+5")))), None);
    for (content, expected) in [
        ("-12", Some("-12")),
        (" 42 ", Some("42")),
        ("\"7\"", Some("7")),
        ("2E2", Some("200")),
        ("25e-1", None),
        ("1.5e1", None),
        ("1e10", None),
        ("e3", None),
        ("-", None),
        ("12,", None),
        ("2147483647", Some("2147483647")),
        ("-2147483648", Some("-2147483648")),
        ("2147483648", None),
    ] {
        assert_eq!(
            decode(SyncType::Int, Some(&int(json!(content)))).as_deref(),
            expected,
            "{content}"
        );
    }
}
