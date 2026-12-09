//! One reply for the desktop tray's poll. The tray used to call eight routes every 10 s, each in
//! its own transaction; this route reads every table in one snapshot and shapes each part with
//! the view of the route it replaces, so the two answers hold the same data.
//!
//! Each part is its own result: a part that cannot be read fails alone, so the live calls, which
//! the Mac stops its capture from, still arrive when the Google secret or the settings row fails.
//!
//! The Mac's own state is not here: its device pauses (decision 72) and the Chrome extension's
//! last hello live on the Mac, and the server is never told them.

use axum::Json;
use axum::extract::State;
use lifefs_google_accounts::AccountsError;
use lifefs_settings::{Settings, SettingsService};
use lifefs_store::{Error as StoreReadError, GoogleRows, Store, TrayRead, TrayReadLimits};
use serde::Serialize;
use utoipa::ToSchema;

use super::calls::{CallView, RecentCallView};
use super::google_accounts::{GoogleAccountView, GoogleAccountsView};
use super::jobs::{JobView, job_view};
use super::owner_settings::{OwnerSettingsView, owner_view};
use super::sources::{SourceHealthView, source_health};
use crate::api_error::ApiError;
use crate::app::AppState;
use crate::call_port::{CallStoreError, ConnectionKey, StoredConnection, call_failure};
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
    /// As `GET /calls/live`. Read first, so it depends on no other part.
    pub live_calls: LiveCallsPart,
    /// As `GET /settings`.
    pub settings: SettingsPart,
    /// As `GET /calls/recent?limit=20`. The tray's notes and call meetings come from this list.
    pub recent_calls: RecentCallsPart,
    /// As `GET /jobs?state=failed&limit=200`.
    pub failed_jobs: FailedJobsPart,
    /// As `GET /jobs?state=waiting_retry&limit=200`.
    pub waiting_retry_jobs: WaitingRetryJobsPart,
    /// As `GET /sources/health`.
    pub sources: SourcesPart,
    /// As `GET /google/accounts`. It needs the settings and the source connections, so it fails
    /// with either of them.
    pub google: GooglePart,
}

/// One enum per part, not a generic one: utoipa inlines a generic's payload schema, and the
/// desktop's typify types then would not be the `CallView` and the other views it reads.
macro_rules! tray_part_enum {
    ($name:ident, $payload:ty) => {
        /// One part of the tray's poll: the part as read, or why it could not be read.
        #[derive(Debug, Serialize, ToSchema)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            Read($payload),
            Failed(TrayPartFailedView),
        }

        impl From<Result<$payload, TrayPartFailure>> for $name {
            fn from(read: Result<$payload, TrayPartFailure>) -> Self {
                match read {
                    Ok(part) => Self::Read(part),
                    Err(kind) => Self::Failed(TrayPartFailedView { kind }),
                }
            }
        }
    };
}

tray_part_enum!(LiveCallsPart, Vec<CallView>);
tray_part_enum!(SettingsPart, OwnerSettingsView);
tray_part_enum!(RecentCallsPart, Vec<RecentCallView>);
tray_part_enum!(FailedJobsPart, Vec<JobView>);
tray_part_enum!(WaitingRetryJobsPart, Vec<JobView>);
tray_part_enum!(SourcesPart, Vec<SourceHealthView>);
tray_part_enum!(GooglePart, GoogleAccountsView);

#[derive(Debug, Serialize, ToSchema)]
pub struct TrayPartFailedView {
    pub kind: TrayPartFailure,
}

/// Why one part of the tray's poll could not be read. The server log has the part and the kind.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrayPartFailure {
    /// The database stopped serving during the read.
    DatabaseUnreachable,
    /// The database failed the read.
    DatabaseFailed,
    /// A stored row does not read in this build, such as a state name it does not know.
    StoredValueUnreadable,
    /// The stored settings row does not parse.
    SettingsUnreadable,
    /// The sealed Google client secret does not open, as when the key file changed.
    GoogleSecretUnreadable,
    /// The Google accounts service failed in another way.
    GoogleAccountsFailed,
}

impl TrayPartFailure {
    /// The `error.type` log value.
    const fn kind(self) -> &'static str {
        match self {
            Self::DatabaseUnreachable => "database_unreachable",
            Self::DatabaseFailed => "database_failed",
            Self::StoredValueUnreadable => "stored_value_unreadable",
            Self::SettingsUnreadable => "settings_unreadable",
            Self::GoogleSecretUnreadable => "google_secret_unreadable",
            Self::GoogleAccountsFailed => "google_accounts_failed",
        }
    }

    const fn of_store(error: &StoreReadError) -> Self {
        match error {
            StoreReadError::Unreachable(_) => Self::DatabaseUnreachable,
            StoreReadError::StoredVariant(_)
            | StoreReadError::StoredPipelineVersion(_)
            | StoreReadError::Corrupt { .. }
            | StoreReadError::UnknownLineType(_)
            | StoreReadError::Json(_)
            | StoreReadError::TimeRange { .. } => Self::StoredValueUnreadable,
            StoreReadError::Settings(_) => Self::SettingsUnreadable,
            StoreReadError::Database(_)
            | StoreReadError::Migrate(_)
            | StoreReadError::LeaseLost
            | StoreReadError::Transition(_)
            | StoreReadError::JobNotFound(_)
            | StoreReadError::MeetingNotFound(_)
            | StoreReadError::CallNotFound(_)
            | StoreReadError::CallTransition(_)
            | StoreReadError::CallMediaTransition(_)
            | StoreReadError::Invalid { .. }
            | StoreReadError::ImportedSecretConflict { .. } => Self::DatabaseFailed,
        }
    }

    const fn of_accounts(error: &AccountsError) -> Self {
        match error {
            AccountsError::Settings(_) => Self::GoogleSecretUnreadable,
            AccountsError::Store(error) => Self::of_store(error),
            AccountsError::ClientNotSet
            | AccountsError::Client(_)
            | AccountsError::Listen
            | AccountsError::ClientChanged
            | AccountsError::NotAnEmail => Self::GoogleAccountsFailed,
        }
    }
}

/// A part of the reply, named in its failure log line.
#[derive(Debug, Clone, Copy)]
enum TrayPartName {
    LiveCalls,
    Settings,
    RecentCalls,
    FailedJobs,
    WaitingRetryJobs,
    Sources,
    Google,
}

impl TrayPartName {
    /// The `error.kind` log value of this part's failure.
    const fn failed_kind(self) -> &'static str {
        match self {
            Self::LiveCalls => "tray_summary.live_calls_failed",
            Self::Settings => "tray_summary.settings_failed",
            Self::RecentCalls => "tray_summary.recent_calls_failed",
            Self::FailedJobs => "tray_summary.failed_jobs_failed",
            Self::WaitingRetryJobs => "tray_summary.waiting_retry_jobs_failed",
            Self::Sources => "tray_summary.sources_failed",
            Self::Google => "tray_summary.google_failed",
        }
    }
}

/// Logs a failed part once, and shapes it for the reply.
fn tray_part<T, Part: From<Result<T, TrayPartFailure>>>(
    name: TrayPartName,
    read: Result<T, TrayPartFailure>,
) -> Part {
    if let Err(failure) = &read {
        tracing::warn!(
            error.kind = name.failed_kind(),
            error.type = failure.kind(),
            "tray summary part failed"
        );
    }
    Part::from(read)
}

fn stored<T>(read: TrayRead<T>) -> Result<T, TrayPartFailure> {
    read.map_err(|error| TrayPartFailure::of_store(&error))
}

/// Everything the tray reads on a poll, from one database snapshot. Each part is read or failed
/// on its own; the route fails whole only when the snapshot cannot start.
#[utoipa::path(
    get,
    path = "/tray/summary",
    tag = "tray",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The tray's poll, each part read or failed", body = TraySummaryView),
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
    let settings = stored(rows.settings_row).and_then(|row| {
        SettingsService::<Store>::settings_of(row).map_err(|_| TrayPartFailure::SettingsUnreadable)
    });
    let source_connections = stored(rows.source_connections);
    let google = google_part(&app, &settings, &source_connections, rows.google);
    Ok(Json(TraySummaryView {
        live_calls: tray_part(
            TrayPartName::LiveCalls,
            stored(rows.live_calls).map(|calls| calls.iter().map(CallView::from).collect()),
        ),
        settings: tray_part(
            TrayPartName::Settings,
            settings
                .as_ref()
                .map(owner_view)
                .map_err(|failure| *failure),
        ),
        recent_calls: tray_part(
            TrayPartName::RecentCalls,
            stored(rows.recent_calls).map(|calls| calls.iter().map(RecentCallView::from).collect()),
        ),
        failed_jobs: tray_part(
            TrayPartName::FailedJobs,
            stored(rows.failed_jobs).map(|jobs| jobs.iter().map(job_view).collect()),
        ),
        waiting_retry_jobs: tray_part(
            TrayPartName::WaitingRetryJobs,
            stored(rows.waiting_retry_jobs).map(|jobs| jobs.iter().map(job_view).collect()),
        ),
        sources: tray_part(
            TrayPartName::Sources,
            source_connections.map(|connections| source_health(&with_desktop_sources(connections))),
        ),
        google: tray_part(TrayPartName::Google, google),
    }))
}

fn google_part(
    app: &AppState,
    settings: &Result<Settings, TrayPartFailure>,
    source_connections: &Result<Vec<(ConnectionKey, StoredConnection)>, TrayPartFailure>,
    google: TrayRead<GoogleRows>,
) -> Result<GoogleAccountsView, TrayPartFailure> {
    let settings = settings.as_ref().map_err(|failure| *failure)?;
    let source_connections = source_connections.as_ref().map_err(|failure| *failure)?;
    let google = stored(google)?;
    let (accounts, drive_copy) = app
        .google
        .accounts_in(settings, source_connections, &google)
        .map_err(|error| TrayPartFailure::of_accounts(&error))?;
    Ok(GoogleAccountsView {
        accounts: accounts.into_iter().map(GoogleAccountView::from).collect(),
        drive_copy: drive_copy.into(),
    })
}
