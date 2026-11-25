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
    StoppingLeftover,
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

/// What the work of the current state found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostgresEvent {
    /// The state's work is done.
    Done,
    LockFree,
    LockStale,
    LockHeldByLeftover,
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
            | (Self::ClearingStaleLock | Self::StoppingLeftover, PostgresEvent::Done) => {
                Ok(Self::AddingPgvector)
            }
            (Self::CheckingLock, PostgresEvent::LockStale) => Ok(Self::ClearingStaleLock),
            (Self::CheckingLock, PostgresEvent::LockHeldByLeftover) => Ok(Self::StoppingLeftover),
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
                | Self::StoppingLeftover
                | Self::AddingPgvector
                | Self::Starting,
                PostgresEvent::LockFree
                | PostgresEvent::LockStale
                | PostgresEvent::LockHeldByLeftover
                | PostgresEvent::StopAsked,
            )
            | (Self::CheckingLock, PostgresEvent::Done | PostgresEvent::StopAsked)
            | (
                Self::CreatingDatabase | Self::Stopping,
                PostgresEvent::LockFree
                | PostgresEvent::LockStale
                | PostgresEvent::LockHeldByLeftover,
            )
            | (Self::Stopping, PostgresEvent::StopAsked)
            | (
                Self::Running,
                PostgresEvent::Done
                | PostgresEvent::LockFree
                | PostgresEvent::LockStale
                | PostgresEvent::LockHeldByLeftover,
            )
            | (
                Self::Stopped,
                PostgresEvent::Done
                | PostgresEvent::LockFree
                | PostgresEvent::LockStale
                | PostgresEvent::LockHeldByLeftover
                | PostgresEvent::StopAsked,
            ) => Err(RefusedPostgresEvent { from: self, event }),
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
            Self::StoppingLeftover => "stopping_leftover",
            Self::AddingPgvector => "adding_pgvector",
            Self::Starting => "starting",
            Self::CreatingDatabase => "creating_database",
            Self::Running => "running",
            Self::Stopping => "stopping",
            Self::Stopped => "stopped",
        }
    }
}
