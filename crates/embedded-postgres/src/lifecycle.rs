//! The embedded database's lifecycle: one enum with a pure `step`. `start` and `stop` in the
//! crate root do each state's work and feed back what they found.

/// Where the embedded database stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostgresLifecycle {
    /// Waits for the folder's claim file, which a server holds for its whole life. A server
    /// that is still stopping, left by an app that crashed, keeps it until its Postgres is down.
    ClaimingFolder,
    /// Extracts the bundled release on the first run, and runs initdb on an empty data folder.
    SettingUp,
    /// Reads `postmaster.pid`, which a crash leaves behind.
    CheckingLock,
    /// The lock file names no process id, or a process that is not Postgres.
    ClearingStaleLock,
    /// A Postgres from this install still runs, left by a server that crashed.
    StoppingLeftover(LeftoverStop),
    /// Copies the pgvector files into the install. Postgres is down, so no process has the old
    /// library loaded.
    AddingPgvector,
    Starting,
    /// Creates the `lifefs` database when it is missing.
    CreatingDatabase,
    Running,
    Stopping,
    Stopped,
}

/// The shutdown mode of one stop of the leftover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftoverStop {
    /// Writes a shutdown checkpoint first.
    Fast,
    /// For a leftover that outlived the fast stop, for example stuck in a checkpoint on a full
    /// disk. It skips the checkpoint, and the next start replays the WAL.
    Immediate,
}

/// What the work of the current state found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostgresEvent {
    /// The state's work is done.
    Done,
    LockFree,
    LockStale,
    LockHeldByLeftover,
    /// A stop of the leftover failed and the lock still names it.
    LeftoverStillUp,
    StopAsked,
}

/// An event the state does not take. The driver reports it as a start or stop failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the embedded database refused {event:?} in {from:?}")]
pub struct RefusedPostgresEvent {
    pub from: PostgresLifecycle,
    pub event: PostgresEvent,
}

impl PostgresLifecycle {
    /// The next state.
    ///
    /// # Errors
    ///
    /// `RefusedPostgresEvent` for an event the state does not take.
    pub const fn step(self, event: PostgresEvent) -> Result<Self, RefusedPostgresEvent> {
        match (self, event) {
            (Self::ClaimingFolder, PostgresEvent::Done) => Ok(Self::SettingUp),
            (Self::SettingUp, PostgresEvent::Done) => Ok(Self::CheckingLock),
            (Self::CheckingLock, PostgresEvent::LockFree)
            | (Self::ClearingStaleLock, PostgresEvent::Done) => Ok(Self::AddingPgvector),
            (Self::CheckingLock, PostgresEvent::LockStale) => Ok(Self::ClearingStaleLock),
            (Self::CheckingLock, PostgresEvent::LockHeldByLeftover) => {
                Ok(Self::StoppingLeftover(LeftoverStop::Fast))
            }
            (Self::StoppingLeftover(stop), event) => stop.step(event),
            (Self::AddingPgvector, PostgresEvent::Done) => Ok(Self::Starting),
            (Self::Starting, PostgresEvent::Done) => Ok(Self::CreatingDatabase),
            (Self::CreatingDatabase, PostgresEvent::Done) => Ok(Self::Running),
            // A start that fails after Postgres is up stops it too, so nothing outlives the server.
            (Self::CreatingDatabase | Self::Running, PostgresEvent::StopAsked) => {
                Ok(Self::Stopping)
            }
            (Self::Stopping, PostgresEvent::Done) => Ok(Self::Stopped),
            (
                Self::ClaimingFolder
                | Self::SettingUp
                | Self::ClearingStaleLock
                | Self::AddingPgvector
                | Self::Starting,
                PostgresEvent::LockFree
                | PostgresEvent::LockStale
                | PostgresEvent::LockHeldByLeftover
                | PostgresEvent::LeftoverStillUp
                | PostgresEvent::StopAsked,
            )
            | (
                Self::CheckingLock,
                PostgresEvent::Done | PostgresEvent::LeftoverStillUp | PostgresEvent::StopAsked,
            )
            | (
                Self::CreatingDatabase | Self::Running | Self::Stopping | Self::Stopped,
                PostgresEvent::LockFree
                | PostgresEvent::LockStale
                | PostgresEvent::LockHeldByLeftover
                | PostgresEvent::LeftoverStillUp,
            )
            | (Self::Running | Self::Stopped, PostgresEvent::Done)
            | (Self::Stopping | Self::Stopped, PostgresEvent::StopAsked) => {
                Err(RefusedPostgresEvent { from: self, event })
            }
        }
    }

    /// The state's name, for the `lifecycle.from` and `lifecycle.to` log fields.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ClaimingFolder => "claiming_folder",
            Self::SettingUp => "setting_up",
            Self::CheckingLock => "checking_lock",
            Self::ClearingStaleLock => "clearing_stale_lock",
            Self::StoppingLeftover(LeftoverStop::Fast) => "stopping_leftover_fast",
            Self::StoppingLeftover(LeftoverStop::Immediate) => "stopping_leftover_immediate",
            Self::AddingPgvector => "adding_pgvector",
            Self::Starting => "starting",
            Self::CreatingDatabase => "creating_database",
            Self::Running => "running",
            Self::Stopping => "stopping",
            Self::Stopped => "stopped",
        }
    }
}

impl LeftoverStop {
    /// The next state after one stop of the leftover. A down leftover may leave a lock that now
    /// names another process, so the lock is read again.
    const fn step(self, event: PostgresEvent) -> Result<PostgresLifecycle, RefusedPostgresEvent> {
        match (self, event) {
            (Self::Fast | Self::Immediate, PostgresEvent::Done) => {
                Ok(PostgresLifecycle::CheckingLock)
            }
            (Self::Fast, PostgresEvent::LeftoverStillUp) => {
                Ok(PostgresLifecycle::StoppingLeftover(Self::Immediate))
            }
            // Nothing stops harder than an immediate stop: the start fails there.
            (Self::Immediate, PostgresEvent::LeftoverStillUp)
            | (
                Self::Fast | Self::Immediate,
                PostgresEvent::LockFree
                | PostgresEvent::LockStale
                | PostgresEvent::LockHeldByLeftover
                | PostgresEvent::StopAsked,
            ) => Err(RefusedPostgresEvent {
                from: PostgresLifecycle::StoppingLeftover(self),
                event,
            }),
        }
    }
}
