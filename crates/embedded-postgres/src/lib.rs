//! The desktop app's own database: Postgres 17 with pgvector, run by `lifefs-server`. The
//! Postgres release ships inside the server binary (`postgresql_embedded` with `bundled`), and
//! the app ships pgvector built against it, so a first run downloads nothing.
//!
//! `start` claims the folder, installs the release on the first run, runs initdb, deals with a
//! lock a crash left, copies pgvector in, starts Postgres on loopback with a generated password and creates the
//! `lifefs` database. `RunningPostgres::stop` stops it. The lifecycle is
//! [`PostgresLifecycle`].

mod claim;
mod hba;
mod leftover;
mod lifecycle;
mod lock;
mod password;
mod pgvector;

use std::collections::HashMap;
use std::fs::File;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::time::Duration;

use postgresql_embedded::{PostgreSQL, Settings};

pub use claim::ClaimError;
use lifecycle::{PostgresEvent, PostgresLifecycle, RefusedPostgresEvent};
pub use pgvector::PgvectorError;

const DATABASE_NAME: &str = "lifefs";
const LOOPBACK: &str = "127.0.0.1";
const PASSWORD_FILE_NAME: &str = "postgres.password";
/// The bundled release's major version. A data folder from another major does not open.
const MAJOR_VERSION: u64 = 17;
/// initdb and the first start on a slow disk take tens of seconds; a run past this is stuck.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

/// Where the embedded database lives. Every path is absolute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostgresFolders {
    /// The cluster. Its parent folder also holds the owner-only password file.
    pub data_dir: PathBuf,
    /// The bundled release is extracted here, one folder per version.
    pub install_dir: PathBuf,
    pub pgvector: PgvectorFiles,
}

/// The app's pgvector build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgvectorFiles {
    /// `vector.dylib`.
    pub library: PathBuf,
    /// The folder with `vector.control` and the `vector--*.sql` scripts.
    pub sql_dir: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum PostgresError {
    #[error("the bundled Postgres is version {found}; this server needs {MAJOR_VERSION}")]
    WrongMajorVersion { found: String },
    #[error(transparent)]
    Claim(#[from] ClaimError),
    #[error("the Postgres password file {path}: {source}")]
    Password {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("no free loopback port for Postgres: {0}")]
    NoPort(std::io::Error),
    #[error("the Postgres lock file in {data_dir}: {source}")]
    Lock {
        data_dir: PathBuf,
        source: std::io::Error,
    },
    #[error("the Postgres settings in {data_dir}: {source}")]
    Access {
        data_dir: PathBuf,
        source: std::io::Error,
    },
    #[error(transparent)]
    Pgvector(#[from] PgvectorError),
    #[error("Postgres {phase}: {source}")]
    Postgres {
        phase: &'static str,
        source: postgresql_embedded::Error,
    },
    #[error(
        "the leftover Postgres on {data_dir} still runs after a fast stop and then an immediate \
         stop; the immediate stop said: {source}"
    )]
    LeftoverStillUp {
        data_dir: PathBuf,
        source: postgresql_commands::Error,
    },
    #[error(transparent)]
    Refused(#[from] RefusedPostgresEvent),
    #[error("the embedded database has no start work in state {state}")]
    NotAStartState { state: &'static str },
}

/// A started embedded database. Dropping it stops Postgres too, but only `stop` waits for the
/// stop and reports a failure.
pub struct RunningPostgres {
    postgres: PostgreSQL,
    url: String,
    /// Held until Postgres is down, so the next server waits for this one.
    claim: File,
}

impl std::fmt::Debug for RunningPostgres {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The URL holds the password.
        formatter
            .debug_struct("RunningPostgres")
            .field("port", &self.postgres.settings().port)
            .finish_non_exhaustive()
    }
}

impl RunningPostgres {
    /// The `lifefs` database's URL, with the password.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The folder with `pg_dump`, `pg_restore`, `createdb` and `dropdb`, for backups.
    #[must_use]
    pub fn bin_dir(&self) -> PathBuf {
        self.postgres.settings().binary_dir()
    }

    /// Stops Postgres with a fast shutdown and waits for it.
    ///
    /// # Errors
    ///
    /// `PostgresError` when `pg_ctl stop` fails.
    pub async fn stop(self) -> Result<(), PostgresError> {
        let mut state = transition(PostgresLifecycle::Running, PostgresEvent::StopAsked)?;
        self.postgres.stop().await.map_err(failed("stop"))?;
        state = transition(state, PostgresEvent::Done)?;
        debug_assert_eq!(state, PostgresLifecycle::Stopped);
        drop(self.claim);
        Ok(())
    }
}

/// Starts the embedded database, setting it up on the first run.
///
/// # Errors
///
/// `PostgresError` naming the step that failed.
pub async fn start(folders: &PostgresFolders) -> Result<RunningPostgres, PostgresError> {
    let server_folder = server_folder(&folders.data_dir);
    std::fs::create_dir_all(server_folder).map_err(|source| ClaimError::File {
        path: server_folder.to_path_buf(),
        source,
    })?;
    let claim = claim::wait(server_folder).await?;
    let mut state = transition(PostgresLifecycle::ClaimingFolder, PostgresEvent::Done)?;
    let mut postgres = PostgreSQL::new(settings(folders)?);
    while state != PostgresLifecycle::Running {
        let event = start_work(state, &mut postgres, folders).await?;
        state = transition(state, event)?;
    }
    prune_old_installs(&postgres);
    let url = postgres.settings().url(DATABASE_NAME);
    Ok(RunningPostgres {
        postgres,
        url,
        claim,
    })
}

/// Removes the folders of earlier releases, once this one runs. A failure only costs disk space.
fn prune_old_installs(postgres: &PostgreSQL) {
    let current = postgres.settings().binary_dir();
    let Some(current) = current.parent() else {
        return;
    };
    let Some(install_dir) = current.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(install_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path != current && path.is_dir() && std::fs::remove_dir_all(&path).is_err() {
            tracing::warn!(
                error.kind = "postgres.prune_failed",
                "could not remove an earlier Postgres release"
            );
        }
    }
}

/// Does one start state's work and says what it found.
async fn start_work(
    state: PostgresLifecycle,
    postgres: &mut PostgreSQL,
    folders: &PostgresFolders,
) -> Result<PostgresEvent, PostgresError> {
    Ok(match state {
        PostgresLifecycle::SettingUp => {
            postgres.setup().await.map_err(failed("setup"))?;
            hba::require_scram(&folders.data_dir).map_err(|source| PostgresError::Access {
                data_dir: folders.data_dir.clone(),
                source,
            })?;
            PostgresEvent::Done
        }
        PostgresLifecycle::CheckingLock => {
            match lock::inspect(&folders.data_dir, &folders.install_dir)
                .map_err(lock_error(folders))?
            {
                lock::Lock::Free => PostgresEvent::LockFree,
                lock::Lock::Stale => PostgresEvent::LockStale,
                lock::Lock::HeldByLeftover => PostgresEvent::LockHeldByLeftover,
            }
        }
        PostgresLifecycle::ClearingStaleLock => {
            lock::clear(&folders.data_dir).map_err(lock_error(folders))?;
            PostgresEvent::Done
        }
        PostgresLifecycle::StoppingLeftover(stop) => {
            leftover::stop(postgres.settings(), stop).await?
        }
        PostgresLifecycle::AddingPgvector => {
            pgvector::add(&folders.pgvector, &postgres.settings().installation_dir)?;
            PostgresEvent::Done
        }
        PostgresLifecycle::Starting => {
            postgres.start().await.map_err(failed("start"))?;
            PostgresEvent::Done
        }
        PostgresLifecycle::CreatingDatabase => match create_database(postgres).await {
            Ok(()) => PostgresEvent::Done,
            Err(error) => {
                // Up but unusable: stop it, so no Postgres outlives this failed start.
                stop_after_failure(postgres).await;
                return Err(error);
            }
        },
        // `start` claims before the loop, the loop ends at `Running`, and the stop states belong
        // to `RunningPostgres::stop`.
        PostgresLifecycle::ClaimingFolder
        | PostgresLifecycle::Running
        | PostgresLifecycle::Stopping
        | PostgresLifecycle::Stopped => {
            return Err(PostgresError::NotAStartState {
                state: state.name(),
            });
        }
    })
}

fn lock_error(folders: &PostgresFolders) -> impl FnOnce(std::io::Error) -> PostgresError {
    let data_dir = folders.data_dir.clone();
    move |source| PostgresError::Lock { data_dir, source }
}

/// The folder that holds the data folder, the password file and the claim file.
fn server_folder(data_dir: &Path) -> &Path {
    data_dir.parent().unwrap_or_else(|| Path::new("."))
}

fn settings(folders: &PostgresFolders) -> Result<Settings, PostgresError> {
    let mut settings = Settings::new();
    if settings
        .version
        .comparators
        .first()
        .map(|bound| bound.major)
        != Some(MAJOR_VERSION)
    {
        return Err(PostgresError::WrongMajorVersion {
            found: settings.version.to_string(),
        });
    }
    let password_file = server_folder(&folders.data_dir).join(PASSWORD_FILE_NAME);
    settings.password =
        password::read_or_create(&password_file).map_err(|source| PostgresError::Password {
            path: password_file.clone(),
            source,
        })?;
    settings.password_file = password_file;
    settings.installation_dir.clone_from(&folders.install_dir);
    settings.data_dir.clone_from(&folders.data_dir);
    LOOPBACK.clone_into(&mut settings.host);
    settings.port = free_port().map_err(PostgresError::NoPort)?;
    // `temporary` would delete the data folder when the value drops.
    settings.temporary = false;
    settings.timeout = Some(COMMAND_TIMEOUT);
    settings.configuration = HashMap::from([
        ("listen_addresses".to_owned(), LOOPBACK.to_owned()),
        // No socket file: TCP on loopback is the only way in.
        ("unix_socket_directories".to_owned(), "''".to_owned()),
        // Postgres logs to `start.log` in the data folder. A failed statement's text and a
        // constraint's DETAIL hold stored content, so neither is logged.
        ("log_min_error_statement".to_owned(), "panic".to_owned()),
        ("log_error_verbosity".to_owned(), "terse".to_owned()),
    ]);
    Ok(settings)
}

/// A port no process listens on now. Postgres binds it a moment later; a race is a failed start
/// that the next start retries with another port.
fn free_port() -> std::io::Result<u16> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    Ok(listener.local_addr()?.port())
}

async fn create_database(postgres: &PostgreSQL) -> Result<(), PostgresError> {
    let exists = postgres
        .database_exists(DATABASE_NAME)
        .await
        .map_err(failed("database check"))?;
    if exists {
        return Ok(());
    }
    postgres
        .create_database(DATABASE_NAME)
        .await
        .map_err(failed("database create"))
}

fn failed(phase: &'static str) -> impl FnOnce(postgresql_embedded::Error) -> PostgresError {
    move |source| PostgresError::Postgres { phase, source }
}

async fn stop_after_failure(postgres: &PostgreSQL) {
    let Ok(state) = transition(
        PostgresLifecycle::CreatingDatabase,
        PostgresEvent::StopAsked,
    ) else {
        return;
    };
    if postgres.stop().await.is_err() {
        tracing::warn!(
            error.kind = "postgres.stop_failed",
            "the embedded database did not stop after a failed start"
        );
        return;
    }
    // `Stopping` always takes `Done`, so this cannot be refused; the call logs the change.
    transition(state, PostgresEvent::Done).ok();
}

/// Steps the lifecycle and logs the change.
fn transition(
    from: PostgresLifecycle,
    event: PostgresEvent,
) -> Result<PostgresLifecycle, RefusedPostgresEvent> {
    let to = from.step(event)?;
    tracing::info!(
        lifecycle.name = "embedded_postgres",
        lifecycle.from = from.name(),
        lifecycle.to = to.name(),
        "the embedded database changed state"
    );
    Ok(to)
}
