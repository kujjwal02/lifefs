//! The rows the desktop tray's poll needs, read in one transaction so the menu never shows a
//! failed job for a meeting whose call it does not list, or a Google account beside a stale
//! calendar connection. Each read is the same query the matching route runs alone.

use lifefs_core::{DriveCopy, JobState, SourceConnection};
use lifefs_settings::{SealedSecret, SecretSlot, SettingsRow};
use lifefs_source_sdk::{ConnectionKey, StoredConnection};

use crate::calls::read as call_reads;
use crate::google_accounts::drive_connection::google_drive_connections_in;
use crate::google_accounts::{GoogleAccount, drive_copy_in, google_accounts_in};
use crate::jobs::recent::list_recent_jobs_in;
use crate::settings::{sealed_secret_in, settings_row_in};
use crate::sources::connections_in;
use crate::{CallRecord, JobFilter, JobSummary, RecentCall, Result, Store};

/// What the tray reads on a poll, with the limits it asks for.
#[derive(Debug, Clone, Copy)]
pub struct TrayReadLimits {
    /// How many recent calls to list, 1 to 100.
    pub recent_calls: u32,
    /// How many jobs to list for each of the failed and the waiting states, 1 to 1000.
    pub jobs_per_state: u32,
}

/// One part's rows, or the store error that kept it from being read.
pub type TrayRead<T> = Result<T>;

/// Stored rows as read, before any view turns them into a reply. Each part holds its own
/// result, so a row one part cannot read costs only that part.
#[derive(Debug)]
pub struct TrayRows {
    pub live_calls: TrayRead<Vec<CallRecord>>,
    pub settings_row: TrayRead<Option<SettingsRow>>,
    pub recent_calls: TrayRead<Vec<RecentCall>>,
    pub failed_jobs: TrayRead<Vec<JobSummary>>,
    pub waiting_retry_jobs: TrayRead<Vec<JobSummary>>,
    pub source_connections: TrayRead<Vec<(ConnectionKey, StoredConnection)>>,
    pub google: TrayRead<GoogleRows>,
}

/// The rows only the Google accounts part reads.
#[derive(Debug)]
pub struct GoogleRows {
    /// The sealed Google client secret, which says whether the OAuth client is complete.
    pub client_secret: Option<SealedSecret>,
    pub accounts: Vec<GoogleAccount>,
    pub drive_connections: Vec<(String, SourceConnection)>,
    pub drive_copy: DriveCopy,
}

impl Store {
    /// Every table the tray's poll reads, from one snapshot. The transaction is read-only and
    /// repeatable-read, so each query sees the same committed state.
    ///
    /// # Errors
    /// [`crate::Error::Database`] or [`crate::Error::Unreachable`] when the transaction cannot
    /// start. A part that fails after the start, such as on a limit outside its range, holds its
    /// error in its own field.
    pub async fn tray_rows(&self, limits: TrayReadLimits) -> Result<TrayRows> {
        let mut transaction = self.pool.begin().await?;
        // Must run before the first query: Postgres fixes the snapshot at that query.
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *transaction)
            .await?;
        let connection = &mut *transaction;
        let jobs_in = |state| JobFilter {
            state: Some(state),
            kind: None,
            limit: limits.jobs_per_state,
        };
        // A statement error aborts the transaction, so every later read fails too. The live
        // calls go first: the Mac stops its capture from them, so they depend on no other read.
        let live_calls = call_reads::live(connection).await;
        Ok(TrayRows {
            live_calls,
            settings_row: settings_row_in(connection).await,
            recent_calls: call_reads::recent(connection, limits.recent_calls).await,
            failed_jobs: list_recent_jobs_in(connection, jobs_in(JobState::Failed)).await,
            waiting_retry_jobs: list_recent_jobs_in(connection, jobs_in(JobState::WaitingRetry))
                .await,
            source_connections: connections_in(connection).await,
            google: google_rows_in(connection).await,
        })
    }
}

async fn google_rows_in(connection: &mut sqlx::PgConnection) -> Result<GoogleRows> {
    Ok(GoogleRows {
        client_secret: sealed_secret_in(connection, &SecretSlot::GoogleClientSecret).await?,
        accounts: google_accounts_in(connection).await?,
        drive_connections: google_drive_connections_in(connection).await?,
        drive_copy: drive_copy_in(connection).await?,
    })
}
