//! Calls for the tray and the inspector: live calls, recent calls with their note progress, a
//! call's transitions, and the tray's Stop. Each view is a projection of the stored `Call`.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use jiff::Timestamp;
use lifefs_core::{
    Call, CallEndReason, CallEvent, CallEventKind, CallState, MeetingId, ObservationId, SourceKind,
};
use serde::{Deserialize, Serialize};
use utoipa::openapi::{RefOr, Schema};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::{closed_set_schema, source_kind_schema};
use crate::api_error::{ApiError, ErrorCode, body_refused, query_refused};
use crate::app::AppState;
use crate::call_port::{
    CallId, CallRecord, CallTransitionRecord, NoteProgress, RecentCall, StoredNoteState,
    call_failure,
};

const DEFAULT_RECENT_LIMIT: u32 = 5;
const MAX_RECENT_LIMIT: u32 = 100;

fn call_state_schema() -> RefOr<Schema> {
    closed_set_schema::<CallState>()
}

fn call_end_reason_schema() -> RefOr<Schema> {
    closed_set_schema::<CallEndReason>()
}

fn call_event_kind_schema() -> RefOr<Schema> {
    closed_set_schema::<CallEventKind>()
}

/// Where a call is: core's `Call`, tagged by `state`.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CallStatus {
    /// A source reported the call open; no caption or roster line yet.
    Detected {
        last_heard_at: Timestamp,
    },
    Recording {
        last_heard_at: Timestamp,
    },
    /// Paused from the extension popup.
    Paused {
        last_heard_at: Timestamp,
    },
    Ended {
        #[schema(schema_with = call_end_reason_schema)]
        reason: CallEndReason,
        ended_at: Timestamp,
    },
}

impl From<&Call> for CallStatus {
    fn from(call: &Call) -> Self {
        match *call {
            Call::Detected { last_heard_at } => Self::Detected { last_heard_at },
            Call::Recording { last_heard_at } => Self::Recording { last_heard_at },
            Call::Paused { last_heard_at } => Self::Paused { last_heard_at },
            Call::Ended { reason, ended_at } => Self::Ended { reason, ended_at },
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CallView {
    pub id: Uuid,
    #[schema(schema_with = source_kind_schema)]
    pub source: SourceKind,
    /// The Meet title or the huddle channel. Absent when the source gave none.
    pub title: Option<String>,
    pub status: CallStatus,
    pub started_at: Timestamp,
    pub updated_at: Timestamp,
    /// The session linked to the call last: the Meet tab session or the huddle id.
    pub session_id: String,
    /// Every session still attached to the call. The tray relays a Stop to each, since two tabs
    /// on one meeting share a call.
    pub session_ids: Vec<String>,
    /// Observations stored for the call across its sessions.
    pub observation_count: u64,
}

impl From<&CallRecord> for CallView {
    fn from(record: &CallRecord) -> Self {
        Self {
            id: record.id.as_uuid(),
            source: record.source_kind,
            title: record.title.clone(),
            status: CallStatus::from(&record.call),
            started_at: record.started_at,
            updated_at: record.updated_at,
            session_id: record.session_id.clone(),
            session_ids: record.session_ids.clone(),
            observation_count: record.observation_count,
        }
    }
}

/// How far a call's note got: open, or one of the tray's seven note states.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NoteState {
    /// The call has not ended.
    CallOpen,
    /// Jobs are queued, running or waiting to retry.
    WritingNote,
    NoteReady,
    /// Under 3 caption segments, or a huddle under 120 s. No note follows.
    TooShort,
    /// Extraction failed; a partial note holds the transcript. The summary can be retried.
    SummaryFailed,
    /// A step before the note failed, so no note exists. The step can be retried.
    NoteFailed,
    /// A person cancelled a job of the meeting. Nothing runs, and new input queues nothing,
    /// until the job is retried.
    Cancelled,
    /// The newest render was refused: the owner edited sections it cannot place. A retry tries
    /// again keeping the edits; `POST /meetings/{meeting_id}/reprocess` with `discard_edits`
    /// overwrites them.
    EditsBlockNote,
}

impl From<NoteProgress> for NoteState {
    fn from(progress: NoteProgress) -> Self {
        match progress {
            NoteProgress::CallOpen => Self::CallOpen,
            NoteProgress::Note(StoredNoteState::WritingNote) => Self::WritingNote,
            NoteProgress::Note(StoredNoteState::NoteReady) => Self::NoteReady,
            NoteProgress::Note(StoredNoteState::TooShort) => Self::TooShort,
            NoteProgress::Note(StoredNoteState::SummaryFailed) => Self::SummaryFailed,
            NoteProgress::Note(StoredNoteState::NoteFailed) => Self::NoteFailed,
            NoteProgress::Note(StoredNoteState::Cancelled) => Self::Cancelled,
            NoteProgress::Note(StoredNoteState::EditsBlockNote) => Self::EditsBlockNote,
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RecentCallView {
    pub call: CallView,
    /// The meeting made when the call first ended.
    #[schema(value_type = Option<String>, format = Uuid)]
    pub meeting_id: Option<Uuid>,
    pub note: NoteState,
    /// The note file, when one exists.
    pub note_path: Option<String>,
    /// The job the tray's Retry sends to `POST /jobs/{id}/retry`, when the note state is
    /// `summary_failed`, `note_failed`, `cancelled` or `edits_block_note`.
    pub failed_job_id: Option<i64>,
}

impl From<&RecentCall> for RecentCallView {
    fn from(recent: &RecentCall) -> Self {
        Self {
            call: CallView::from(&recent.record),
            meeting_id: recent.meeting.map(MeetingId::as_uuid),
            note: NoteState::from(recent.note),
            note_path: recent.note_path.clone(),
            failed_job_id: recent.failed_job_id,
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CallTransitionView {
    pub at: Timestamp,
    #[schema(schema_with = call_state_schema)]
    pub from: CallState,
    #[schema(schema_with = call_state_schema)]
    pub to: CallState,
    #[schema(schema_with = call_event_kind_schema)]
    pub cause: CallEventKind,
    /// Core's `CallEvent` as stored. Holds times and closed codes, no content.
    #[schema(value_type = Object)]
    pub event: CallEvent,
    /// The observation that caused it. Absent for the idle sweep, Stop and a restart.
    #[schema(value_type = Option<String>, format = Uuid)]
    pub observation_id: Option<ObservationId>,
}

impl From<&CallTransitionRecord> for CallTransitionView {
    fn from(record: &CallTransitionRecord) -> Self {
        Self {
            at: record.at,
            from: record.from,
            to: record.to,
            cause: record.cause,
            event: record.event.clone(),
            observation_id: record.observation,
        }
    }
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct CallPath {
    pub call_id: Uuid,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RecentParams {
    /// Most calls, 1 to 100. Default 5, the tray's Last notes.
    pub limit: Option<u32>,
}

fn call_id(path: Result<Path<CallPath>, PathRejection>) -> Result<CallId, ApiError> {
    let Path(path) = path
        .map_err(|_rejected| ApiError::new(ErrorCode::InvalidParams, "call_id must be a UUID."))?;
    Ok(CallId::from_uuid(path.call_id))
}

/// Calls that have not ended, newest first.
#[utoipa::path(
    get,
    path = "/calls/live",
    tag = "calls",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Open calls", body = Vec<CallView>),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn live_calls(State(app): State<AppState>) -> Result<Json<Vec<CallView>>, ApiError> {
    let calls = app.calls.live_calls().await.map_err(call_failure)?;
    Ok(Json(calls.iter().map(CallView::from).collect()))
}

/// The newest calls with how far each note got.
#[utoipa::path(
    get,
    path = "/calls/recent",
    tag = "calls",
    security(("bearer" = [])),
    params(RecentParams),
    responses(
        (status = 200, description = "Newest first. An ended call whose meeting was deleted is left out", body = Vec<RecentCallView>),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 422, description = "The limit is outside 1 to 100", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn recent_calls(
    State(app): State<AppState>,
    params: Result<Query<RecentParams>, QueryRejection>,
) -> Result<Json<Vec<RecentCallView>>, ApiError> {
    let Query(params) = params.map_err(|rejection| query_refused(&rejection))?;
    let limit = params.limit.unwrap_or(DEFAULT_RECENT_LIMIT);
    if !(1..=MAX_RECENT_LIMIT).contains(&limit) {
        return Err(ApiError::new(
            ErrorCode::InvalidParams,
            format!("limit must be 1 to {MAX_RECENT_LIMIT}."),
        ));
    }
    let calls = app.calls.recent_calls(limit).await.map_err(call_failure)?;
    Ok(Json(calls.iter().map(RecentCallView::from).collect()))
}

/// Every state change of one call, oldest first.
#[utoipa::path(
    get,
    path = "/calls/{call_id}/transitions",
    tag = "calls",
    security(("bearer" = [])),
    params(CallPath),
    responses(
        (status = 200, description = "Oldest first", body = Vec<CallTransitionView>),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "No call has this id", body = ApiError),
        (status = 422, description = "call_id is not a UUID", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn call_transitions(
    State(app): State<AppState>,
    path: Result<Path<CallPath>, PathRejection>,
) -> Result<Json<Vec<CallTransitionView>>, ApiError> {
    let id = call_id(path)?;
    let transitions = app.calls.call_transitions(id).await.map_err(call_failure)?;
    Ok(Json(
        transitions.iter().map(CallTransitionView::from).collect(),
    ))
}

/// When the person pressed Stop.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StopCallBody {
    pub stopped_at: Timestamp,
}

/// A user Stop: ends the call with `user_stopped`, and each call a session of it is in now, as
/// after a split moved the live tab into the next meeting. A call that already ended for another
/// reason takes the Stop at its own end time (a drop end inside the rejoin window settles to the
/// Stop's time). A second Stop keeps the first Stop's time and stops only each next call, started
/// before the first Stop, that the first left running.
/// The note follows from the jobs. A later session of the same meeting opens a new call.
/// A body's `stopped_at` is the press time: the call ends there, capped at the server's clock and
/// floored at the call's start. With no body, the Stop takes the server's time.
#[utoipa::path(
    post,
    path = "/calls/{call_id}/stop",
    tag = "calls",
    security(("bearer" = [])),
    params(CallPath),
    request_body(content = Option<StopCallBody>, description = "The press time, when the caller knows it"),
    responses(
        (
            status = 200,
            description = "The stopped call, with every session the Stop ended",
            body = CallView
        ),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "No call has this id", body = ApiError),
        (status = 422, description = "call_id is not a UUID, or the body is not a StopCallBody", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn stop_call(
    State(app): State<AppState>,
    path: Result<Path<CallPath>, PathRejection>,
    body: Result<Option<Json<StopCallBody>>, JsonRejection>,
) -> Result<Json<CallView>, ApiError> {
    let id = call_id(path)?;
    let pressed_at = body
        .map_err(|rejection| body_refused(&rejection))?
        .map(|Json(body)| body.stopped_at);
    let record = app
        .calls
        .stop_call(id, pressed_at, &app.pipeline_version)
        .await
        .map_err(call_failure)?;
    Ok(Json(CallView::from(&record)))
}
