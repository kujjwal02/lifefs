//! What every source crate implements, and the one runner that drives it.
//!
//! - [`Source`] is the trait: one `pull` that takes the last cursor, pushes observations into an
//!   [`ObservationSink`] and returns the next cursor. A source never touches the store.
//! - [`SourceObservation`] is the observation builder. It checks the keys at entry and fixes the
//!   bytes the content hash covers.
//! - Core's `SourceConnection` is the source connection lifecycle; [`next_pull`] is its pull
//!   schedule.
//! - [`pull_once`] runs one pull over a [`SourceRepository`], which the store implements. The
//!   server scheduler and the CLI call the same function.

mod connection;
mod observation;
mod runner;
mod source;

pub use connection::{DEGRADED_DELAYS, NextPull, POLL_INTERVAL, next_pull};
// Sources name these in their errors; they are core's, re-exported so a source needs one import.
pub use lifefs_core::{AuthProblem, PullFault};
pub use observation::{InvalidObservation, ObservationSink, SourceObservation};
pub use runner::{
    ConnectionKey, CursorChange, ObservationOutcome, PullRecord, PullReport, RunError,
    SourceRepository, StoredConnection, WriteCounts, event_at, moved, pull_once, record,
};
pub use source::{Backlog, PullOutcome, Source, SourceError};
