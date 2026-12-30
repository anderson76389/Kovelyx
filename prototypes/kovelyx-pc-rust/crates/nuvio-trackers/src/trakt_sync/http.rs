//! The requests of the module: `TraktWatchedHttpEngine` and `TraktWriteHttp` with
//! `authorizedHeaders`, as one trait. The shell signs and sends them; the tests record them.

use std::future::Future;

use crate::trakt_progress::TraktRawResponse;

/// Why no answer came back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TraktHttpError {
    /// `authorizedHeaders()` is `null`: nothing was sent.
    NotConnected,
    /// The request failed before an answer.
    Transport(String),
}

impl std::fmt::Display for TraktHttpError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotConnected => formatter.write_str("Trakt is not connected"),
            Self::Transport(message) => formatter.write_str(message),
        }
    }
}

/// A signed request to the Trakt API. `path` starts at the API base URL; `body` is empty for a
/// request without one.
pub trait TraktHttp: Send + Sync {
    fn send(
        &self,
        method: &str,
        path: &str,
        body: &str,
    ) -> impl Future<Output = Result<TraktRawResponse, TraktHttpError>> + Send;
}
