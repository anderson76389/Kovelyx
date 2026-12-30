//! `appUserAgent` (`AppUserAgent.kt`, upstream PR #1517): how the app names itself on HTTP
//! requests that carry no User-Agent of their own. Upstream's desktop name is `NuvioDesktop`
//! (`AppVersionPolicy.userAgentAppName`); the version is this port's own, which is what it
//! shows as its display version.

/// `NuvioDesktop/<version>`.
pub fn app_user_agent() -> String {
    let version = env!("CARGO_PKG_VERSION");
    format!(
        "NuvioDesktop/{}",
        if version.trim().is_empty() { "dev" } else { version }
    )
}

/// The default User-Agent of a plugin's `fetch` (`FetchBridge.kt`).
pub fn plugin_fetch_user_agent() -> String {
    format!(
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 {}",
        app_user_agent()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_names_itself_as_the_desktop_app() {
        assert_eq!(
            app_user_agent(),
            format!("NuvioDesktop/{}", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(
            plugin_fetch_user_agent(),
            format!(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 NuvioDesktop/{}",
                env!("CARGO_PKG_VERSION")
            )
        );
    }
}
