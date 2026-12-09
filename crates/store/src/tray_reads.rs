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

/// Stored rows as read, before any view turns them into a reply.
#[derive(Debug)]
pub struct TrayRows {
    pub settings_row: Option<SettingsRow>,
    /// The sealed Google client secret, which says whether the OAuth client is complete.
    pub google_client_secret: Option<SealedSecret>,
    pub live_calls: Vec<CallRecord>,
    pub recent_calls: Vec<RecentCall>,
    pub failed_jobs: Vec<JobSummary>,
    pub waiting_retry_jobs: Vec<JobSummary>,
    pub source_connections: Vec<(ConnectionKey, StoredConnection)>,
    pub google_accounts: Vec<GoogleAccount>,
    pub google_drive_connections: Vec<(String, SourceConnection)>,
    pub drive_copy: DriveCopy,
}

impl Store {
    /// Every table the tray's poll reads, from one snapshot. The transaction is read-only and
    /// repeatable-read, so each query sees the same committed state.
    ///
    /// # Errors
    /// [`crate::Error::Invalid`] for a limit outside its range, [`crate::Error::Database`] or a
    /// stored-value error from any of the reads.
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
        Ok(TrayRows {
            settings_row: settings_row_in(connection).await?,
            google_client_secret: sealed_secret_in(connection, &SecretSlot::GoogleClientSecret)
                .await?,
            live_calls: call_reads::live(connection).await?,
            recent_calls: call_reads::recent(connection, limits.recent_calls).await?,
            failed_jobs: list_recent_jobs_in(connection, jobs_in(JobState::Failed)).await?,
            waiting_retry_jobs: list_recent_jobs_in(connection, jobs_in(JobState::WaitingRetry))
                .await?,
            source_connections: connections_in(connection).await?,
            google_accounts: google_accounts_in(connection).await?,
            google_drive_connections: google_drive_connections_in(connection).await?,
            drive_copy: drive_copy_in(connection).await?,
        })
    }
}
