//! Kovelyx: the pictures of the profiles are private. Their address says which one, and the
//! sign-in goes beside it, only to the account server and never into the address or a cache key.
use std::sync::RwLock;

static ACCESS: RwLock<Option<(String, String)>> = RwLock::new(None);

/// The public Trakt identifier that the profile shares for its lists ("Partager mes accès
/// catalogues" in the released app). It reads public lists and gives no access to an account.
static LISTS: RwLock<Option<String>> = RwLock::new(None);

pub fn set_trakt_lists(client_id: &str) {
    let next = Some(client_id.trim()).filter(|id| !id.is_empty());
    *LISTS.write().unwrap_or_else(std::sync::PoisonError::into_inner) = next.map(str::to_owned);
}
pub fn trakt_lists() -> Option<String> {
    LISTS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Where the pictures are, below the account server's address.
pub const PATH: &str = "/v1/profile-media?";

/// The account server and its current session, or nothing once signed out.
pub fn set(access: Option<(&str, &str)>) {
    let next = access.map(|(base, token)| (base.trim_end_matches('/').to_owned(), token.to_owned()));
    *ACCESS.write().unwrap_or_else(std::sync::PoisonError::into_inner) = next;
}

/// The account server, whose pictures may be shown even when it is on this network.
pub fn server() -> Option<String> {
    let access = ACCESS.read().unwrap_or_else(std::sync::PoisonError::into_inner);
    access.as_ref().map(|(base, _)| base.clone())
}

/// The session to send with `url`, if it is a picture of the account server.
pub fn token_for(url: &str) -> Option<String> {
    let access = ACCESS.read().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (base, token) = access.as_ref()?;
    url.trim()
        .strip_prefix(base.as_str())?
        .starts_with(PATH)
        .then(|| token.clone())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_session_only_goes_to_the_pictures_of_the_account_server() {
        super::set(Some(("https://account.invalid/", "secret")));
        let own = "https://account.invalid/v1/profile-media?profileId=a";
        assert_eq!(super::token_for(own).as_deref(), Some("secret"));
        for other in [
            "https://account.invalid/v1/me",
            "https://account.invalid.evil.invalid/v1/profile-media?a",
            "https://elsewhere.invalid/v1/profile-media?a",
        ] {
            assert_eq!(super::token_for(other), None, "{other}");
        }
        super::set(None);
        assert_eq!(super::token_for(own), None);
    }
}
