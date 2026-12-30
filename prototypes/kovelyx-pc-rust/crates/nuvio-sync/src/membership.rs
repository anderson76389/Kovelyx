//! Supporter membership access, overview, profile background catalog, and theme gating.
//!
//! Ported 1:1 from `NuvioDesktop` (`upstream/Dev` @ `3bc13a527`):
//! - `features/membership/MemberAccess.kt`
//! - `features/membership/MemberAccessRemoteDataSource.kt`
//! - `features/membership/MembershipOverview.kt`
//! - `features/membership/MembershipOverviewRemoteDataSource.kt`
//! - `features/membership/ProfileBackgroundRepository.kt`
//! - `features/membership/ThemeAccess.kt`

use crate::{Accounts, AuthError};
use nuvio_core::theme::{AppTheme, CustomThemeColors};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// `MemberTier` (`MemberAccess.kt`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MemberTier {
    Supporter,
    SupporterPlus,
}

impl MemberTier {
    pub fn from_wire(value: &str) -> Option<Self> {
        match value.trim() {
            "SUPPORTER" => Some(Self::Supporter),
            "SUPPORTER_PLUS" => Some(Self::SupporterPlus),
            _ => None,
        }
    }

    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Supporter => "SUPPORTER",
            Self::SupporterPlus => "SUPPORTER_PLUS",
        }
    }
}

/// `CosmeticEntitlement` (`MemberAccess.kt`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CosmeticEntitlement {
    GoldTheme,
    JadeTheme,
    RoseGoldTheme,
    ArcticBlueTheme,
    GraphiteTheme,
    ProfileBackgrounds,
    ProfileAvatars,
}

impl CosmeticEntitlement {
    pub fn from_wire(value: &str) -> Option<Self> {
        match value.trim() {
            "GOLD_THEME" => Some(Self::GoldTheme),
            "JADE_THEME" => Some(Self::JadeTheme),
            "ROSE_GOLD_THEME" => Some(Self::RoseGoldTheme),
            "ARCTIC_BLUE_THEME" => Some(Self::ArcticBlueTheme),
            "GRAPHITE_THEME" => Some(Self::GraphiteTheme),
            "PROFILE_BACKGROUNDS" => Some(Self::ProfileBackgrounds),
            "PROFILE_AVATARS" => Some(Self::ProfileAvatars),
            _ => None,
        }
    }
}

/// `MemberAccess` (`MemberAccess.kt`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberAccess {
    #[serde(default)]
    pub tier: Option<MemberTier>,
    #[serde(default)]
    pub entitlements: Vec<CosmeticEntitlement>,
}

impl MemberAccess {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn includes(&self, entitlement: CosmeticEntitlement) -> bool {
        self.entitlements.contains(&entitlement)
    }
}

/// `MembershipOverview` (`MembershipOverview.kt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MembershipOverview {
    pub status: String,
    pub tier: Option<MemberTier>,
    pub verified_at: Option<String>,
    pub supporter_since: Option<String>,
    pub provider_connected: bool,
    pub has_subscription: bool,
    pub subscription_active: bool,
    pub subscription_status: Option<String>,
    pub billing_provider: Option<String>,
    pub membership_level: Option<MemberTier>,
    pub current_period_end: Option<String>,
    pub cancels_at_period_end: bool,
    pub has_active_grant: bool,
    pub grant_is_lifetime: bool,
    pub grant_expires_at: Option<String>,
    pub grant_kind: Option<String>,
    pub grant_tier: Option<MemberTier>,
    pub grant_source: Option<String>,
    pub has_lifetime_grant: bool,
    pub lifetime_grant_tier: Option<MemberTier>,
    pub active: bool,
}

impl Default for MembershipOverview {
    fn default() -> Self {
        Self {
            status: "inactive".to_string(),
            tier: None,
            verified_at: None,
            supporter_since: None,
            provider_connected: false,
            has_subscription: false,
            subscription_active: false,
            subscription_status: None,
            billing_provider: None,
            membership_level: None,
            current_period_end: None,
            cancels_at_period_end: false,
            has_active_grant: false,
            grant_is_lifetime: false,
            grant_expires_at: None,
            grant_kind: None,
            grant_tier: None,
            grant_source: None,
            has_lifetime_grant: false,
            lifetime_grant_tier: None,
            active: false,
        }
    }
}

/// `SupabaseProfileBackgroundCatalogItem` (`ProfileBackgroundRepository.kt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileBackgroundItem {
    pub id: String,
    pub display_name: String,
    pub storage_path: String,
    pub portrait_storage_path: Option<String>,
    pub asset_version: i32,
}

/// `MemberAvatarCatalogItem` (`AvatarRepository.kt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberAvatarCatalogItem {
    pub id: String,
    pub display_name: String,
    pub storage_path: String,
    pub category: String,
    #[serde(default)]
    pub sort_order: i32,
    #[serde(default)]
    pub bg_color: Option<String>,
    pub asset_version: i32,
}

#[derive(Debug, Deserialize)]
struct MemberAvatarCatalogResponse {
    id: String,
    display_name: String,
    storage_path: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    sort_order: i32,
    #[serde(default)]
    bg_color: Option<String>,
    asset_version: i32,
}

/// Supporter themes paired with their required `CosmeticEntitlement` (`ThemeAccess.kt`).
const SUPPORTER_THEMES: [(AppTheme, CosmeticEntitlement); 5] = [
    (AppTheme::Gold, CosmeticEntitlement::GoldTheme),
    (AppTheme::Jade, CosmeticEntitlement::JadeTheme),
    (AppTheme::RoseGold, CosmeticEntitlement::RoseGoldTheme),
    (AppTheme::ArcticBlue, CosmeticEntitlement::ArcticBlueTheme),
    (AppTheme::Graphite, CosmeticEntitlement::GraphiteTheme),
];

/// Standard themes in upstream display order: `WHITE` followed by the remaining non-supporter,
/// non-custom themes (`ThemeAccess.kt`).
const STANDARD_THEMES: [AppTheme; 7] = [
    AppTheme::White,
    AppTheme::Crimson,
    AppTheme::Ocean,
    AppTheme::Violet,
    AppTheme::Emerald,
    AppTheme::Amber,
    AppTheme::Rose,
];

/// `availableAppThemes` (`ThemeAccess.kt`): entitled supporter themes, `Custom`, then standard themes.
pub fn available_app_themes(access: &MemberAccess) -> Vec<AppTheme> {
    let mut out = Vec::with_capacity(AppTheme::MENU_ORDER.len());
    for (theme, entitlement) in SUPPORTER_THEMES {
        if access.includes(entitlement) {
            out.push(theme);
        }
    }
    out.push(AppTheme::Custom);
    out.extend_from_slice(&STANDARD_THEMES);
    out
}

/// `resolveAppTheme` (`ThemeAccess.kt`).
pub fn resolve_app_theme(selected: Option<AppTheme>, access: &MemberAccess) -> AppTheme {
    let Some(theme) = selected else {
        return SUPPORTER_THEMES
            .iter()
            .find(|(_, entitlement)| access.includes(*entitlement))
            .map(|(theme, _)| *theme)
            .unwrap_or(AppTheme::White);
    };
    if available_app_themes(access).contains(&theme) {
        theme
    } else {
        AppTheme::White
    }
}

/// `resolveCustomThemeColors` (`ThemeAccess.kt`): non-members get a solid colour from `second`.
pub fn resolve_custom_theme_colors(
    colors: CustomThemeColors,
    member_tier: Option<MemberTier>,
) -> CustomThemeColors {
    if member_tier.is_none() {
        CustomThemeColors::solid(colors.second)
    } else {
        colors
    }
}

// ---------------------------------------------------------------------------
// Wire DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct MemberAccessResponse {
    tier: Option<String>,
    #[serde(default)]
    entitlements: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct MembershipOverviewResponse {
    status: Option<String>,
    tier: Option<String>,
    verified_at: Option<String>,
    supporter_since: Option<String>,
    provider_connected: Option<bool>,
    has_subscription: Option<bool>,
    subscription_access_active: Option<bool>,
    subscription_status: Option<String>,
    provider: Option<String>,
    membership_level: Option<String>,
    current_period_end: Option<String>,
    cancels_at_period_end: Option<bool>,
    has_active_grant: Option<bool>,
    grant_is_lifetime: Option<bool>,
    grant_expires_at: Option<String>,
    grant_kind: Option<String>,
    grant_tier: Option<String>,
    grant_source: Option<String>,
    has_lifetime_grant: Option<bool>,
    lifetime_grant_tier: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProfileBackgroundResponse {
    id: String,
    display_name: String,
    storage_path: String,
    portrait_storage_path: Option<String>,
    asset_version: i32,
}

fn parse_member_access_rows(rows: Vec<MemberAccessResponse>) -> MemberAccess {
    let Some(remote) = rows.into_iter().next() else {
        return MemberAccess::none();
    };
    let Some(tier) = remote.tier.as_deref().and_then(MemberTier::from_wire) else {
        return MemberAccess::none();
    };
    let mut entitlements = Vec::new();
    for raw in remote.entitlements {
        if let Some(ent) = CosmeticEntitlement::from_wire(&raw)
            && !entitlements.contains(&ent)
        {
            entitlements.push(ent);
        }
    }
    MemberAccess {
        tier: Some(tier),
        entitlements,
    }
}

fn parse_membership_overview_rows(rows: Vec<MembershipOverviewResponse>) -> MembershipOverview {
    let Some(r) = rows.into_iter().next() else {
        return MembershipOverview::default();
    };
    let has_active_grant = r.has_active_grant == Some(true);
    let subscription_active = r.subscription_access_active == Some(true);
    let has_lifetime_grant = has_active_grant && r.has_lifetime_grant == Some(true);
    let status = r.status.unwrap_or_else(|| "inactive".to_string());
    let tier = r.tier.as_deref().and_then(MemberTier::from_wire);
    let active = status == "active" && tier.is_some();

    MembershipOverview {
        status,
        tier,
        verified_at: r.verified_at,
        supporter_since: r.supporter_since,
        provider_connected: r.provider_connected == Some(true),
        has_subscription: r.has_subscription == Some(true),
        subscription_active,
        subscription_status: r.subscription_status,
        billing_provider: r.provider,
        membership_level: r.membership_level.as_deref().and_then(MemberTier::from_wire),
        current_period_end: r.current_period_end,
        cancels_at_period_end: subscription_active && r.cancels_at_period_end == Some(true),
        has_active_grant,
        grant_is_lifetime: has_active_grant && r.grant_is_lifetime == Some(true),
        grant_expires_at: if has_active_grant {
            r.grant_expires_at
        } else {
            None
        },
        grant_kind: if has_active_grant { r.grant_kind } else { None },
        grant_tier: if has_active_grant {
            r.grant_tier.as_deref().and_then(MemberTier::from_wire)
        } else {
            None
        },
        grant_source: if has_active_grant { r.grant_source } else { None },
        has_lifetime_grant,
        lifetime_grant_tier: if has_lifetime_grant {
            r.lifetime_grant_tier.as_deref().and_then(MemberTier::from_wire)
        } else {
            None
        },
        active,
    }
}

impl Accounts {
    /// `MemberAccessRemoteDataSource.getMemberAccess` (`rpc("get_my_member_access")`).
    pub async fn get_member_access(&self) -> Result<MemberAccess, AuthError> {
        let value = self.rpc("get_my_member_access", json!({})).await?;
        let rows: Vec<MemberAccessResponse> =
            serde_json::from_value(value).map_err(|_| AuthError::InvalidResponse)?;
        Ok(parse_member_access_rows(rows))
    }

    /// `MembershipOverviewRemoteDataSource.getMembershipOverview` (`rpc("get_my_membership_overview")`).
    pub async fn get_membership_overview(&self) -> Result<MembershipOverview, AuthError> {
        let value = self.rpc("get_my_membership_overview", json!({})).await?;
        let rows: Vec<MembershipOverviewResponse> =
            serde_json::from_value(value).map_err(|_| AuthError::InvalidResponse)?;
        Ok(parse_membership_overview_rows(rows))
    }

    /// Read both membership records pinned to a registered identity, without changing access.
    /// The caller verifies the selected profile before showing any result.
    pub async fn membership_snapshot_for(
        &self,
        user: &str,
    ) -> Result<(MemberAccess, MembershipOverview), AuthError> {
        let request = |rpc: &'static str| async move {
            self.authorized_for_bounded(
                Some(user),
                reqwest::Method::POST,
                rpc,
                Some(json!({})),
                Some(128 * 1024),
            )
            .await
        };
        let access = request("rpc/get_my_member_access").await?;
        let overview = request("rpc/get_my_membership_overview").await?;
        let access = serde_json::from_value(access).map_err(|_| AuthError::InvalidResponse)?;
        let overview = serde_json::from_value(overview).map_err(|_| AuthError::InvalidResponse)?;
        Ok((
            parse_member_access_rows(access),
            parse_membership_overview_rows(overview),
        ))
    }

    /// `ProfileBackgroundRepository.ensureLoaded` (`rpc("get_member_profile_background_catalog")`).
    pub async fn get_profile_background_catalog(&self) -> Result<Vec<ProfileBackgroundItem>, AuthError> {
        let value = self
            .rpc("get_member_profile_background_catalog", json!({}))
            .await?;
        let rows: Vec<ProfileBackgroundResponse> =
            serde_json::from_value(value).map_err(|_| AuthError::InvalidResponse)?;
        Ok(rows
            .into_iter()
            .map(|row| ProfileBackgroundItem {
                id: row.id,
                display_name: row.display_name,
                storage_path: row.storage_path,
                portrait_storage_path: row.portrait_storage_path,
                asset_version: row.asset_version,
            })
            .collect())
    }

    /// `AvatarRepository.fetchMemberAvatars` (`rpc("get_member_profile_avatar_catalog")`).
    pub async fn get_member_profile_avatar_catalog(&self) -> Result<Vec<MemberAvatarCatalogItem>, AuthError> {
        let value = self.rpc("get_member_profile_avatar_catalog", json!({})).await?;
        let rows: Vec<MemberAvatarCatalogResponse> =
            serde_json::from_value(value).map_err(|_| AuthError::InvalidResponse)?;
        Ok(rows
            .into_iter()
            .map(|row| MemberAvatarCatalogItem {
                id: row.id,
                display_name: row.display_name,
                storage_path: row.storage_path,
                category: if row.category.is_empty() {
                    "character".into()
                } else {
                    row.category
                },
                sort_order: row.sort_order,
                bg_color: row.bg_color,
                asset_version: row.asset_version,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scoped_membership_reads_only_the_confirmed_registered_account() {
        use std::{
            io::{BufRead, BufReader, Read, Write},
            net::TcpListener,
            time::{Duration, Instant},
        };
        let backend = TcpListener::bind("127.0.0.1:0").unwrap();
        backend.set_nonblocking(true).unwrap();
        let base = format!("http://{}", backend.local_addr().unwrap());
        let reply = std::thread::spawn(move || {
            for (endpoint, body) in [
                (
                    "get_my_member_access",
                    r#"[{"tier":"SUPPORTER","entitlements":["GOLD_THEME","PROFILE_AVATARS"]}]"#,
                ),
                (
                    "get_my_membership_overview",
                    r#"[{"status":"active","tier":"SUPPORTER"}]"#,
                ),
                ("get_my_member_access", r#"[]"#),
                (
                    "get_my_membership_overview",
                    r#"[{"status":"expired","tier":"SUPPORTER"}]"#,
                ),
            ] {
                let started = Instant::now();
                let mut stream = loop {
                    match backend.accept() {
                        Ok((c, _)) => break c,
                        Err(err)
                            if err.kind() == std::io::ErrorKind::WouldBlock
                                && started.elapsed() < Duration::from_secs(8) =>
                        {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(err) => panic!("missing synthetic membership request: {err}"),
                    }
                };
                // On Windows it does not wait either, like the listener it came from.
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert!(line.starts_with(&format!("POST /rest/v1/rpc/{endpoint} ")));
                let mut pinned = false;
                let mut length = 0;
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line.trim().is_empty() {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    pinned |= lower.trim() == "authorization: bearer fixture-member-token";
                    if let Some(value) = lower.strip_prefix("content-length:") {
                        length = value.trim().parse::<usize>().unwrap()
                    }
                }
                assert!(pinned);
                let mut request = vec![0; length];
                reader.read_exact(&mut request).unwrap();
                assert_eq!(request, b"{}");
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        let account = Accounts::new(
            &base,
            "fixture-key",
            nuvio_storage::Database::open_in_memory().unwrap(),
        )
        .unwrap();
        let user = crate::User {
            id: "expected-user".into(),
            email: None,
            is_anonymous: false,
        };
        account.state.lock().await.current = Some((user.clone(), "fixture-member-token".into()));
        assert!(matches!(
            account.membership_snapshot_for("wrong-user").await,
            Err(AuthError::Expired)
        ));
        let (access, overview) = account.membership_snapshot_for(&user.id).await.unwrap();
        assert!(overview.active && access.includes(CosmeticEntitlement::GoldTheme));
        let (access, overview) = account.membership_snapshot_for(&user.id).await.unwrap();
        assert_eq!(access, MemberAccess::none());
        assert_eq!(overview.status, "expired");
        assert!(!overview.active);
        account.state.lock().await.current = Some((
            crate::User {
                is_anonymous: true,
                ..user.clone()
            },
            "guest-token".into(),
        ));
        assert!(matches!(
            account.membership_snapshot_for(&user.id).await,
            Err(AuthError::Expired)
        ));
        reply.join().unwrap();
    }

    #[test]
    fn non_member_gets_custom_and_standard_themes_only() {
        let themes = available_app_themes(&MemberAccess::none());
        assert_eq!(themes[0], AppTheme::Custom);
        assert_eq!(themes[1], AppTheme::White);
        assert!(!themes.contains(&AppTheme::Gold));
        assert!(!themes.contains(&AppTheme::Graphite));
        assert_eq!(
            resolve_app_theme(Some(AppTheme::Gold), &MemberAccess::none()),
            AppTheme::White
        );
        assert_eq!(resolve_app_theme(None, &MemberAccess::none()), AppTheme::White);
    }

    #[test]
    fn supporter_entitlements_unlock_matching_themes_first() {
        let access = MemberAccess {
            tier: Some(MemberTier::SupporterPlus),
            entitlements: vec![
                CosmeticEntitlement::GoldTheme,
                CosmeticEntitlement::ArcticBlueTheme,
            ],
        };
        let themes = available_app_themes(&access);
        assert_eq!(themes[0], AppTheme::Gold);
        assert_eq!(themes[1], AppTheme::ArcticBlue);
        assert_eq!(themes[2], AppTheme::Custom);
        assert_eq!(themes[3], AppTheme::White);
        assert_eq!(resolve_app_theme(None, &access), AppTheme::Gold);
        assert_eq!(
            resolve_app_theme(Some(AppTheme::ArcticBlue), &access),
            AppTheme::ArcticBlue
        );
        assert_eq!(resolve_app_theme(Some(AppTheme::Jade), &access), AppTheme::White);
    }

    #[test]
    fn parses_member_access_and_overview_payloads() {
        let access_rows: Vec<MemberAccessResponse> = serde_json::from_value(json!([{
            "tier": "SUPPORTER_PLUS",
            "entitlements": ["GOLD_THEME", "PROFILE_BACKGROUNDS", "UNKNOWN_FUTURE"]
        }]))
        .unwrap();
        let access = parse_member_access_rows(access_rows);
        assert_eq!(access.tier, Some(MemberTier::SupporterPlus));
        assert!(access.includes(CosmeticEntitlement::GoldTheme));
        assert!(access.includes(CosmeticEntitlement::ProfileBackgrounds));
        assert_eq!(access.entitlements.len(), 2);

        let overview_rows: Vec<MembershipOverviewResponse> = serde_json::from_value(json!([{
            "status": "active",
            "tier": "SUPPORTER",
            "supporter_since": "2025-11-01T00:00:00Z",
            "provider_connected": true,
            "has_subscription": true,
            "subscription_access_active": true,
            "provider": "patreon",
            "membership_level": "SUPPORTER",
            "cancels_at_period_end": false,
            "has_active_grant": false
        }]))
        .unwrap();
        let overview = parse_membership_overview_rows(overview_rows);
        assert!(overview.active);
        assert!(overview.subscription_active);
        assert_eq!(overview.tier, Some(MemberTier::Supporter));
        assert_eq!(overview.billing_provider.as_deref(), Some("patreon"));
    }
}
