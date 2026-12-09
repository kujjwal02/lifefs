//! One reply for the desktop tray's poll. The tray used to call eight routes every 10 s, each in
//! its own transaction; this route reads every table in one snapshot and shapes each part with
//! the view of the route it replaces, so the two answers hold the same data.
//!
//! The Mac's own state is not here: its device pauses (decision 72) and the Chrome extension's
//! last hello live on the Mac, and the server is never told them.

use axum::Json;
use axum::extract::State;
use lifefs_settings::SettingsService;
use lifefs_store::{Store, TrayReadLimits};
use serde::Serialize;
use utoipa::ToSchema;

use super::calls::{CallView, RecentCallView};
use super::google_accounts::{GoogleAccountView, GoogleAccountsView};
use super::google_routes::accounts_failure;
use super::jobs::{JobView, job_view};
use super::owner_settings::{OwnerSettingsView, owner_view};
use super::settings::settings_failure;
use super::sources::{SourceHealthView, source_health};
use crate::api_error::ApiError;
use crate::app::AppState;
use crate::call_port::{CallStoreError, call_failure};
use crate::postgres_calls::with_desktop_sources;

/// The window the tray lists recent calls in. The menu takes its notes and its call meetings from
/// the same list.
const RECENT_CALL_LIMIT: u32 = 20;

/// The most jobs listed in each of the failed and the waiting-retry states.
const JOBS_PER_STATE_LIMIT: u32 = 200;

const READ_LIMITS: TrayReadLimits = TrayReadLimits {
    recent_calls: RECENT_CALL_LIMIT,
    jobs_per_state: JOBS_PER_STATE_LIMIT,
};

#[derive(Debug, Serialize, ToSchema)]
pub struct TraySummaryView {
    /// As `GET /settings`.
    pub settings: OwnerSettingsView,
    /// As `GET /calls/recent?limit=20`. The tray's notes and call meetings come from this list.
    pub recent_calls: Vec<RecentCallView>,
    /// As `GET /calls/live`.
    pub live_calls: Vec<CallView>,
    /// As `GET /jobs?state=failed&limit=200`.
    pub failed_jobs: Vec<JobView>,
    /// As `GET /jobs?state=waiting_retry&limit=200`.
    pub waiting_retry_jobs: Vec<JobView>,
    /// As `GET /sources/health`.
    pub sources: Vec<SourceHealthView>,
    /// As `GET /google/accounts`.
    pub google: GoogleAccountsView,
}

/// Everything the tray reads on a poll, from one database snapshot.
#[utoipa::path(
    get,
    path = "/tray/summary",
    tag = "tray",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The tray's poll", body = TraySummaryView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device scope", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn tray_summary(State(app): State<AppState>) -> Result<Json<TraySummaryView>, ApiError> {
    let rows = app
        .tray_store
        .tray_rows(READ_LIMITS)
        .await
        .map_err(|error| call_failure(CallStoreError::from(error)))?;
    let settings = SettingsService::<Store>::settings_of(rows.settings_row.clone())
        .map_err(|error| settings_failure(&error))?;
    let (accounts, drive_copy) = app.google.accounts_in(&rows).map_err(accounts_failure)?;
    Ok(Json(TraySummaryView {
        settings: owner_view(&settings),
        recent_calls: rows.recent_calls.iter().map(RecentCallView::from).collect(),
        live_calls: rows.live_calls.iter().map(CallView::from).collect(),
        failed_jobs: rows.failed_jobs.iter().map(job_view).collect(),
        waiting_retry_jobs: rows.waiting_retry_jobs.iter().map(job_view).collect(),
        sources: source_health(&with_desktop_sources(rows.source_connections)),
        google: GoogleAccountsView {
            accounts: accounts.into_iter().map(GoogleAccountView::from).collect(),
            drive_copy: drive_copy.into(),
        },
    }))
}
