//! The supporter membership of the account (`membership.rs`, `SupportersContributorsPage.svelte`):
//! what it includes, which is remembered between starts, and who supports the app.
use super::{Data, Result, err};
use nuvio_net::{HttpClient, NetConfig};
use nuvio_storage::Database;
use nuvio_sync::{
    Accounts,
    membership::{MemberAccess, MembershipOverview},
};
use serde_json::Value;
use std::time::{Duration, Instant};

/// It goes with everything else of the account when the user signs out.
const ACCESS: &str = "membership.access";
const RETRIES: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];
/// `SUPPORTERS_WALL_URL`.
const WALL: &str = "https://nuvio.tv/api/supporters/wall";

/// What the membership included when the account was last asked.
pub(super) fn known(db: &Database) -> MemberAccess {
    let saved = db.get_setting(ACCESS).ok().flatten();
    let known = saved.and_then(|saved| serde_json::from_str(&saved).ok());
    known.unwrap_or_default()
}

pub(super) const VERIFIED_FOR: Duration = Duration::from_secs(15 * 60);

/// Share verification between the picker and the open profile. A saved answer is for
/// display only. Only a successful check in this session can skip another request.
pub(super) async fn verify(accounts: &Accounts, again: bool) -> Option<MemberAccess> {
    static LAST: tokio::sync::Mutex<Option<(String, Instant, MemberAccess)>> =
        tokio::sync::Mutex::const_new(None);
    let user = accounts.current_user().await.filter(|user| !user.is_anonymous)?;
    let db = accounts
        .with_account_data(&user, Database::session_handle)
        .await
        .ok()?;
    let session = super::account_cache_id(&db).ok()?;
    let mut last = LAST.lock().await;
    if !again
        && let Some((id, at, access)) = last.as_ref()
        && id == &session
        && at.elapsed() < VERIFIED_FOR
    {
        return Some(access.clone());
    }
    let mut waits = RETRIES.iter();
    loop {
        if let Ok(access) = accounts.as_user(&user, accounts.get_member_access()).await {
            if remember(&db, &access) {
                *last = Some((session, Instant::now(), access.clone()));
            } else {
                *last = None;
            }
            return Some(access);
        }
        tokio::time::sleep(*waits.next()?).await;
    }
}

pub(super) fn remember(db: &Database, access: &MemberAccess) -> bool {
    if *access == known(db) {
        return true;
    }
    serde_json::to_string(access).is_ok_and(|saved| db.set_setting(ACCESS, &saved).is_ok())
}

impl Data {
    pub(crate) fn member_access(&self) -> MemberAccess {
        known(&self.db)
    }
    pub(crate) async fn verify_membership(&self, accounts: &Accounts, again: bool) -> bool {
        let old = self.member_access();
        verify(accounts, again).await.is_some_and(|access| access != old)
    }
    /// What the page says about the membership. A guest has none, and nobody is asked.
    pub(crate) async fn membership_overview(&self, accounts: &Accounts) -> Result<MembershipOverview> {
        let user = accounts.current_user().await;
        let Some(user) = user.filter(|user| !user.is_anonymous) else {
            return Ok(MembershipOverview::default());
        };
        accounts
            .as_user(&user, accounts.get_membership_overview())
            .await
            .map_err(err)
    }
}

/// `CommunitySupporter`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Supporter {
    pub(crate) name: String,
    pub(crate) picture: Option<String>,
    /// `SUPPORTER_PLUS` reads as "Supporter Plus".
    pub(crate) level: String,
    /// The day it began, as the wall writes it.
    pub(crate) since: Option<String>,
}
/// The people on the supporters wall. The error is the name of a text.
pub(crate) async fn supporters() -> std::result::Result<Vec<Supporter>, &'static str> {
    supporters_at(WALL).await
}
async fn supporters_at(address: &str) -> std::result::Result<Vec<Supporter>, &'static str> {
    const FAILED: &str = "community_error_supporters_request_failed";
    let http = HttpClient::new(NetConfig::default()).map_err(|_| FAILED)?;
    let wall = http.get_text(address, &[], true).await.map_err(|_| FAILED)?;
    Ok(on_the_wall(&serde_json::from_str(&wall).map_err(|_| FAILED)?))
}
fn on_the_wall(wall: &Value) -> Vec<Supporter> {
    let members = wall.pointer("/top/members").and_then(Value::as_array);
    let one = |member: &Value| {
        let text = |field: &str| {
            let text = member.get(field).and_then(Value::as_str).map(str::trim);
            text.filter(|text| !text.is_empty()).map(str::to_owned)
        };
        Some(Supporter {
            name: text("displayName")?,
            picture: text("avatarUrl"),
            level: level(&text("membershipLevel").unwrap_or_else(|| "SUPPORTER".into())),
            since: text("supporterSince"),
        })
    };
    members.into_iter().flatten().filter_map(one).collect()
}
/// `formatMembershipLevel`.
fn level(raw: &str) -> String {
    let words = raw.split('_').filter(|word| !word.trim().is_empty()).map(|word| {
        let word = word.to_lowercase();
        let mut letters = word.chars();
        let first = letters
            .next()
            .map(|first| first.to_uppercase().collect::<String>());
        first.unwrap_or_default() + letters.as_str()
    });
    words.collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_sync::membership::{CosmeticEntitlement, MemberTier};
    use serde_json::json;

    #[test]
    fn what_was_known_is_kept_until_the_account_is_left() {
        let db = Database::open_in_memory().unwrap();
        assert_eq!(known(&db), MemberAccess::none());
        let access = MemberAccess {
            tier: Some(MemberTier::Supporter),
            entitlements: vec![CosmeticEntitlement::GoldTheme],
        };
        let saved = serde_json::to_string(&access).unwrap();
        db.set_setting(ACCESS, &saved).unwrap();
        assert_eq!(known(&db), access);
        db.set_setting(ACCESS, "{").unwrap();
        assert_eq!(known(&db), MemberAccess::none());
        db.set_setting(ACCESS, &saved).unwrap();
        db.replace_session("{}", true).unwrap();
        assert_eq!(known(&db), MemberAccess::none());
    }

    #[test]
    fn the_wall_shows_who_has_a_name() {
        let wall = json!({"top": {"members": [
            {"displayName": " Ana ", "membershipLevel": "SUPPORTER_PLUS", "supporterSince": "2026-02-03"},
            {"displayName": "", "membershipLevel": "SUPPORTER"},
            {"displayName": "Rui", "avatarUrl": "https://pictures.invalid/r.png"}
        ]}});
        let people = on_the_wall(&wall);
        assert_eq!(people.len(), 2);
        assert_eq!(
            (people[0].name.as_str(), people[0].level.as_str()),
            ("Ana", "Supporter Plus")
        );
        assert_eq!((people[1].level.as_str(), &people[1].since), ("Supporter", &None));
        assert!(on_the_wall(&json!([])).is_empty());
    }

    #[tokio::test]
    async fn nobody_is_asked_about_a_guest() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let folder = std::env::temp_dir().join(format!("nuvio-gpui-guest-{}", uuid::Uuid::new_v4()));
        let keys = nuvio_storage::secrets::SecretProtection::required(Some(std::sync::Arc::new(
            nuvio_storage::secrets::AesGcmCipher::new(&[0x35; 32]),
        )));
        let accounts = Accounts::open_with_protection(&folder, &address, "fixture", keys).unwrap();
        assert!(accounts.sign_in_anonymously().await.unwrap().is_anonymous);
        let db = std::sync::Arc::new(Database::open_in_memory().unwrap());
        let data = Data::new(db, 1, 1).unwrap();
        assert!(!data.verify_membership(&accounts, true).await);
        let overview = data.membership_overview(&accounts).await.unwrap();
        assert_eq!(overview, MembershipOverview::default());
        let asked = listener.accept().unwrap_err();
        assert_eq!(asked.kind(), std::io::ErrorKind::WouldBlock);
        drop(accounts);
        let _ = std::fs::remove_dir_all(folder);
    }
}
