//! `POST /meetings/{meeting_id}/reprocess`: extraction and render again on the meeting's current
//! input, the run `lifefs reprocess` makes. The tray's "Overwrite my edits" sends
//! `discard_edits: true` for a note whose render the owner's edits refused (decision 141).

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use lifefs_core::{MeetingId, StepFailure};
use lifefs_meetings::{EditPolicy, ReprocessError, ReprocessRun, ReprocessScope, StepFault};
use serde::{Deserialize, Serialize};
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

/// Why the server refused a reprocess with 409. A client words each cause on its own: a busy
/// meeting clears by waiting, a changed note by opening it, a missing notes folder in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReprocessRefusal {
    /// A job of the meeting is queued, leased or waiting.
    JobsPending,
    /// Another reprocess of the meeting runs.
    AlreadyRunning,
    /// A call ended while the model ran, so the notes belong to an older input.
    InputChanged,
    /// `discard_edits` targets a note whose newest render was not refused for edits.
    OverwriteNotRefused,
    NoTranscript,
    NoNotesFolder,
    /// The render stopped on a fault only the owner fixes, such as a runner to sign in to or a
    /// note name other files hold.
    NeedsUser,
}

/// The 409 body: `ApiError`'s fields, `code` always `conflict`, and the closed cause.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ReprocessRefused {
    pub code: ErrorCode,
    /// A sentence a client can show as is.
    pub message: String,
    pub refusal: ReprocessRefusal,
}

/// The route's failure: a 409 names its cause, every other status is an `ApiError`.
#[derive(Debug)]
pub enum ReprocessFailure {
    Refused(ReprocessRefused),
    Other(ApiError),
}

impl From<ApiError> for ReprocessFailure {
    fn from(error: ApiError) -> Self {
        Self::Other(error)
    }
}

impl IntoResponse for ReprocessFailure {
    fn into_response(self) -> Response {
        match self {
            Self::Refused(refused) => (refused.code.status(), Json(refused)).into_response(),
            Self::Other(error) => error.into_response(),
        }
    }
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
            targets a note whose newest render was not refused for edits. `refusal` names the cause", body = ReprocessRefused),
        (status = 422, description = "The body is invalid", body = ApiError),
        (status = 500, description = "The render failed in a way only a code change fixes", body = ApiError),
        (status = 503, description = "The database or the note folder failed; try again", body = ApiError),
    )
)]
pub async fn reprocess_meeting(
    State(app): State<AppState>,
    path: Result<Path<MeetingKey>, PathRejection>,
    body: Result<Json<MeetingReprocess>, JsonRejection>,
) -> Result<StatusCode, ReprocessFailure> {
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
    let run = ReprocessRun::start();
    let task = tokio::spawn(async move {
        pipeline
            .reprocess(
                meeting,
                run,
                settings,
                edit_policy,
                ReprocessScope::FromExtract,
            )
            .await
    })
    .await;
    let report = match task {
        Ok(outcome) => outcome.map_err(reprocess_failure)?,
        Err(join_error) => {
            return Err(reprocess_stopped(&app, meeting, run, &join_error)
                .await
                .into());
        }
    };
    tracing::info!(
        pipeline.outcome = report.outcome.as_str(),
        "meeting reprocessed"
    );
    Ok(StatusCode::NO_CONTENT)
}

/// Logs a reprocess task that did not finish and ends its claim. The task ends its claim on a
/// panic; a cancelled task never reached that end.
async fn reprocess_stopped(
    app: &AppState,
    meeting: MeetingId,
    run: ReprocessRun,
    join_error: &tokio::task::JoinError,
) -> ApiError {
    tracing::error!(
        error.kind = "reprocess.task_failed",
        is_panic = join_error.is_panic(),
        "reprocess task did not finish"
    );
    app.pipeline.end_reprocess_claim(meeting, run).await;
    ApiError::new(
        ErrorCode::Internal,
        "The reprocess stopped. The server log has the kind.",
    )
}

fn reprocess_failure(error: ReprocessError) -> ReprocessFailure {
    let message = error.to_string();
    let refusal = match error {
        ReprocessError::Store(lifefs_store::Error::MeetingNotFound(_))
        | ReprocessError::Deleted => return no_such_meeting().into(),
        ReprocessError::Store(store_error) => {
            return store_failure(StoreError::from(store_error)).into();
        }
        ReprocessError::Step(fault) => return step_failure(fault),
        ReprocessError::JobsPending(_) => ReprocessRefusal::JobsPending,
        ReprocessError::AlreadyRunning => ReprocessRefusal::AlreadyRunning,
        ReprocessError::InputChanged => ReprocessRefusal::InputChanged,
        ReprocessError::OverwriteNotRefused => ReprocessRefusal::OverwriteNotRefused,
        ReprocessError::NoTranscript(_) => ReprocessRefusal::NoTranscript,
        ReprocessError::NoNotesFolder => ReprocessRefusal::NoNotesFolder,
    };
    refused(refusal, message)
}

fn refused(refusal: ReprocessRefusal, message: String) -> ReprocessFailure {
    ReprocessFailure::Refused(ReprocessRefused {
        code: ErrorCode::Conflict,
        message,
        refusal,
    })
}

/// The fault's text goes to the owner's own client, as the CLI prints it, and never to the log.
fn step_failure(fault: StepFault) -> ReprocessFailure {
    let code = match fault.failure {
        StepFailure::NeedsUser => return refused(ReprocessRefusal::NeedsUser, fault.error_text),
        StepFailure::NeedsCodeFix => ErrorCode::Internal,
        StepFailure::Transient
        | StepFailure::Network { .. }
        | StepFailure::ResourceHeld
        | StepFailure::OutOfRunTime => ErrorCode::Unavailable,
    };
    ApiError::new(code, fault.error_text).into()
}
