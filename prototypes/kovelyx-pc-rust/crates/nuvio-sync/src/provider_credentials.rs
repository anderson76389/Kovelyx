//! Port of `ProviderCredentialModels.kt` & `ProviderCredentialSync.kt`
//! (`upstream/Dev` @ `3bc13a527`).
//!
//! Unported providers returned by the server are preserved
//! untouched in the merge/push payload so pushing ported keys (`tmdb`, `mdblist`, `debrid:*`)
//! never clears keys written by other devices.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

pub const PROVIDER_API_KEY_FIELD: &str = "api_key";
pub const PROVIDER_CLIENT_ID_FIELD: &str = "client_id";

pub const PROVIDER_TMDB: &str = "tmdb";
pub const PROVIDER_MDBLIST: &str = "mdblist";
pub const PROVIDER_ANIMESKIP: &str = "animeskip";
pub const PROVIDER_INTRODB: &str = "introdb";
pub const PROVIDER_DEBRID_TORBOX: &str = "debrid:torbox";
pub const PROVIDER_DEBRID_PREMIUMIZE: &str = "debrid:premiumize";
pub const PROVIDER_DEBRID_REALDEBRID: &str = "debrid:realdebrid";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderCredentialRow {
    pub provider: String,
    pub credential_json: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

impl ProviderCredentialRow {
    pub fn api_key(provider: impl Into<String>, value: &str) -> Self {
        let mut credential_json = Map::new();
        credential_json.insert(PROVIDER_API_KEY_FIELD.into(), json!(value.trim()));
        Self {
            provider: provider.into(),
            credential_json,
            updated_at: None,
        }
    }

    /// A row with one `field` (`api_key` or `client_id`).
    pub fn with_field(provider: impl Into<String>, field: &str, value: &str) -> Self {
        let mut credential_json = Map::new();
        credential_json.insert(field.into(), json!(value.trim()));
        Self {
            provider: provider.into(),
            credential_json,
            updated_at: None,
        }
    }

    pub fn field_value(&self, field: &str) -> Option<String> {
        self.credential_json
            .get(field)
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
    }
}

/// Extracts a trimmed credential field for `provider` (case-insensitive) from remote rows.
pub fn remote_credential_value(
    rows: &[ProviderCredentialRow],
    provider: &str,
    field: &str,
) -> Option<String> {
    rows.iter()
        .find(|row| row.provider.eq_ignore_ascii_case(provider))
        .and_then(|row| row.field_value(field))
}

/// A pulled row for a provider without a usable value in its field
/// (`ProviderCredentialSnapshot.mergeRemote` throws "Invalid credential payload/value").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidCredential {
    pub provider: String,
}

/// `ProviderCredentialSnapshot.mergeRemote` for one local credential: the provider's row
/// (case-insensitive; the last row wins, as `associateBy`), its field's primitive content
/// trimmed, or an empty value when the provider has no row. A row whose field is missing, null
/// or not a primitive is an error, and upstream then applies nothing.
pub fn resolve_remote_credential(
    rows: &[ProviderCredentialRow],
    provider: &str,
    field: &str,
) -> Result<String, InvalidCredential> {
    let Some(row) = rows
        .iter()
        .rev()
        .find(|row| row.provider.to_lowercase() == provider.to_lowercase())
    else {
        return Ok(String::new());
    };
    let invalid = || InvalidCredential {
        provider: provider.to_owned(),
    };
    match row.credential_json.get(field) {
        Some(Value::String(text)) => Ok(text.trim().to_owned()),
        Some(Value::Number(number)) => Ok(number.to_string()),
        Some(Value::Bool(flag)) => Ok(flag.to_string()),
        _ => Err(invalid()),
    }
}

/// Builds the `p_credentials` payload for `sync_push_provider_credentials`, preserving all
/// unowned rows from `baseline` and replacing/inserting the owned `updates`.
pub fn merge_credentials_for_push(
    baseline: &[ProviderCredentialRow],
    updates: &[ProviderCredentialRow],
) -> Vec<ProviderCredentialRow> {
    let mut merged: Vec<ProviderCredentialRow> = baseline
        .iter()
        .filter(|row| {
            !updates
                .iter()
                .any(|u| u.provider.eq_ignore_ascii_case(&row.provider))
        })
        .cloned()
        .collect();
    merged.extend(updates.iter().cloned());
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cloud sync audit CS-10: a missing provider is an empty value, a malformed row an error.
    #[test]
    fn remote_credentials_resolve_like_merge_remote() {
        let rows: Vec<ProviderCredentialRow> = serde_json::from_value(json!([
            {"provider": "TMDB", "credential_json": {"api_key": " first "}},
            {"provider": "tmdb", "credential_json": {"api_key": " last "}},
            {"provider": "mdblist", "credential_json": {"other": "x"}},
            {"provider": "introdb", "credential_json": {"api_key": null}},
            {"provider": "animeskip", "credential_json": {"client_id": 42}},
            {"provider": "debrid:torbox", "credential_json": {"api_key": {"nested": true}}}
        ]))
        .unwrap();
        assert_eq!(
            resolve_remote_credential(&rows, PROVIDER_TMDB, PROVIDER_API_KEY_FIELD).unwrap(),
            "last"
        );
        assert_eq!(
            resolve_remote_credential(&rows, PROVIDER_DEBRID_PREMIUMIZE, PROVIDER_API_KEY_FIELD).unwrap(),
            ""
        );
        assert_eq!(
            resolve_remote_credential(&rows, PROVIDER_ANIMESKIP, PROVIDER_CLIENT_ID_FIELD).unwrap(),
            "42"
        );
        for provider in [PROVIDER_MDBLIST, PROVIDER_INTRODB, PROVIDER_DEBRID_TORBOX] {
            assert!(resolve_remote_credential(&rows, provider, PROVIDER_API_KEY_FIELD).is_err());
        }
    }

    #[test]
    fn merges_owned_updates_while_preserving_other_remote_providers() {
        let baseline = vec![
            ProviderCredentialRow::api_key("debrid:rd", "rd-secret"),
            ProviderCredentialRow::api_key(PROVIDER_TMDB, "old-tmdb"),
        ];
        let merged = merge_credentials_for_push(
            &baseline,
            &[ProviderCredentialRow::api_key(PROVIDER_TMDB, "new-tmdb")],
        );
        assert_eq!(merged.len(), 2);
        assert_eq!(
            remote_credential_value(&merged, "debrid:rd", PROVIDER_API_KEY_FIELD).as_deref(),
            Some("rd-secret")
        );
        assert_eq!(
            remote_credential_value(&merged, PROVIDER_TMDB, PROVIDER_API_KEY_FIELD).as_deref(),
            Some("new-tmdb")
        );
    }
}
