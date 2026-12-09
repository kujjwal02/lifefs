//! `GET /tray/summary`: every server row the tray shows, one snapshot. The server reads each part
//! apart and answers why a part failed in its place, so one failed part costs only its own menu
//! section.

use serde::Deserialize;

use super::{FailedJob, RecentCalls, ServerClient, ServerError, recent_calls};
use crate::server_replies::{
    CallView, FailedJobsPart, GoogleAccountsView, GooglePart, JobView, LiveCallsPart,
    RecentCallsPart, SettingsPart, SourceHealthView, SourcesPart, TraySummaryView,
    WaitingRetryJobsPart,
};

/// Why the server could not read one part of the summary. The server log names the part and the
/// kind.
pub use crate::server_replies::TrayPartFailure as PartFailure;

impl PartFailure {
    /// A closed code for `error.kind`.
    #[must_use]
    pub const fn kind(self) -> &'static str {
        match self {
            Self::DatabaseUnreachable => "tray_summary.database_unreachable",
            Self::DatabaseFailed => "tray_summary.database_failed",
            Self::StoredValueUnreadable => "tray_summary.stored_value_unreadable",
            Self::SettingsUnreadable => "tray_summary.settings_unreadable",
            Self::GoogleSecretUnreadable => "tray_summary.google_secret_unreadable",
            Self::GoogleAccountsFailed => "tray_summary.google_accounts_failed",
        }
    }
}

/// One part of the summary: as read, or why the server could not read it.
pub type PartRead<T> = Result<T, PartFailure>;

/// One read of `GET /tray/summary`. The live calls go to `live_calls`, which hands them to the
/// capture as well; the menu rows go to the menu.
#[derive(Debug)]
pub struct TraySummary {
    pub live_calls: PartRead<Vec<CallView>>,
    /// The other parts, or why the rest of the reply did not parse.
    pub menu: Result<ServerMenuRows, ServerError>,
}

/// The server rows the menu shows beside the live calls, all from the same snapshot.
#[derive(Debug)]
pub struct ServerMenuRows {
    /// The server's `time_zone_in_effect`, unchecked: `shown_zone` checks it.
    pub time_zone_in_effect: PartRead<String>,
    pub recent: PartRead<RecentCalls>,
    pub failed_jobs: PartRead<Vec<FailedJob>>,
    pub waiting_retry_jobs: PartRead<Vec<JobView>>,
    pub sources: PartRead<Vec<SourceHealthView>>,
    pub google: PartRead<GoogleAccountsView>,
}

/// The summary's live calls alone. serde skips the other fields, so a value this app does not
/// know in another part cannot cost the capture its live calls.
#[derive(Deserialize)]
struct LiveCallsOnly {
    live_calls: LiveCallsPart,
}

/// A part as read, or its failure. typify writes one enum per part, each with these two variants.
macro_rules! part_read {
    ($part:expr, $kind:ident) => {
        match $part {
            $kind::Read(read) => Ok(read),
            $kind::Failed(failed) => Err(failed.kind),
        }
    };
}

impl ServerClient {
    /// `GET /tray/summary`, with the last `note_limit` notes kept. The live calls are read first
    /// and alone, so the rest of the reply failing to parse leaves them read.
    ///
    /// # Errors
    ///
    /// `ServerError` when the server cannot answer or its live calls do not parse.
    pub async fn tray_summary(&self, note_limit: u8) -> Result<TraySummary, ServerError> {
        let request = self.request(reqwest::Method::GET, "/tray/summary")?;
        let body = Self::read_body(Self::send(request).await?).await?;
        let live: LiveCallsOnly = Self::parse_reply(&body)?;
        let menu = Self::parse_reply::<TraySummaryView>(&body)
            .map(|summary| menu_rows_of(summary, note_limit));
        Ok(TraySummary {
            live_calls: part_read!(live.live_calls, LiveCallsPart),
            menu,
        })
    }
}

fn menu_rows_of(summary: TraySummaryView, note_limit: u8) -> ServerMenuRows {
    ServerMenuRows {
        time_zone_in_effect: part_read!(summary.settings, SettingsPart)
            .map(|settings| settings.time_zone_in_effect),
        recent: part_read!(summary.recent_calls, RecentCallsPart)
            .map(|calls| recent_calls::recent_of(calls, note_limit)),
        failed_jobs: part_read!(summary.failed_jobs, FailedJobsPart),
        waiting_retry_jobs: part_read!(summary.waiting_retry_jobs, WaitingRetryJobsPart),
        sources: part_read!(summary.sources, SourcesPart),
        google: part_read!(summary.google, GooglePart),
    }
}
