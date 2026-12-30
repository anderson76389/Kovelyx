//! `normalizePartyCode` / `isValidPartyCode` / `formatPartyCode` / `partyInviteLink`.

pub const PARTY_CODE_LENGTH: usize = 6;

/// `normalizePartyCode` (`PartyRepository.kt:706-707`), shared with `AppUrlBridge`.
pub fn normalize_party_code(input: &str) -> String {
    nuvio_core::deep_link::normalize_party_code(input)
}

pub fn is_valid_party_code(input: &str) -> bool {
    normalize_party_code(input).chars().count() == PARTY_CODE_LENGTH
}

/// `formatPartyCode`: `ABC 234` for a valid six-character code.
pub fn format_party_code(code: &str) -> String {
    let normalized = normalize_party_code(code);
    if normalized.chars().count() == PARTY_CODE_LENGTH {
        let first: String = normalized.chars().take(3).collect();
        let second: String = normalized.chars().skip(3).collect();
        format!("{first} {second}")
    } else {
        normalized
    }
}

/// `partyInviteLink` (`PartyRepository.kt:714-715`): custom servers use the app scheme.
pub fn party_invite_link(code: &str, custom_server: bool) -> String {
    if custom_server {
        format!("nuvio://party/{code}")
    } else {
        format!("https://nuvio.tv/party/{code}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_link_uses_app_scheme_for_custom_servers_only() {
        assert_eq!(party_invite_link("ABC234", true), "nuvio://party/ABC234");
        assert_eq!(
            party_invite_link("ABC234", false),
            "https://nuvio.tv/party/ABC234"
        );
    }
}
