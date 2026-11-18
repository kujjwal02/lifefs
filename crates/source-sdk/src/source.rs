//! The trait a source crate implements.

use std::future::Future;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::connection::{AuthProblem, PullFault};
use crate::observation::ObservationSink;

/// One source connection, such as one signed-in calendar account.
///
/// The runner pairs the source with its `SourceKind` when it writes, so the source never names
/// the kind it stores under, and one registry line holds the pairing.
pub trait Source: Send + Sync {
    /// Where the source left off: a sync token, a history id, a time. The runner stores it as
    /// JSON and hands it back on the next pull.
    type Cursor: Serialize + DeserializeOwned + Send + Sync;

    /// Pulls what changed since `cursor` (from the start when `None`) into `sink`.
    ///
    /// The runner writes what `sink` holds even when the pull fails, so a source pushes each page
    /// as it arrives. The cursor advances only on `Ok`.
    ///
    /// # Errors
    /// [`SourceError`], which the runner turns into a connection event.
    fn pull(
        &self,
        cursor: Option<Self::Cursor>,
        sink: &mut ObservationSink,
    ) -> impl Future<Output = Result<PullOutcome<Self::Cursor>, SourceError>> + Send;
}

/// A finished pull.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullOutcome<C> {
    /// Where the next pull starts.
    pub cursor: C,
    pub backlog: Backlog,
}

/// Whether the source has more to give right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backlog {
    /// The next pull waits for the poll interval.
    CaughtUp,
    /// The source stopped at a page cap; the next pull is due at once.
    More,
}

/// Why a pull failed. Messages name the cause, never a token or a stored value.
#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    /// Only a new sign-in clears it.
    #[error("the source needs a new sign-in: {problem}")]
    NeedsAuth { problem: AuthProblem },
    /// The source no longer accepts the cursor. The runner drops it and pulls from the start.
    #[error("the source refused the stored cursor")]
    CursorExpired,
    /// It clears by itself: the runner backs off and pulls again.
    #[error("the pull failed with a {fault} fault: {detail}")]
    Fault { fault: PullFault, detail: String },
}

impl SourceError {
    /// The closed `error.kind` code for logs.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::NeedsAuth { .. } => "source.needs_auth",
            Self::CursorExpired => "source.cursor_expired",
            Self::Fault { fault, .. } => fault.error_kind(),
        }
    }
}
