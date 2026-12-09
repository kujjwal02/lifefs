//! `POST /meetings/{meeting_id}/reprocess`: extraction and render again on the meeting's current
//! input, the run `lifefs reprocess` makes. The tray's "Overwrite my edits" sends
//! `discard_edits: true` for a note whose render the owner's edits refused (decision 141).

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use lifefs_core::StepFailure;
use lifefs_meetings::{EditPolicy, ReprocessError, ReprocessScope, StepFault};
use serde::Deserialize;
use utoipa::ToSchema;

use super::meetings::{MeetingKey, invalid, meeting_id, no_such_meeting};
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::guard::store_failure;
use crate::store_port::StoreError;

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MeetingReprocess {
    /// Replace the note file with the new render, also where the owner edited it by hand.
    /// Corrections made in the lifefs editor are applied again; a file lifefs did not write is
    /// never replaced. `true` is refused unless the newest render on the meeting's current
    /// input was refused for the owner's edits (decision 141). `false` keeps the owner's edits
    /// and refuses the write as a render does.
    pub discard_edits: bool,
}

/// Runs extraction and render again on the meeting's current input. A stored extraction of an
/// equal transcript is reused. A failed extraction still writes the transcript-only note, and
/// the note state then reads `summary_failed`.
#[utoipa::path(
    post,
    path = "/meetings/{meeting_id}/reprocess",
    tag = "meetings",
    security(("bearer" = [])),
    params(MeetingKey),
    request_body = MeetingReprocess,
    responses(
        (status = 204, description = "The note is written"),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device scope", body = ApiError),
        (status = 404, description = "No such meeting, or it is deleted", body = ApiError),
        (status = 409, description = "A job or another reprocess of the meeting runs, the input changed, there is no \
            transcript or notes folder, the owner's edits refused the write, or `discard_edits` \
            targets a note whose newest render was not refused for edits", body = ApiError),
        (status = 422, description = "The body is invalid", body = ApiError),
        (status = 500, description = "The render failed in a way only a code change fixes", body = ApiError),
        (status = 503, description = "The database or the note folder failed; try again", body = ApiError),
    )
)]
pub async fn reprocess_meeting(
    State(app): State<AppState>,
    path: Result<Path<MeetingKey>, PathRejection>,
    body: Result<Json<MeetingReprocess>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let meeting = meeting_id(path)?;
    let Json(request) =
        body.map_err(|_rejection| invalid("The body must be JSON with discard_edits only."))?;
    let edit_policy = if request.discard_edits {
        EditPolicy::Overwrite
    } else {
        EditPolicy::Keep
    };
    let settings = app.settings.settings().await.map_err(|_settings_error| {
        ApiError::new(ErrorCode::Unavailable, "The settings cannot be read.")
    })?;
    // Its own task: a caller that hangs up must not cancel the run between the meeting hold and
    // the note record.
    let pipeline = app.pipeline.clone();
    let report = tokio::spawn(async move {
        pipeline
            .reprocess(meeting, settings, edit_policy, ReprocessScope::FromExtract)
            .await
    })
    .await
    .map_err(|_join_error| {
        ApiError::new(
            ErrorCode::Internal,
            "The reprocess stopped. The server log has the kind.",
        )
    })?
    .map_err(reprocess_failure)?;
    tracing::info!(
        pipeline.outcome = report.outcome.as_str(),
        "meeting reprocessed"
    );
    Ok(StatusCode::NO_CONTENT)
}

fn reprocess_failure(error: ReprocessError) -> ApiError {
    match error {
        ReprocessError::Store(lifefs_store::Error::MeetingNotFound(_))
        | ReprocessError::Deleted => no_such_meeting(),
        ReprocessError::Store(store_error) => store_failure(StoreError::from(store_error)),
        ReprocessError::JobsPending(_)
        | ReprocessError::AlreadyRunning
        | ReprocessError::InputChanged
        | ReprocessError::OverwriteNotRefused
        | ReprocessError::NoTranscript(_)
        | ReprocessError::NoNotesFolder => ApiError::new(ErrorCode::Conflict, error.to_string()),
        ReprocessError::Step(fault) => step_failure(fault),
    }
}

/// The fault's text goes to the owner's own client, as the CLI prints it, and never to the log.
fn step_failure(fault: StepFault) -> ApiError {
    let code = match fault.failure {
        StepFailure::NeedsUser => ErrorCode::Conflict,
        StepFailure::NeedsCodeFix => ErrorCode::Internal,
        StepFailure::Transient
        | StepFailure::Network { .. }
        | StepFailure::ResourceHeld
        | StepFailure::OutOfRunTime => ErrorCode::Unavailable,
    };
    ApiError::new(code, fault.error_text)
}
