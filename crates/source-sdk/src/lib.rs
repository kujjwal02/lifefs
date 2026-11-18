//! What every source crate implements, and the one runner that drives it.
//!
//! - [`Source`] is the trait: one `pull` that takes the last cursor, pushes observations into an
//!   [`ObservationSink`] and returns the next cursor. A source never touches the store.
//! - [`SourceObservation`] is the observation builder. It checks the keys at entry and fixes the
//!   bytes the content hash covers.
//! - [`ConnectionState`] is the source connection lifecycle, with a pure [`step`] and the pull
//!   schedule in [`next_pull`].
//! - [`pull_once`] runs one pull over a [`SourceRepository`], which the store implements. The
//!   server scheduler and the CLI call the same function.

mod connection;
mod observation;
mod runner;
mod source;

pub use connection::{
    AuthProblem, ConnectionEvent, ConnectionState, DEGRADED_DELAYS, NextPull, POLL_INTERVAL,
    PullFault, next_pull, step,
};
pub use observation::{InvalidObservation, ObservationSink, SourceObservation};
pub use runner::{
    ConnectionKey, ObservationOutcome, PullReport, RunError, SourceRepository, StoredConnection,
    WriteCounts, pull_once, record,
};
pub use source::{Backlog, PullOutcome, Source, SourceError};
