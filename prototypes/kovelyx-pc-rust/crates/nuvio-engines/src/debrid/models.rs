//! Debrid provider registry (`DebridProviders`), device authorization, stream resolution and
//! cloud library models. Settings live in [`super::settings`].

use serde::{Deserialize, Serialize};

pub const TORBOX_ID: &str = "torbox";
pub const PREMIUMIZE_ID: &str = "premiumize";
pub const REALDEBRID_ID: &str = "realdebrid";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DebridAuthMethod {
    ApiKey,
    DeviceCode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DebridProviderCapability {
    ClientResolve,
    LocalTorrentCacheCheck,
    LocalTorrentResolve,
    CloudLibrary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DebridProviderInfo {
    pub id: &'static str,
    pub display_name: &'static str,
    pub short_name: &'static str,
    pub visible_in_ui: bool,
    pub auth_method: DebridAuthMethod,
    pub capabilities: &'static [DebridProviderCapability],
}

impl DebridProviderInfo {
    pub fn supports(&self, cap: DebridProviderCapability) -> bool {
        self.capabilities.contains(&cap)
    }
}

pub const ALL_DEBRID_PROVIDERS: &[DebridProviderInfo] = &[
    DebridProviderInfo {
        id: TORBOX_ID,
        display_name: "Torbox",
        short_name: "TB",
        visible_in_ui: true,
        auth_method: DebridAuthMethod::DeviceCode,
        capabilities: &[
            DebridProviderCapability::ClientResolve,
            DebridProviderCapability::LocalTorrentCacheCheck,
            DebridProviderCapability::LocalTorrentResolve,
            DebridProviderCapability::CloudLibrary,
        ],
    },
    DebridProviderInfo {
        id: PREMIUMIZE_ID,
        display_name: "Premiumize",
        short_name: "PM",
        visible_in_ui: true,
        auth_method: DebridAuthMethod::DeviceCode,
        capabilities: &[
            DebridProviderCapability::ClientResolve,
            DebridProviderCapability::LocalTorrentCacheCheck,
            DebridProviderCapability::LocalTorrentResolve,
            DebridProviderCapability::CloudLibrary,
        ],
    },
    DebridProviderInfo {
        id: REALDEBRID_ID,
        display_name: "Real-Debrid",
        short_name: "RD",
        visible_in_ui: false,
        auth_method: DebridAuthMethod::ApiKey,
        capabilities: &[DebridProviderCapability::ClientResolve],
    },
];
