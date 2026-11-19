//! The `backup_runs` table: one row per `pg_dump` run and its verification. The state names
//! belong to `lifefs-backup`, which owns the lifecycle; this module stores the text it is given
//! and moves a row only from the state the caller read, so two verifications cannot overlap.

use jiff::Timestamp;
use sqlx::Row as _;
use sqlx::postgres::PgRow;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::clock::from_db;
use crate::{Error, Result, Store};

/// A `backup_runs` row. A column is empty until the step that fills it has run.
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
    /// The failed tool and its exit. Never tool output.
    pub failure: Option<String>,
}

/// A finished dump file.
#[derive(Debug, Clone, Copy)]
pub struct DumpFile<'a> {
    pub file_path: &'a str,
    pub bytes: u64,
    pub sha256: &'a str,
}

fn optional_time(
    at: Option<OffsetDateTime>,
    field: &'static str,
) -> Result<Option<Timestamp>> {
    at.map(|at| from_db(at, field)).transpose()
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
        failure: row.try_get("failure")?,
    })
}

impl Store {
    /// Records a new run in `state`, started now on the database clock.
    ///
    /// # Errors
    /// [`Error::Database`] or [`Error::Unreachable`] when the insert fails.
    pub async fn insert_backup_run(&self, id: Uuid, state: &str) -> Result<BackupRunRow> {
        let row = sqlx::query(
            "INSERT INTO backup_runs (id, state) VALUES ($1, $2)
             RETURNING id, state, file_path, bytes, sha256, started_at, created_at, verified_at,
                 failure",
        )
        .bind(id)
        .bind(state)
        .fetch_one(&self.pool)
        .await?;
        backup_run_row(&row)
    }

    /// # Errors
    /// [`Error::Database`] or [`Error::Unreachable`] when the read fails.
    pub async fn backup_run(&self, id: Uuid) -> Result<Option<BackupRunRow>> {
        let row = sqlx::query(
            "SELECT id, state, file_path, bytes, sha256, started_at, created_at, verified_at,
                 failure
             FROM backup_runs WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(backup_run_row).transpose()
    }

    /// Stores the dump file's facts and moves the run `from_state` to `to_state`. `None` when
    /// the run is not in `from_state`.
    ///
    /// # Errors
    /// [`Error::Invalid`] when `bytes` exceeds what Postgres stores; database errors otherwise.
    pub async fn mark_backup_created(
        &self,
        id: Uuid,
        from_state: &str,
        to_state: &str,
        dump: DumpFile<'_>,
    ) -> Result<Option<BackupRunRow>> {
        let bytes = i64::try_from(dump.bytes).map_err(|_| Error::Invalid {
            field: "bytes",
            reason: "larger than a bigint",
        })?;
        let row = sqlx::query(
            "UPDATE backup_runs
             SET state = $3, file_path = $4, bytes = $5, sha256 = $6, created_at = now()
             WHERE id = $1 AND state = $2
             RETURNING id, state, file_path, bytes, sha256, started_at, created_at, verified_at,
                 failure",
        )
        .bind(id)
        .bind(from_state)
        .bind(to_state)
        .bind(dump.file_path)
        .bind(bytes)
        .bind(dump.sha256)
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(backup_run_row).transpose()
    }

    /// Moves the run `from_state` to `to_state` when a verification starts. `None` when the run
    /// is not in `from_state`, which is how a second verification of the same run loses.
    ///
    /// # Errors
    /// [`Error::Database`] or [`Error::Unreachable`] when the update fails.
    pub async fn mark_backup_verifying(
        &self,
        id: Uuid,
        from_state: &str,
        to_state: &str,
    ) -> Result<Option<BackupRunRow>> {
        let row = sqlx::query(
            "UPDATE backup_runs SET state = $3, failure = NULL
             WHERE id = $1 AND state = $2
             RETURNING id, state, file_path, bytes, sha256, started_at, created_at, verified_at,
                 failure",
        )
        .bind(id)
        .bind(from_state)
        .bind(to_state)
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(backup_run_row).transpose()
    }

    /// Moves the run `from_state` to `to_state` and stamps `verified_at`.
    ///
    /// # Errors
    /// [`Error::Database`] or [`Error::Unreachable`] when the update fails.
    pub async fn mark_backup_verified(
        &self,
        id: Uuid,
        from_state: &str,
        to_state: &str,
    ) -> Result<Option<BackupRunRow>> {
        let row = sqlx::query(
            "UPDATE backup_runs SET state = $3, verified_at = now()
             WHERE id = $1 AND state = $2
             RETURNING id, state, file_path, bytes, sha256, started_at, created_at, verified_at,
                 failure",
        )
        .bind(id)
        .bind(from_state)
        .bind(to_state)
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(backup_run_row).transpose()
    }

    /// Moves the run `from_state` to `to_state` with the reason it failed.
    ///
    /// # Errors
    /// [`Error::Database`] or [`Error::Unreachable`] when the update fails.
    pub async fn mark_backup_failed(
        &self,
        id: Uuid,
        from_state: &str,
        to_state: &str,
        failure: &str,
    ) -> Result<Option<BackupRunRow>> {
        let row = sqlx::query(
            "UPDATE backup_runs SET state = $3, failure = $4
             WHERE id = $1 AND state = $2
             RETURNING id, state, file_path, bytes, sha256, started_at, created_at, verified_at,
                 failure",
        )
        .bind(id)
        .bind(from_state)
        .bind(to_state)
        .bind(failure)
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(backup_run_row).transpose()
    }
}
