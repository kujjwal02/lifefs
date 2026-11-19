//! The call lifecycle's intake model: whether the server could store a call's lines. Quiet time
//! counts toward an idle end only while the intake is open, so lines held during a server or
//! store outage are never read as a quiet call.
//!
//! A source pause does not shut the intake. A pause stops content, not the call's life
//! (decision 54): the paused call's heartbeats still arrive, so its idle clock reads them like any
//! other line.

use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Whether the server could store lines, as an idle check sees it: its sweeps ran and reached
/// Postgres. While it could not, the extension, the host and the outbox hold the call's lines and
/// upload them once it can.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "intake", rename_all = "snake_case")]
pub enum LineIntake {
    /// The server could not store lines at the check.
    Interrupted,
    /// The server could store lines since `since`.
    OpenSince { since: Timestamp },
}
