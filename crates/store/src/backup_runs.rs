//! The `backup_runs` table: one row per `pg_dump` run and its verification. The state names
//! and the lifecycle belong to `lifefs-backup`, which parses each row into one enum variant.
//! This module stores the flat row it is given and moves a row only from the state the caller
//! read. CHECK constraints tie each nullable column to the states that fill it.

use jiff::Timestamp;
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row as _};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::clock::{from_db, to_db};
use crate::{Error, Result, Store};

/// The key of the session advisory lock that one backup operation holds at a time, across the
/// server and the CLI.
const BACKUP_LOCK_NAME: &str = "lifefs.backup_runs";

// A macro, not a const: sqlx takes only static SQL text, and `concat!` takes only literals.
macro_rules! columns {
    () => {
        "id, state, file_path, bytes, sha256, started_at, created_at, verified_at, pruned_at, failure"
    };
}

/// A `backup_runs` row. Which columns hold a value depends on `state`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupRunRow {
    pub id: Uuid,
    pub state: String,
    pub file_path: Option<String>,
    pub bytes: Option<u64>,
    pub sha256: Option<String>,
    pub started_at: Timestamp,
    pub created_at: Option<Timestamp>,
    pub verified_at: Option<Timestamp>,
    pub pruned_at: Option<Timestamp>,
    /// Why the dump or the verification failed. Can hold a tool's stderr tail; never logged.
    pub failure: Option<String>,
}

/// The one backup operation of this database. Dropping it closes its own connection, and the
/// closed session releases the advisory lock.
#[derive(Debug)]
pub struct BackupLock {
    _session: PgConnection,
}

fn optional_time(at: Option<OffsetDateTime>, field: &'static str) -> Result<Option<Timestamp>> {
    at.map(|at| from_db(at, field)).transpose()
}

fn optional_db_time(at: Option<Timestamp>, field: &'static str) -> Result<Option<OffsetDateTime>> {
    at.map(|at| to_db(at, field)).transpose()
}

fn backup_run_row(row: &PgRow) -> Result<BackupRunRow> {
    let bytes: Option<i64> = row.try_get("bytes")?;
    Ok(BackupRunRow {
        id: row.try_get("id")?,
        state: row.try_get("state")?,
        file_path: row.try_get("file_path")?,
        bytes: bytes
            .map(u64::try_from)
            .transpose()
            .map_err(|_| Error::Corrupt { field: "bytes" })?,
        sha256: row.try_get("sha256")?,
        started_at: from_db(row.try_get("started_at")?, "started_at")?,
        created_at: optional_time(row.try_get("created_at")?, "created_at")?,
        verified_at: optional_time(row.try_get("verified_at")?, "verified_at")?,
        pruned_at: optional_time(row.try_get("pruned_at")?, "pruned_at")?,
        failure: row.try_get("failure")?,
    })
}

fn stored_bytes(bytes: Option<u64>) -> Result<Option<i64>> {
    bytes
        .map(i64::try_from)
        .transpose()
        .map_err(|_| Error::Invalid {
            field: "bytes",
            reason: "larger than a bigint",
        })
}

impl Store {
    /// Takes the backup lock, or `None` while another operation holds it.
    ///
    /// # Errors
    /// [`Error::Database`] or [`Error::Unreachable`] when no session can be opened.
    pub async fn try_lock_backups(&self) -> Result<Option<BackupLock>> {
        // A pooled connection would keep the session, and the lock, after its return to the
        // pool. A detached one closes when the lock is dropped.
        let mut session = self.pool.acquire().await?.detach();
        let is_locked: bool =
            sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtextextended($1::text, 0))")
                .bind(BACKUP_LOCK_NAME)
                .fetch_one(&mut session)
                .await?;
        Ok(is_locked.then_some(BackupLock { _session: session }))
    }

    /// The database clock, so runs stamped by the server and by the CLI agree.
    ///
    /// # Errors
    /// [`Error::Database`] or [`Error::Unreachable`] when the read fails.
    pub async fn backup_clock(&self) -> Result<Timestamp> {
        let at: OffsetDateTime = sqlx::query_scalar("SELECT now()")
            .fetch_one(&self.pool)
            .await?;
        from_db(at, "now")
    }

    /// The oid of the connected database. Scratch database names carry it, so a sweep drops
    /// only the scratch databases of its own database on a shared server.
    ///
    /// # Errors
    /// [`Error::Database`] or [`Error::Unreachable`] when the read fails.
    pub async fn database_oid(&self) -> Result<u32> {
        let oid: i64 = sqlx::query_scalar(
            "SELECT oid::bigint FROM pg_database WHERE datname = current_database()",
        )
        .fetch_one(&self.pool)
        .await?;
        u32::try_from(oid).map_err(|_| Error::Corrupt { field: "oid" })
    }

    /// Inserts the run and its first transition, with `cause`, in one statement.
    ///
    /// # Errors
    /// [`Error::Invalid`] when `bytes` exceeds a bigint; database errors otherwise, including a
    /// CHECK violation when the columns do not fit the state.
    pub async fn insert_backup_run(&self, run: &BackupRunRow, cause: &str) -> Result<BackupRunRow> {
        let row = sqlx::query(concat!(
            "WITH inserted AS (
                INSERT INTO backup_runs (",
            columns!(),
            ")
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                RETURNING ",
            columns!(),
            "), logged AS (
                INSERT INTO backup_run_transitions (backup_run_id, to_state, cause)
                SELECT id, state, $11 FROM inserted
             )
             SELECT ",
            columns!(),
            " FROM inserted"
        ))
        .bind(run.id)
        .bind(&run.state)
        .bind(&run.file_path)
        .bind(stored_bytes(run.bytes)?)
        .bind(&run.sha256)
        .bind(to_db(run.started_at, "started_at")?)
        .bind(optional_db_time(run.created_at, "created_at")?)
        .bind(optional_db_time(run.verified_at, "verified_at")?)
        .bind(optional_db_time(run.pruned_at, "pruned_at")?)
        .bind(&run.failure)
        .bind(cause)
        .fetch_one(&self.pool)
        .await?;
        backup_run_row(&row)
    }

    /// Writes every column of `run` and a transition with `cause` when the stored row is still
    /// in `from_state`, in one statement. `None` when it is not, which is how a second writer of
    /// the same run loses.
    ///
    /// # Errors
    /// [`Error::Invalid`] when `bytes` exceeds a bigint; database errors otherwise.
    pub async fn replace_backup_run(
        &self,
        from_state: &str,
        run: &BackupRunRow,
        cause: &str,
    ) -> Result<Option<BackupRunRow>> {
        let row = sqlx::query(concat!(
            "WITH moved AS (
                UPDATE backup_runs
                SET state = $3, file_path = $4, bytes = $5, sha256 = $6, created_at = $7,
                    verified_at = $8, pruned_at = $9, failure = $10
                WHERE id = $1 AND state = $2
                RETURNING ",
            columns!(),
            "), logged AS (
                INSERT INTO backup_run_transitions (backup_run_id, from_state, to_state, cause)
                SELECT id, $2, state, $11 FROM moved
             )
             SELECT ",
            columns!(),
            " FROM moved"
        ))
        .bind(run.id)
        .bind(from_state)
        .bind(&run.state)
        .bind(&run.file_path)
        .bind(stored_bytes(run.bytes)?)
        .bind(&run.sha256)
        .bind(optional_db_time(run.created_at, "created_at")?)
        .bind(optional_db_time(run.verified_at, "verified_at")?)
        .bind(optional_db_time(run.pruned_at, "pruned_at")?)
        .bind(&run.failure)
        .bind(cause)
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(backup_run_row).transpose()
    }

    /// # Errors
    /// [`Error::Database`] or [`Error::Unreachable`] when the read fails.
    pub async fn backup_run(&self, id: Uuid) -> Result<Option<BackupRunRow>> {
        let row = sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM backup_runs WHERE id = $1"
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(backup_run_row).transpose()
    }

    /// The newest `limit` runs, newest first.
    ///
    /// # Errors
    /// [`Error::Database`] or [`Error::Unreachable`] when the read fails.
    pub async fn recent_backup_runs(&self, limit: u32) -> Result<Vec<BackupRunRow>> {
        let rows = sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM backup_runs ORDER BY started_at DESC, id DESC LIMIT $1"
        ))
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(backup_run_row).collect()
    }

    /// Every run in one of `states`, newest first.
    ///
    /// # Errors
    /// [`Error::Database`] or [`Error::Unreachable`] when the read fails.
    pub async fn backup_runs_in_states(&self, states: &[&str]) -> Result<Vec<BackupRunRow>> {
        let rows = sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM backup_runs WHERE state = ANY($1)
             ORDER BY started_at DESC, id DESC"
        ))
        .bind(states)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(backup_run_row).collect()
    }

    /// The names of every database on the server that start with `prefix`.
    ///
    /// # Errors
    /// [`Error::Database`] or [`Error::Unreachable`] when the read fails.
    pub async fn database_names_with_prefix(&self, prefix: &str) -> Result<Vec<String>> {
        Ok(
            sqlx::query_scalar("SELECT datname FROM pg_database WHERE starts_with(datname, $1)")
                .bind(prefix)
                .fetch_all(&self.pool)
                .await?,
        )
    }
}
