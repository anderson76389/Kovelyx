use thiserror::Error;

/// Errors raised by the embedded player stack.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PlayerError {
    /// The dynamic libmpv library could not be found or loaded.
    #[error("unable to load libmpv: {0}")]
    LibraryLoad(String),
    /// The loaded libmpv library does not export a required symbol.
    #[error("libmpv is missing export {0}")]
    MissingSymbol(String),
    /// A libmpv call failed with the given error code.
    #[error("{operation} failed: {message} ({code})")]
    Mpv {
        operation: String,
        code: i32,
        message: String,
    },
    /// The native host window/view handle is not valid.
    #[error("invalid native host: {0}")]
    InvalidHost(String),
    /// A platform (OS) call failed.
    #[error("platform error: {0}")]
    Platform(String),
    /// An operation did not complete within its bounded timeout.
    #[error("timed out: {0}")]
    Timeout(String),
    /// The player has already been disposed.
    #[error("player is disposed")]
    Disposed,
    /// The feature is not available on this platform yet.
    #[error("not supported on this platform: {0}")]
    Unsupported(String),
}

/// Top-level error type for domain code.
#[derive(Debug, Error)]
pub enum NuvioError {
    #[error(transparent)]
    Player(#[from] PlayerError),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mpv_error_formats_operation_and_code() {
        let error = PlayerError::Mpv {
            operation: "mpv_initialize".into(),
            code: -1,
            message: "error running command".into(),
        };
        assert_eq!(
            error.to_string(),
            "mpv_initialize failed: error running command (-1)"
        );
    }

    #[test]
    fn player_error_converts_into_nuvio_error() {
        let error: NuvioError = PlayerError::Disposed.into();
        assert!(matches!(error, NuvioError::Player(PlayerError::Disposed)));
    }
}
