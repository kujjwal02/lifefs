//! Stops a Postgres that a crashed server left running. A fast stop comes first. A leftover
//! stuck in its shutdown checkpoint, for example on a full disk, never finishes a fast stop, so
//! an immediate stop follows. An immediate stop skips the checkpoint, and the next start replays
//! the WAL.

use std::time::Duration;

use postgresql_commands::pg_ctl::{Mode, PgCtlBuilder, ShutdownMode};
use postgresql_commands::{AsyncCommandExecutor, CommandBuilder};
use postgresql_embedded::Settings;

use crate::PostgresError;
use crate::lifecycle::{LeftoverStop, PostgresEvent};
use crate::lock;

/// How long `pg_ctl` waits for each stop before it reports a failure.
const STOP_WAIT_SECS: u64 = 30;
/// Kills a `pg_ctl` that hangs past its own wait.
const STOP_COMMAND_SLACK: Duration = Duration::from_secs(10);

/// Whether the leftover is down after one stop.
#[derive(Debug)]
enum StopOutcome {
    Down,
    /// `pg_ctl` failed and the lock still names the leftover.
    StillUp(postgresql_commands::Error),
}

/// Stops the leftover in `stop`'s mode. `Done` means it is down. `LeftoverStillUp` after the
/// fast stop asks for the immediate stop.
///
/// # Errors
///
/// When the leftover outlives the immediate stop, or the lock file cannot be read.
pub(crate) async fn stop(
    settings: &Settings,
    stop: LeftoverStop,
) -> Result<PostgresEvent, PostgresError> {
    let outcome = run_pg_ctl_stop(settings, stop)
        .await
        .map_err(|source| PostgresError::Lock {
            data_dir: settings.data_dir.clone(),
            source,
        })?;
    match (stop, outcome) {
        (LeftoverStop::Fast | LeftoverStop::Immediate, StopOutcome::Down) => {
            Ok(PostgresEvent::Done)
        }
        // A failed start reports the immediate stop's error, so this one is dropped.
        (LeftoverStop::Fast, StopOutcome::StillUp(_)) => Ok(escalate()),
        (LeftoverStop::Immediate, StopOutcome::StillUp(source)) => Err(give_up(settings, source)),
    }
}

fn escalate() -> PostgresEvent {
    tracing::warn!(
        error.kind = "postgres.leftover_fast_stop_failed",
        "the leftover Postgres outlived a fast stop; stopping it immediately"
    );
    PostgresEvent::LeftoverStillUp
}

fn give_up(settings: &Settings, source: postgresql_commands::Error) -> PostgresError {
    tracing::error!(
        error.kind = "postgres.leftover_immediate_stop_failed",
        "the leftover Postgres outlived an immediate stop"
    );
    PostgresError::LeftoverStillUp {
        data_dir: settings.data_dir.clone(),
        source,
    }
}

/// Runs `pg_ctl stop`. A failed `pg_ctl` counts as down when the lock no longer names a live
/// Postgres, since the leftover may exit just after `pg_ctl` gives up.
async fn run_pg_ctl_stop(settings: &Settings, stop: LeftoverStop) -> std::io::Result<StopOutcome> {
    let shutdown_mode = match stop {
        LeftoverStop::Fast => ShutdownMode::Fast,
        LeftoverStop::Immediate => ShutdownMode::Immediate,
    };
    let mut pg_ctl = PgCtlBuilder::from(settings)
        .mode(Mode::Stop)
        .pgdata(&settings.data_dir)
        .shutdown_mode(shutdown_mode)
        .wait()
        .timeout(STOP_WAIT_SECS)
        .build_tokio();
    let command_timeout = Duration::from_secs(STOP_WAIT_SECS) + STOP_COMMAND_SLACK;
    let Err(error) = pg_ctl.execute(Some(command_timeout)).await else {
        return Ok(StopOutcome::Down);
    };
    Ok(
        match lock::inspect(&settings.data_dir, &settings.installation_dir)? {
            lock::Lock::HeldByLeftover => StopOutcome::StillUp(error),
            lock::Lock::Free | lock::Lock::Stale => StopOutcome::Down,
        },
    )
}
