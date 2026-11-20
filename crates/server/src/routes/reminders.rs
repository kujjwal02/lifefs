//! Calendar reminders for the desktop (mrec spec 7.3): the reminders due now, the claim a
//! desktop makes before it submits a notification, and what the OS did with it.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use jiff::Timestamp;
use lifefs_core::reminder::{DueReminder, OccurrenceKey, RecordingState, ReminderStage};
use lifefs_store::{ReminderClaim, ReminderOutcome};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa::openapi::{RefOr, Schema};

use super::closed_set_schema;
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::call_port::call_failure;
use crate::reminder_port::ClaimAnswer;

fn stage_schema() -> RefOr<Schema> {
    closed_set_schema::<ReminderStage>()
}

fn recording_state_schema() -> RefOr<Schema> {
    closed_set_schema::<RecordingState>()
}

/// One reminder to claim and then show. `heading` and `body` hold the event title.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DueReminderView {
    /// SHA-256 of the event id and start, 64 hex characters.
    pub occurrence_key: String,
    #[schema(schema_with = stage_schema)]
    pub stage: ReminderStage,
    #[schema(schema_with = recording_state_schema)]
    pub recording_state: RecordingState,
    pub heading: String,
    pub body: String,
    /// UTC. Send it back with the claim.
    pub stage_closes_at: Timestamp,
}

impl From<DueReminder> for DueReminderView {
    fn from(reminder: DueReminder) -> Self {
        Self {
            occurrence_key: reminder.occurrence_key.as_str().to_owned(),
            stage: reminder.stage,
            recording_state: reminder.recording_state,
            heading: reminder.wording.heading,
            body: reminder.wording.body,
            stage_closes_at: reminder.stage_closes_at,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ClaimRequest {
    pub occurrence_key: String,
    #[schema(schema_with = stage_schema)]
    pub stage: ReminderStage,
    /// UTC, as the due list gave it.
    pub stage_closes_at: Timestamp,
}

/// Whether the caller holds the stage.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(tag = "claim", rename_all = "snake_case")]
pub enum ClaimView {
    /// Submit the notification, then report the outcome.
    Claimed { attempts: u8 },
    /// Do not submit: the stage is taken, done, or waits for a retry.
    AlreadyHeld,
    /// Do not submit: the stage's band ended before the claim arrived.
    BandClosed,
}

/// What the OS did with the notification.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeName {
    Accepted,
    Rejected,
    /// A timeout, or the claim was dropped before submission.
    Unknown,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OutcomeRequest {
    pub occurrence_key: String,
    #[schema(schema_with = stage_schema)]
    pub stage: ReminderStage,
    pub outcome: OutcomeName,
}

fn parsed_key(text: &str) -> Result<OccurrenceKey, ApiError> {
    OccurrenceKey::parse(text)
        .map_err(|invalid| ApiError::new(ErrorCode::InvalidParams, invalid.to_string()))
}

fn body_of<T>(request: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    request
        .map(|Json(body)| body)
        .map_err(|rejection| ApiError::new(ErrorCode::InvalidParams, rejection.body_text()))
}

/// The reminders due now: events that started in the last minute, or five to six minutes ago,
/// with no unpaused recording. At most 8.
#[utoipa::path(
    get,
    path = "/reminders/due",
    tag = "reminders",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "In event order", body = Vec<DueReminderView>),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn due_reminders(
    State(app): State<AppState>,
) -> Result<Json<Vec<DueReminderView>>, ApiError> {
    let reminders = app
        .reminders
        .due_reminders(Timestamp::now())
        .await
        .map_err(call_failure)?;
    Ok(Json(
        reminders.into_iter().map(DueReminderView::from).collect(),
    ))
}

/// Claim one stage of one occurrence before submitting its notification.
#[utoipa::path(
    post,
    path = "/reminders/claim",
    tag = "reminders",
    security(("bearer" = [])),
    request_body = ClaimRequest,
    responses(
        (status = 200, description = "Whether the caller holds the stage", body = ClaimView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 409, description = "The reminder is not due", body = ApiError),
        (status = 422, description = "The key, stage or time is invalid", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn claim_reminder(
    State(app): State<AppState>,
    request: Result<Json<ClaimRequest>, JsonRejection>,
) -> Result<Json<ClaimView>, ApiError> {
    let request = body_of(request)?;
    let key = parsed_key(&request.occurrence_key)?;
    let claim = app
        .reminders
        .claim_reminder(&key, request.stage, request.stage_closes_at)
        .await
        .map_err(call_failure)?;
    match claim {
        ClaimAnswer::Claim(ReminderClaim::Claimed { attempts }) => {
            Ok(Json(ClaimView::Claimed { attempts }))
        }
        ClaimAnswer::Claim(ReminderClaim::AlreadyHeld) => Ok(Json(ClaimView::AlreadyHeld)),
        ClaimAnswer::Claim(ReminderClaim::BandClosed) => Ok(Json(ClaimView::BandClosed)),
        ClaimAnswer::NotDue => Err(ApiError::new(
            ErrorCode::Conflict,
            "This reminder is not due.",
        )),
        ClaimAnswer::BandMismatch => Err(ApiError::new(
            ErrorCode::InvalidParams,
            "stage_closes_at does not match the reminder's band.",
        )),
    }
}

/// Report what the OS did with a claimed notification. A rejection is retried up to 3 times.
#[utoipa::path(
    post,
    path = "/reminders/outcome",
    tag = "reminders",
    security(("bearer" = [])),
    request_body = OutcomeRequest,
    responses(
        (status = 204, description = "Stored"),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 422, description = "The key or stage is invalid, or the stage is not claimed", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn report_reminder_outcome(
    State(app): State<AppState>,
    request: Result<Json<OutcomeRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let request = body_of(request)?;
    let key = parsed_key(&request.occurrence_key)?;
    let outcome = match request.outcome {
        OutcomeName::Accepted => ReminderOutcome::Accepted,
        OutcomeName::Rejected => ReminderOutcome::Rejected,
        OutcomeName::Unknown => ReminderOutcome::Unknown,
    };
    app.reminders
        .record_reminder_outcome(&key, request.stage, outcome)
        .await
        .map_err(call_failure)?;
    Ok(StatusCode::NO_CONTENT)
}
