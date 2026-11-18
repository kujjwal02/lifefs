//! `GET /debug/journey/{subject}`: what `lifefs debug journey` prints, as JSON, for the
//! inspector's Copy journey button. Counts, ids, states and times only.

use axum::Json;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use jiff::Timestamp;
use lifefs_core::{InputRevision, MeetingId, SourceKind};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::jobs::{JobTransitionView, JobView, job_view, transition_view};
use super::source_kind_schema;
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::job_port::{Journey, JourneySubject, job_failure};

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct JourneyKey {
    /// A meeting id (uuid) or a call id.
    pub subject: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct JourneyMeetingView {
    #[schema(value_type = String, format = Uuid)]
    pub id: MeetingId,
    pub started_at: Timestamp,
    #[schema(value_type = i64)]
    pub input_revision: InputRevision,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct JourneySourceView {
    #[schema(schema_with = source_kind_schema)]
    pub source: SourceKind,
    pub line_count: u64,
    pub first_observed_at: Timestamp,
    pub last_observed_at: Timestamp,
    pub first_received_at: Timestamp,
    pub last_received_at: Timestamp,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct JourneyJobView {
    pub job: JobView,
    pub transitions: Vec<JobTransitionView>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct JourneyView {
    pub call_id: String,
    pub meetings: Vec<JourneyMeetingView>,
    pub observed: Vec<JourneySourceView>,
    pub jobs: Vec<JourneyJobView>,
}

fn journey_view(journey: &Journey) -> JourneyView {
    JourneyView {
        call_id: journey.stream_key.clone(),
        meetings: journey
            .meetings
            .iter()
            .map(|meeting| JourneyMeetingView {
                id: meeting.id,
                started_at: meeting.started_at,
                input_revision: meeting.input_revision,
            })
            .collect(),
        observed: journey
            .observations
            .iter()
            .map(|source| JourneySourceView {
                source: source.source_kind,
                line_count: source.count,
                first_observed_at: source.first_observed_at,
                last_observed_at: source.last_observed_at,
                first_received_at: source.first_received_at,
                last_received_at: source.last_received_at,
            })
            .collect(),
        jobs: journey
            .jobs
            .iter()
            .map(|entry| JourneyJobView {
                job: job_view(&entry.job),
                transitions: entry.transitions.iter().map(transition_view).collect(),
            })
            .collect(),
    }
}

/// A call's meetings, its observations per source and each job with its transitions.
#[utoipa::path(
    get,
    path = "/debug/journey/{subject}",
    tag = "debug",
    security(("bearer" = [])),
    params(JourneyKey),
    responses(
        (status = 200, description = "The journey", body = JourneyView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no read scope", body = ApiError),
        (status = 404, description = "The meeting id is unknown", body = ApiError),
        (status = 422, description = "The subject is empty or has control characters", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn journey(
    State(app): State<AppState>,
    path: Result<Path<JourneyKey>, PathRejection>,
) -> Result<Json<JourneyView>, ApiError> {
    let Path(key) =
        path.map_err(|rejection| ApiError::new(ErrorCode::InvalidParams, rejection.body_text()))?;
    let subject = match key.subject.parse::<MeetingId>() {
        Ok(meeting) => JourneySubject::Meeting(meeting),
        Err(_) if key.subject.is_empty() || key.subject.chars().any(char::is_control) => {
            return Err(ApiError::new(
                ErrorCode::InvalidParams,
                "subject must be a meeting id or a call id with no control characters.",
            ));
        }
        Err(_) => JourneySubject::Call(key.subject),
    };
    let journey = app.jobs.journey(&subject).await.map_err(job_failure)?;
    Ok(Json(journey_view(&journey)))
}
