//! Debrid providers (Torbox, Premiumize, Real-Debrid), settings, device auth, direct link resolving, and cloud library.

pub mod api;
pub mod availability;
pub mod direct_resolver;
pub mod file_selectors;
pub mod models;
pub mod preparer;
pub mod presentation;
pub mod provider_apis;
pub mod settings;
pub mod template;

pub use models::{
    ALL_DEBRID_PROVIDERS, DebridAuthMethod, DebridProviderCapability, DebridProviderInfo, PREMIUMIZE_ID,
    REALDEBRID_ID, TORBOX_ID,
};
pub use settings::{
    DebridSettings, DebridSettingsRepository, DebridSettingsStore, DebridStreamPreferences, provider_by_id,
    visible_providers,
};
