//! A dev-run override of every job retry delay. `LIFEFS_RETRY_DELAY_S` names whole seconds that
//! replace each delay the retry schedule gives, so a dev run sees the whole schedule in minutes.
//! A release build ignores the variable: a stray value in an owner's shell must not change real
//! retries.

use std::sync::OnceLock;
use std::time::Duration;

use jiff::Timestamp;
use time::OffsetDateTime;

use crate::{Error, Result, clock};

const VARIABLE: &str = "LIFEFS_RETRY_DELAY_S";

/// The override as read once from the environment: `Err` holds a value that is not whole seconds.
static OVERRIDE: OnceLock<std::result::Result<Option<Duration>, ()>> = OnceLock::new();

/// The delay that replaces the schedule's, or `None` when the run has no override.
///
/// # Errors
/// `Error::Invalid` when `LIFEFS_RETRY_DELAY_S` is set to anything but a whole number of seconds.
pub(super) fn override_delay() -> Result<Option<Duration>> {
    if !cfg!(debug_assertions) {
        return Ok(None);
    }
    OVERRIDE
        .get_or_init(|| parse(std::env::var(VARIABLE).ok().as_deref()))
        .map_err(|()| Error::Invalid {
            field: VARIABLE,
            reason: "use a whole number of seconds, such as 20",
        })
}

fn parse(text: Option<&str>) -> std::result::Result<Option<Duration>, ()> {
    match text {
        None => Ok(None),
        Some(seconds) => seconds
            .trim()
            .parse::<u64>()
            .map(|seconds| Some(Duration::from_secs(seconds)))
            .map_err(|_| ()),
    }
}

/// When a waiting job runs again. `scheduled` is the time the retry schedule chose and `stored`
/// the row's time now. A wait that already stands keeps its time, so only a new wait takes the
/// override, counted from `now`.
///
/// # Errors
/// `Error::Invalid` for a bad override value or a delay past the last storable time.
pub(super) fn run_after(
    scheduled: OffsetDateTime,
    stored: OffsetDateTime,
    now: Timestamp,
) -> Result<OffsetDateTime> {
    match override_delay()? {
        Some(delay) if scheduled != stored => {
            let due = now.checked_add(delay).map_err(|_| Error::Invalid {
                field: VARIABLE,
                reason: "the delay is past the last time the store holds",
            })?;
            clock::to_db(due, "run_after")
        }
        Some(_) | None => Ok(scheduled),
    }
}
