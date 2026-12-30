//! `UsenetPreparationException.kt` and the playback failure types of `UsenetPlatform.kt`.

/// `UsenetPreparationException.Scope`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreparationScope {
    Source,
    Provider,
    Engine,
}

/// `UsenetPreparationException`: control-plane failures only; media errors still use the
/// player's recovery ladder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsenetPreparationError {
    pub message: String,
    pub scope: PreparationScope,
    /// The engine's `X-Usenet-Failure` kind, such as "missing-article", when it sent one.
    pub failure: Option<String>,
    /// The engine's `X-Usenet-Providers` report: what each provider did for an open that failed.
    pub providers: Option<String>,
}

impl UsenetPreparationError {
    pub fn new(message: impl Into<String>, scope: PreparationScope) -> Self {
        Self {
            message: message.into(),
            scope,
            failure: None,
            providers: None,
        }
    }
}

impl std::fmt::Display for UsenetPreparationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for UsenetPreparationError {}

/// `UsenetFailureScope`: what a failed open says about the next attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum UsenetFailureScope {
    /// This release; other releases may play.
    Source,
    /// The release's provider accounts; releases read from other providers may play.
    Provider,
    /// The engine itself; no other release can play now.
    Engine,
}

impl From<PreparationScope> for UsenetFailureScope {
    fn from(scope: PreparationScope) -> Self {
        match scope {
            PreparationScope::Source => Self::Source,
            PreparationScope::Provider => Self::Provider,
            PreparationScope::Engine => Self::Engine,
        }
    }
}

/// `UsenetPlaybackException`: why preparing a Usenet stream failed, as the engine and the app
/// classify it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsenetPlaybackError {
    pub message: String,
    /// The engine's failure kind, such as "missing-article", when it sent one.
    pub failure: Option<String>,
    pub scope: UsenetFailureScope,
}

impl std::fmt::Display for UsenetPlaybackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for UsenetPlaybackError {}

impl From<UsenetPreparationError> for UsenetPlaybackError {
    fn from(error: UsenetPreparationError) -> Self {
        Self {
            message: error.message,
            failure: error.failure,
            scope: error.scope.into(),
        }
    }
}
