use thiserror::Error;

/// Errors raised by OS integration helpers.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PlatformError {
    /// The window handle is null or no longer refers to a live window.
    #[error("invalid window handle")]
    InvalidWindow,
    /// An OS call failed.
    #[error("{0}")]
    Os(String),
    /// The operation is not implemented on this platform yet.
    #[error("not supported on this platform")]
    Unsupported,
}
