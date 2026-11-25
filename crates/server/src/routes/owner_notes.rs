//! The owner's own notes on a meeting ("Your notes"): `GET` and `POST` on
//! `/meetings/{meeting_id}/owner-notes`. A save sends the whole text and names the revision it
//! read; it adds the next revision and never rewrites a row.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use jiff::Timestamp;
use lifefs_core::MeetingId;
use lifefs_store::{
    MAX_OWNER_NOTES_CHARS, OwnerNotes, OwnerNotesFault, OwnerNotesSave, OwnerNotesSaveOutcome,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::meetings::{MeetingKey, invalid, library_failure, meeting_id, no_such_meeting};
use crate::access::{ApiRoute, NotesRoute};
use crate::api_error::{ApiError, ErrorCode};
use crate::app::{AppState, guarded};

/// The owner's notes: read the newest revision and save a new one.
pub(crate) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::Notes(NotesRoute::GetOwnerNotes),
            routes!(get_owner_notes),
        ))
        .merge(guarded(
            ApiRoute::Notes(NotesRoute::SaveOwnerNotes),
            routes!(save_owner_notes),
        ))
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct OwnerNotesView {
    #[schema(value_type = String, format = Uuid)]
    pub meeting_id: MeetingId,
    pub notes: OwnerNotesState,
    /// How many corrections the owner made to the meeting's vault note (`user_edit`). Agent
    /// edits are not counted, and a correction a later render replays still counts once.
    pub earlier_note_edit_count: u32,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OwnerNotesState {
    /// No saved revision. A save sends `expected_revision: 0`.
    Blank,
    Written {
        /// From 1. Send it back as `expected_revision` with a save.
        revision: u32,
        /// Empty when the owner cleared the notes.
        markdown: String,
        written_at: Timestamp,
    },
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OwnerNotesSaveRequest {
    /// The revision the editor read. `0` when the notes were blank.
    pub expected_revision: u32,
    /// The whole notes text. Empty clears the notes.
    pub markdown: String,
}

fn notes_state(notes: Option<OwnerNotes>) -> OwnerNotesState {
    notes.map_or(OwnerNotesState::Blank, |notes| OwnerNotesState::Written {
        revision: notes.revision,
        markdown: notes.markdown,
        written_at: notes.written_at,
    })
}

async fn notes_view(
    app: &AppState,
    meeting: MeetingId,
    notes: Option<OwnerNotes>,
) -> Result<OwnerNotesView, ApiError> {
    let earlier_note_edit_count = app
        .library
        .earlier_note_edit_count(meeting)
        .await
        .map_err(library_failure)?;
    Ok(OwnerNotesView {
        meeting_id: meeting,
        notes: notes_state(notes),
        earlier_note_edit_count,
    })
}

/// The newest revision of the owner's notes on the meeting.
#[utoipa::path(
    get,
    path = "/meetings/{meeting_id}/owner-notes",
    tag = "meetings",
    security(("bearer" = [])),
    params(MeetingKey),
    responses(
        (status = 200, description = "The owner's notes", body = OwnerNotesView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token lacks the scope", body = ApiError),
        (status = 404, description = "No such meeting", body = ApiError),
        (status = 422, description = "A parameter is invalid", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn get_owner_notes(
    State(app): State<AppState>,
    path: Result<Path<MeetingKey>, PathRejection>,
) -> Result<Json<OwnerNotesView>, ApiError> {
    let meeting = meeting_id(path)?;
    let library = &app.library;
    if library
        .meeting_detail(meeting)
        .await
        .map_err(library_failure)?
        .is_none()
    {
        return Err(no_such_meeting());
    }
    let notes = library
        .owner_notes(meeting)
        .await
        .map_err(library_failure)?;
    notes_view(&app, meeting, notes).await.map(Json)
}

/// Stores the owner's notes as the next revision.
#[utoipa::path(
    post,
    path = "/meetings/{meeting_id}/owner-notes",
    tag = "meetings",
    security(("bearer" = [])),
    params(MeetingKey),
    request_body = OwnerNotesSaveRequest,
    responses(
        (status = 200, description = "The new revision", body = OwnerNotesView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token lacks the scope", body = ApiError),
        (status = 404, description = "No such meeting", body = ApiError),
        (status = 409, description = "Another save landed first", body = ApiError),
        (status = 422, description = "The body is invalid, too long, or unchanged", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn save_owner_notes(
    State(app): State<AppState>,
    path: Result<Path<MeetingKey>, PathRejection>,
    body: Result<Json<OwnerNotesSaveRequest>, JsonRejection>,
) -> Result<Json<OwnerNotesView>, ApiError> {
    let meeting = meeting_id(path)?;
    // A fixed text: the rejection's own can quote the body, which is note text.
    let Json(request) = body.map_err(|_rejection| {
        invalid("The body must be JSON with expected_revision and markdown only.")
    })?;
    let save = OwnerNotesSave {
        meeting,
        expected_revision: request.expected_revision,
        markdown: request.markdown,
    };
    let outcome = app
        .library
        .save_owner_notes(&save)
        .await
        .map_err(library_failure)?;
    let saved = saved_notes(outcome)?;
    notes_view(&app, meeting, Some(saved)).await.map(Json)
}

fn saved_notes(outcome: OwnerNotesSaveOutcome) -> Result<OwnerNotes, ApiError> {
    match outcome {
        OwnerNotesSaveOutcome::Saved(notes) => Ok(notes),
        OwnerNotesSaveOutcome::NoMeeting => Err(no_such_meeting()),
        OwnerNotesSaveOutcome::RevisionConflict { current_revision } => Err(ApiError::new(
            ErrorCode::Conflict,
            format!("Your notes are at revision {current_revision}. Read them again, then save."),
        )),
        OwnerNotesSaveOutcome::Refused(OwnerNotesFault::TooLong) => Err(invalid(format!(
            "markdown must be at most {MAX_OWNER_NOTES_CHARS} characters."
        ))),
        OwnerNotesSaveOutcome::Refused(OwnerNotesFault::Unchanged) => Err(invalid(
            "markdown equals the saved notes. Change the text, then save.",
        )),
    }
}
