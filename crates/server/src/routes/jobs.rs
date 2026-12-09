//! The job routes the dev inspector reads and its retry button: `GET /jobs`,
//! `GET /jobs/{job_id}/transitions` and `POST /jobs/{job_id}/retry`. Replies carry ids, states
//! and failure kinds only. A job's last error text is never sent: it may quote content.

use axum::Json;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use jiff::Timestamp;
use lifefs_core::{
    ClosedSet, FailureCause, FailureKind, Job, JobId, JobKind, JobState, MeetingId, RetryCounts,
    VariantArray,
};
use serde::{Deserialize, Serialize};
use utoipa::openapi::schema::{ObjectBuilder, SchemaType, Type};
use utoipa::openapi::{RefOr, Schema};
use utoipa::{IntoParams, ToSchema};

use super::closed_set_schema;
use crate::api_error::{ApiError, ErrorCode, path_refused, query_refused};
use crate::app::AppState;
use crate::job_port::{JobChange, JobFilter, JobSummary, JobTransition, job_failure};

const DEFAULT_LIMIT: u16 = 200;
const MAX_LIMIT: u16 = 1000;

fn job_state_schema() -> RefOr<Schema> {
    closed_set_schema::<JobState>()
}

fn job_kind_schema() -> RefOr<Schema> {
    closed_set_schema::<JobKind>()
}

fn failure_cause_schema() -> RefOr<Schema> {
    let names = FailureCause::VARIANTS
        .iter()
        .map(|variant| serde_json::Value::from(variant.as_str()));
    ObjectBuilder::new()
        .schema_type(SchemaType::from_iter([Type::String, Type::Null]))
        .description(Some("Set while the state is `failed`."))
        .enum_values(Some(names.chain([serde_json::Value::Null])))
        .build()
        .into()
}

/// Serde writes `null` for a job that has not failed, so the field is always present.
fn failure_kind_schema() -> RefOr<Schema> {
    let names = FailureKind::VARIANTS
        .iter()
        .map(|variant| serde_json::Value::from(variant.as_str()));
    ObjectBuilder::new()
        .schema_type(SchemaType::from_iter([Type::String, Type::Null]))
        .description(Some("Set while the state is `failed`."))
        .enum_values(Some(names.chain([serde_json::Value::Null])))
        .build()
        .into()
}

fn job_event_schema() -> RefOr<Schema> {
    closed_set_schema::<lifefs_core::JobEventKind>()
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct JobListParams {
    /// Only jobs in this state: `queued`, `leased`, `waiting_retry`, `succeeded`, `failed` or
    /// `cancelled`.
    pub state: Option<String>,
    /// Only jobs of this step: `transcribe`, `match_calendar`, `extract` or `render_note`.
    pub kind: Option<String>,
    /// Most jobs, 1 to 1000. Default 200.
    pub limit: Option<u16>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct JobKey {
    /// The job's number.
    pub job_id: i64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct JobView {
    pub id: i64,
    #[schema(value_type = String, format = Uuid)]
    pub meeting_id: MeetingId,
    #[schema(schema_with = job_kind_schema)]
    pub kind: JobKind,
    #[schema(schema_with = job_state_schema)]
    pub state: JobState,
    /// Runs started and failed so far: every retry counter added up.
    pub attempts: u32,
    pub input_revision: i64,
    /// Set while the state is `failed`.
    #[schema(schema_with = failure_kind_schema, required = true)]
    pub failure_kind: Option<FailureKind>,
    /// Set while the state is `failed`. `edits_refused` means the owner's edits refused the note
    /// write: the job needs the owner, and no fault happened.
    #[schema(schema_with = failure_cause_schema, required = true)]
    pub failure_cause: Option<FailureCause>,
    /// When a waiting job runs again, UTC.
    #[schema(required = true)]
    pub due_at: Option<Timestamp>,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct JobTransitionView {
    pub at: Timestamp,
    #[schema(schema_with = job_state_schema)]
    pub from: JobState,
    #[schema(schema_with = job_state_schema)]
    pub to: JobState,
    #[schema(schema_with = job_event_schema)]
    pub cause: lifefs_core::JobEventKind,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct JobRetryView {
    pub job: JobView,
    #[schema(schema_with = job_state_schema)]
    pub was: JobState,
}

pub(super) fn attempts(counts: &RetryCounts) -> u32 {
    counts
        .transient
        .saturating_add(counts.network)
        .saturating_add(counts.resource_held)
        .saturating_add(counts.out_of_run_time)
        .saturating_add(counts.lease_expiries)
}

pub(super) fn job_view(summary: &JobSummary) -> JobView {
    let state = &summary.progress.state;
    JobView {
        id: summary.job.as_i64(),
        meeting_id: summary.meeting,
        kind: summary.kind,
        state: state.kind(),
        attempts: attempts(&summary.progress.retry_counts),
        input_revision: summary.progress.input_revision.as_i64(),
        failure_kind: match state {
            Job::Failed { kind, .. } => Some(*kind),
            Job::Queued
            | Job::Leased { .. }
            | Job::WaitingRetry { .. }
            | Job::Succeeded
            | Job::Cancelled => None,
        },
        failure_cause: match state {
            Job::Failed { .. } => summary.failure_cause,
            Job::Queued
            | Job::Leased { .. }
            | Job::WaitingRetry { .. }
            | Job::Succeeded
            | Job::Cancelled => None,
        },
        due_at: match state {
            Job::WaitingRetry { due_at, .. } => Some(*due_at),
            Job::Queued
            | Job::Leased { .. }
            | Job::Succeeded
            | Job::Failed { .. }
            | Job::Cancelled => None,
        },
        updated_at: summary.updated_at,
    }
}

pub(super) fn transition_view(transition: &JobTransition) -> JobTransitionView {
    JobTransitionView {
        at: transition.at,
        from: transition.from,
        to: transition.to,
        cause: transition.cause,
    }
}

fn parse_filter(params: JobListParams) -> Result<JobFilter, ApiError> {
    let invalid = |reason: String| ApiError::new(ErrorCode::InvalidParams, reason);
    let state = params
        .state
        .map(|text| text.parse::<JobState>().map_err(|e| invalid(e.to_string())))
        .transpose()?;
    let kind = params
        .kind
        .map(|text| text.parse::<JobKind>().map_err(|e| invalid(e.to_string())))
        .transpose()?;
    let limit = params.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(invalid(format!("limit must be 1 to {MAX_LIMIT}.")));
    }
    Ok(JobFilter {
        state,
        kind,
        limit: u32::from(limit),
    })
}

fn job_id(path: Result<Path<JobKey>, PathRejection>) -> Result<JobId, ApiError> {
    let Path(key) = path.map_err(|rejection| path_refused(&rejection))?;
    Ok(JobId::from_i64(key.job_id))
}

/// Jobs with their state, attempts and failure kind, the most recently changed first.
#[utoipa::path(
    get,
    path = "/jobs",
    tag = "jobs",
    security(("bearer" = [])),
    params(JobListParams),
    responses(
        (status = 200, description = "Jobs", body = Vec<JobView>),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no read scope", body = ApiError),
        (status = 422, description = "A parameter is invalid", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn list_jobs(
    State(app): State<AppState>,
    query: Result<Query<JobListParams>, QueryRejection>,
) -> Result<Json<Vec<JobView>>, ApiError> {
    let Query(params) = query.map_err(|rejection| query_refused(&rejection))?;
    let jobs = app
        .jobs
        .list_jobs(parse_filter(params)?)
        .await
        .map_err(job_failure)?;
    Ok(Json(jobs.iter().map(job_view).collect()))
}

/// Every transition of one job, oldest first.
#[utoipa::path(
    get,
    path = "/jobs/{job_id}/transitions",
    tag = "jobs",
    security(("bearer" = [])),
    params(JobKey),
    responses(
        (status = 200, description = "Transitions", body = Vec<JobTransitionView>),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no read scope", body = ApiError),
        (status = 404, description = "No job has this id", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn job_transitions(
    State(app): State<AppState>,
    path: Result<Path<JobKey>, PathRejection>,
) -> Result<Json<Vec<JobTransitionView>>, ApiError> {
    let transitions = app
        .jobs
        .job_transitions(job_id(path)?)
        .await
        .map_err(job_failure)?;
    Ok(Json(transitions.iter().map(transition_view).collect()))
}

/// Moves a failed or cancelled job to queued through the same `ManualRetry` event as `lifefs retry`.
/// A cancelled job whose meeting got new input while it was held restarts the meeting's chain on
/// the newest input instead; the reply then shows the job still cancelled until the chain reaches
/// its step.
#[utoipa::path(
    post,
    path = "/jobs/{job_id}/retry",
    tag = "jobs",
    security(("bearer" = [])),
    params(JobKey),
    responses(
        (status = 200, description = "The job after the retry", body = JobRetryView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device scope", body = ApiError),
        (status = 404, description = "No job has this id", body = ApiError),
        (status = 409, description = "The job has neither failed nor been cancelled", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn retry_job(
    State(app): State<AppState>,
    path: Result<Path<JobKey>, PathRejection>,
) -> Result<Json<JobRetryView>, ApiError> {
    let id = job_id(path)?;
    let JobChange { before, .. } = app.jobs.retry_job(id).await.map_err(job_failure)?;
    let summary = app.jobs.job(id).await.map_err(job_failure)?;
    Ok(Json(JobRetryView {
        job: job_view(&summary),
        was: before.state.kind(),
    }))
}
