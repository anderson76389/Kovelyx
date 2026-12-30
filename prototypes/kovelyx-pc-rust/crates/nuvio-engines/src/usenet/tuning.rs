//! `ProviderTuning.kt`: what a provider tuning run reports, as NuvioTV's tuner does. The run
//! itself is `nntp::tuner`.
//!
//! Nothing here carries a host, a username, a password or a server reply: only numbers and
//! categories, so a run's progress and result can reach the webview as they are.

use serde::Serialize;

use super::nntp::tester::UsenetProviderTestResult;

/// `TuneReading`: one measured setting, download speed with `connections` connections on `port`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TuneReading {
    pub port: i32,
    pub tls: bool,
    pub connections: i32,
    pub mbps: f64,
}

/// `TuneProgress.Phase`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TunePhase {
    Limit,
    Port,
    Connections,
}

/// `TuneProgress`: what a run is doing now; `readings` are the settings measured so far.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TuneProgress {
    pub phase: TunePhase,
    /// Connections signed in so far while the limit is checked, or the count being measured.
    pub connections: i32,
    pub port: i32,
    pub tls: bool,
    pub readings: Vec<TuneReading>,
}

/// `TuneResult`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TuneResult {
    /// Connections the provider accepted before it refused one; `None` when no refusal was confirmed.
    pub limit: Option<i32>,
    /// Confirmed simultaneous connections, including the refused slot if a limit was found.
    pub tried: i32,
    pub port: i32,
    pub tls: bool,
    /// The connection allowance to use: within the limit, never lower than needed for the measured speed.
    pub connections: i32,
    /// The fewest connections within reach of the best measured speed.
    pub fastest_connections: i32,
    pub mbps: f64,
    pub readings: Vec<TuneReading>,
    pub downloaded_bytes: i64,
}

/// `TuneFailure`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TuneFailure {
    /// Nothing could be measured: the provider is unreachable, refused, or the sign-in failed. See
    /// [`TuneOutcome::Failed::connect`].
    Connect,
    /// The test NZB could not be downloaded.
    TestData,
    /// The provider does not have the test articles.
    MissingArticles,
    /// Too little arrived to measure a speed.
    TooSlow,
}

/// `TuneOutcome`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum TuneOutcome {
    Success {
        result: TuneResult,
    },
    Failed {
        reason: TuneFailure,
        connect: Option<UsenetProviderTestResult>,
    },
}

impl TuneOutcome {
    /// `TuneOutcome.Failed(reason)`, without a connection result.
    pub fn failed(reason: TuneFailure) -> Self {
        Self::Failed {
            reason,
            connect: None,
        }
    }
}
