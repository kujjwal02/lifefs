//! A dev-run override of every job retry delay. A dev run sets whole seconds that replace each
//! delay the retry schedule gives, so it sees the whole schedule in minutes. The server reads
//! `LIFEFS_RETRY_DELAY_S` once at start and hands the parsed value to the store; this module never
//! reads the environment.

use std::time::Duration;

use jiff::Timestamp;
use time::OffsetDateTime;

use crate::{Error, Result, clock};

/// The environment variable the server reads, named in errors so the owner can find it.
pub const RETRY_DELAY_VARIABLE: &str = "LIFEFS_RETRY_DELAY_S";

/// A delay that replaces the schedule's for every new wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryDelayOverride(Duration);

impl RetryDelayOverride {
    /// Parses whole seconds, such as `20`.
    ///
    /// # Errors
    /// `Error::Invalid` naming `LIFEFS_RETRY_DELAY_S` when `seconds` is not a whole number.
    pub fn from_seconds_text(seconds: &str) -> Result<Self> {
        seconds
            .trim()
            .parse::<u64>()
            .map(|seconds| Self(Duration::from_secs(seconds)))
            .map_err(|_| Error::Invalid {
                field: RETRY_DELAY_VARIABLE,
                reason: "use a whole number of seconds, such as 20",
            })
    }
}

/// When a waiting job runs again. `scheduled` is the time the retry schedule chose and `stored`
/// the row's time now. A wait that already stands keeps its time, so only a new wait takes the
/// override, counted from `now`.
///
/// # Errors
/// `Error::Invalid` for a delay past the last storable time.
pub(super) fn run_after(
    scheduled: OffsetDateTime,
    stored: OffsetDateTime,
    now: Timestamp,
    retry_delay: Option<RetryDelayOverride>,
) -> Result<OffsetDateTime> {
    match retry_delay {
        Some(RetryDelayOverride(delay)) if scheduled != stored => {
            let due = now.checked_add(delay).map_err(|_| Error::Invalid {
                field: RETRY_DELAY_VARIABLE,
                reason: "the delay is past the last time the store holds",
            })?;
            clock::to_db(due, "run_after")
        }
        Some(_) | None => Ok(scheduled),
    }
}
