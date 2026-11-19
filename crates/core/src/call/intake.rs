//! The call lifecycle's intake model: whether a call's lines could reach the store. Quiet time
//! counts toward an idle end only while the intake is open, so lines held during an outage or a
//! pause are never read as a quiet call.

use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::SourceConnection;

/// Whether lines of a call could reach the store, as an idle check sees it. Two paths must both
/// be open: the server's own (its sweeps run and reach Postgres) and the call's source (the user
/// has not paused it). While either is shut, the extension, the host and the outbox hold the
/// call's lines and upload them once it opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "intake", rename_all = "snake_case")]
pub enum LineIntake {
    /// A path is shut at the check.
    Interrupted,
    /// Both paths have been open since `since`.
    OpenSince { since: Timestamp },
}

impl LineIntake {
    /// Lines pass only while both paths are open, from when the later one opened.
    #[must_use]
    pub fn and(self, other: Self) -> Self {
        match (self, other) {
            (LineIntake::OpenSince { since: one }, LineIntake::OpenSince { since: two }) => {
                LineIntake::OpenSince {
                    since: one.max(two),
                }
            }
            (LineIntake::Interrupted, _) | (_, LineIntake::Interrupted) => LineIntake::Interrupted,
        }
    }

    /// The path through a source connection. Only a healthy source delivers lines: a paused
    /// one holds them until Resume, which opens the path again at its own time. A source that
    /// needs a sign-in or keeps failing delivers nothing either.
    #[must_use]
    pub const fn of_source(connection: &SourceConnection) -> Self {
        match connection {
            SourceConnection::Healthy { since } => LineIntake::OpenSince { since: *since },
            SourceConnection::Paused { .. }
            | SourceConnection::NeedsAuth { .. }
            | SourceConnection::Degraded { .. } => LineIntake::Interrupted,
        }
    }
}
