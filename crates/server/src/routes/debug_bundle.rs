//! `GET /debug/bundle`: everything the inspector's debug bundle holds, in one read. Ids,
//! states, counts, times, transitions, fault kinds and the server's recent log lines. No
//! titles, session ids, accounts or error text: the folder is safe to attach to a report.

use std::path::Path;

use axum::Json;
use axum::extract::State;
use jiff::{SignedDuration, Timestamp};
use lifefs_core::{MeetingId, SourceKind};
use serde::Serialize;
use serde_json::{Map, Value};
use telemetry::Service;
use telemetry::parsed::Entry;
use telemetry::timeline::{Timeline, TimelineQuery};
use utoipa::ToSchema;
use uuid::Uuid;

use super::calls::{CallStatus, CallTransitionView, NoteState};
use super::jobs::{JobTransitionView, JobView, job_view, transition_view};
use super::source_kind_schema;
use super::sources::ConnectionStatus;
use crate::api_error::ApiError;
use crate::app::AppState;
use crate::job_port::{BundledCall, BundledJob, DebugSnapshot, job_failure};
use lifefs_server_config::LogsConfig;

/// The ended calls a bundle lists besides the open ones.
const RECENT_CALL_COUNT: u32 = 20;
/// How far back the server's log lines go.
const LOG_WINDOW: SignedDuration = SignedDuration::from_mins(30);
/// The newest log lines a bundle keeps.
const MAX_LOG_LINES: usize = 1000;

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct BundledCallView {
    pub id: Uuid,
    #[schema(schema_with = source_kind_schema)]
    pub source: SourceKind,
    pub status: CallStatus,
    pub started_at: Timestamp,
    pub updated_at: Timestamp,
    pub observation_count: u64,
    /// The meeting made when the call first ended.
    pub meeting_id: Option<Uuid>,
    pub note: NoteState,
    pub transitions: Vec<CallTransitionView>,
}

impl From<&BundledCall> for BundledCallView {
    fn from(bundled: &BundledCall) -> Self {
        let record = &bundled.call.record;
        Self {
            id: record.id.as_uuid(),
            source: record.source_kind,
            status: CallStatus::from(&record.call),
            started_at: record.started_at,
            updated_at: record.updated_at,
            observation_count: record.observation_count,
            meeting_id: bundled.call.meeting.map(MeetingId::as_uuid),
            note: NoteState::from(bundled.call.note),
            transitions: bundled
                .transitions
                .iter()
                .map(CallTransitionView::from)
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct BundledJobView {
    pub job: JobView,
    pub transitions: Vec<JobTransitionView>,
}

impl From<&BundledJob> for BundledJobView {
    fn from(bundled: &BundledJob) -> Self {
        Self {
            job: job_view(&bundled.job),
            transitions: bundled.transitions.iter().map(transition_view).collect(),
        }
    }
}

/// One source connection's state. The account is left out: it is an email.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct BundledSourceView {
    #[schema(schema_with = source_kind_schema)]
    pub source: SourceKind,
    pub status: ConnectionStatus,
}

/// One server log line. Its attributes passed the telemetry registry when it was written, so
/// they hold no content.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ServerLogLineView {
    pub at: Timestamp,
    /// `TRACE` to `FATAL`.
    pub severity: &'static str,
    pub body: String,
    #[schema(value_type = Object)]
    pub attributes: Map<String, Value>,
}

/// The server's log lines of the last 30 min, by where the server keeps its log.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(tag = "kept", rename_all = "snake_case")]
pub enum ServerLogView {
    /// The server logs to stderr, so it has no lines to read back.
    Stderr,
    /// The newest 1000 lines at most, oldest first. `skipped_line_count` lines were not in the
    /// telemetry format.
    DailyFiles {
        lines: Vec<ServerLogLineView>,
        skipped_line_count: u64,
    },
    /// The log folder could not be read. The server log has the error kind.
    Unreadable,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DebugBundleView {
    pub generated_at: Timestamp,
    /// Every open call and the 20 newest ended ones, newest first.
    pub calls: Vec<BundledCallView>,
    /// Jobs queued, leased, waiting or failed, and every job of a listed call's meeting.
    pub jobs: Vec<BundledJobView>,
    pub sources: Vec<BundledSourceView>,
    pub server_log: ServerLogView,
}

fn bundle_view(snapshot: &DebugSnapshot, server_log: ServerLogView) -> DebugBundleView {
    DebugBundleView {
        generated_at: Timestamp::now(),
        calls: snapshot.calls.iter().map(BundledCallView::from).collect(),
        jobs: snapshot.jobs.iter().map(BundledJobView::from).collect(),
        sources: snapshot
            .sources
            .iter()
            .map(|(source, connection)| BundledSourceView {
                source: *source,
                status: ConnectionStatus::from(*connection),
            })
            .collect(),
        server_log,
    }
}

fn read_server_log(dir: &Path, until: Timestamp) -> ServerLogView {
    let query = TimelineQuery {
        services: vec![Service::Server],
        since: until - LOG_WINDOW,
        until,
        trace_id: None,
    };
    let Ok(timeline) = Timeline::read_log_dir(dir, &query) else {
        tracing::warn!(
            error.kind = "log_dir_unreadable",
            "debug bundle log read failed"
        );
        return ServerLogView::Unreadable;
    };
    let mut lines: Vec<ServerLogLineView> = timeline
        .lines
        .into_iter()
        .filter_map(|line| match line.entry {
            Entry::Log(log) => Some(ServerLogLineView {
                at: line.at,
                severity: log.severity.text(),
                body: log.body,
                attributes: log.attributes,
            }),
            Entry::Resource(_)
            | Entry::Dump { .. }
            | Entry::Span(_)
            | Entry::Metric(_)
            | Entry::Env(_) => None,
        })
        .collect();
    lines.drain(..lines.len().saturating_sub(MAX_LOG_LINES));
    ServerLogView::DailyFiles {
        lines,
        skipped_line_count: u64::try_from(timeline.skipped_line_count).unwrap_or(u64::MAX),
    }
}

async fn server_log(logs: &LogsConfig) -> ServerLogView {
    match logs {
        LogsConfig::Stderr => ServerLogView::Stderr,
        LogsConfig::DailyFiles { dir } => {
            let dir = dir.clone();
            let until = Timestamp::now();
            tokio::task::spawn_blocking(move || read_server_log(&dir, until))
                .await
                .unwrap_or(ServerLogView::Unreadable)
        }
    }
}

/// The inspector's debug bundle: open and recent calls, the jobs worth a look, every
/// transition of both, each source's state and the server's recent log lines. One database
/// snapshot, so the parts agree.
#[utoipa::path(
    get,
    path = "/debug/bundle",
    tag = "debug",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The bundle", body = DebugBundleView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token is not a device or admin token", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn debug_bundle(State(app): State<AppState>) -> Result<Json<DebugBundleView>, ApiError> {
    let snapshot = app
        .jobs
        .debug_snapshot(RECENT_CALL_COUNT)
        .await
        .map_err(job_failure)?;
    let server_log = server_log(&app.logs).await;
    Ok(Json(bundle_view(&snapshot, server_log)))
}
