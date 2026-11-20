//! A meeting's note as stored revisions: `GET /meetings/{meeting_id}/note` and
//! `POST /meetings/{meeting_id}/note/edits`. An edit names the revision it read and adds the next
//! revision; no revision row is ever rewritten.

use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::{Extension, Json};
use jiff::Timestamp;
use lifefs_core::{MeetingId, TokenScope};
use lifefs_projector::keeps_section_markers;
use lifefs_store::{
    NoteCorrection, NoteCorrectionOutcome, NoteRevision, NoteRevisionOrigin, StaleCorrection,
    StaleReason,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::meetings::{MeetingKey, invalid, library_failure, meeting_id, no_such_meeting};
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::guard::Caller;

const MAX_EDIT_TEXT_CHARS: usize = 20_000;

/// Who wrote a revision.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NoteOriginView {
    Rendered,
    UserEdit,
    AgentEdit,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct NoteView {
    #[schema(value_type = String, format = Uuid)]
    pub meeting_id: MeetingId,
    /// From 1. Send it back as `expected_revision` with an edit.
    pub revision: u32,
    pub origin: NoteOriginView,
    pub markdown: String,
    pub made_at: Timestamp,
    /// Corrections the newest render could not replay on the new note, oldest first. Their
    /// text is not in `markdown`; the editor may make them again.
    pub stale_corrections: Vec<StaleCorrectionView>,
}

/// Why a stored correction did not apply to the newest render.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum StaleReasonView {
    OldTextMissing,
    /// `occurrence_count` says how often.
    OldTextRepeated,
    /// On the new note the replacement would move a section marker.
    BreaksNoteShape,
}

/// A correction the newest render could not replay.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct StaleCorrectionView {
    /// The revision the correction made.
    pub revision: u32,
    pub origin: NoteOriginView,
    pub old_text: String,
    pub new_text: String,
    pub reason: StaleReasonView,
    /// How often `old_text` occurs in the new note. Set only for `old_text_repeated`.
    pub occurrence_count: Option<u32>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NoteEditRequest {
    /// The revision the editor read.
    pub expected_revision: u32,
    /// Must occur exactly once in that revision.
    pub old_text: String,
    pub new_text: String,
}

const fn origin_view(origin: NoteRevisionOrigin) -> NoteOriginView {
    match origin {
        NoteRevisionOrigin::Rendered => NoteOriginView::Rendered,
        NoteRevisionOrigin::UserEdit => NoteOriginView::UserEdit,
        NoteRevisionOrigin::AgentEdit => NoteOriginView::AgentEdit,
    }
}

fn stale_view(stale: StaleCorrection) -> StaleCorrectionView {
    let (reason, occurrence_count) = match stale.reason {
        StaleReason::OldTextMissing => (StaleReasonView::OldTextMissing, None),
        StaleReason::OldTextRepeated { occurrence_count } => {
            (StaleReasonView::OldTextRepeated, Some(occurrence_count))
        }
        StaleReason::BreaksNoteShape => (StaleReasonView::BreaksNoteShape, None),
    };
    StaleCorrectionView {
        revision: stale.correction.revision,
        origin: origin_view(stale.correction.origin),
        old_text: stale.correction.old_text,
        new_text: stale.correction.new_text,
        reason,
        occurrence_count,
    }
}

/// The note with the corrections its newest render could not replay.
pub(crate) async fn note_view(app: &AppState, note: NoteRevision) -> Result<NoteView, ApiError> {
    let stale = app
        .library
        .stale_note_corrections(note.meeting)
        .await
        .map_err(library_failure)?;
    Ok(NoteView {
        meeting_id: note.meeting,
        revision: note.revision,
        origin: origin_view(note.origin),
        markdown: note.markdown,
        made_at: note.made_at,
        stale_corrections: stale.into_iter().map(stale_view).collect(),
    })
}

/// The newest revision of the note. A note that exists only as the rendered file is stored as
/// revision 1 first, so every reader and editor sees the same revision number.
pub(crate) async fn current_note(
    app: &AppState,
    meeting: MeetingId,
    note_path: Option<&str>,
) -> Result<Option<NoteRevision>, ApiError> {
    let stored = app
        .library
        .current_note_revision(meeting)
        .await
        .map_err(library_failure)?;
    if stored.is_some() {
        return Ok(stored);
    }
    let Some(note_path) = note_path else {
        return Ok(None);
    };
    // A missing or unreadable file is a meeting with no note yet.
    let Ok(rendered) = tokio::fs::read_to_string(note_path).await else {
        return Ok(None);
    };
    app.library
        .seed_note_revision(meeting, &rendered)
        .await
        .map(Some)
        .map_err(library_failure)
}

async fn note_of(app: &AppState, meeting: MeetingId) -> Result<Option<NoteRevision>, ApiError> {
    let detail = app
        .library
        .meeting_detail(meeting)
        .await
        .map_err(library_failure)?
        .ok_or_else(no_such_meeting)?;
    current_note(app, meeting, detail.note_path.as_deref()).await
}

fn no_note() -> ApiError {
    ApiError::new(ErrorCode::NotFound, "The meeting has no note.")
}

/// The newest revision of the meeting's note.
#[utoipa::path(
    get,
    path = "/meetings/{meeting_id}/note",
    tag = "meetings",
    security(("bearer" = [])),
    params(MeetingKey),
    responses(
        (status = 200, description = "The note", body = NoteView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token lacks the scope", body = ApiError),
        (status = 404, description = "No such meeting, or it has no note", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn get_note(
    State(app): State<AppState>,
    path: Result<Path<MeetingKey>, PathRejection>,
) -> Result<Json<NoteView>, ApiError> {
    let meeting = meeting_id(path)?;
    let note = note_of(&app, meeting).await?.ok_or_else(no_note)?;
    note_view(&app, note).await.map(Json)
}

fn checked_edit(edit: &NoteEditRequest) -> Result<(), ApiError> {
    if edit.old_text.is_empty() {
        return Err(invalid("old_text must not be empty."));
    }
    if edit.old_text == edit.new_text {
        return Err(invalid("new_text must differ from old_text."));
    }
    let is_too_long = |text: &str| text.chars().count() > MAX_EDIT_TEXT_CHARS;
    if is_too_long(&edit.old_text) || is_too_long(&edit.new_text) {
        return Err(invalid(format!(
            "old_text and new_text must be at most {MAX_EDIT_TEXT_CHARS} characters."
        )));
    }
    Ok(())
}

/// Replaces one text in the note and stores the outcome as the next revision.
#[utoipa::path(
    post,
    path = "/meetings/{meeting_id}/note/edits",
    tag = "meetings",
    security(("bearer" = [])),
    params(MeetingKey),
    request_body = NoteEditRequest,
    responses(
        (status = 200, description = "The new revision", body = NoteView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token lacks the scope", body = ApiError),
        (status = 404, description = "No such meeting, or it has no note", body = ApiError),
        (status = 409, description = "The revision moved, old_text does not occur exactly once, or the edit would change a section marker", body = ApiError),
        (status = 422, description = "The body is invalid", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn edit_note(
    State(app): State<AppState>,
    Extension(caller): Extension<Caller>,
    path: Result<Path<MeetingKey>, PathRejection>,
    body: Result<Json<NoteEditRequest>, JsonRejection>,
) -> Result<Json<NoteView>, ApiError> {
    let meeting = meeting_id(path)?;
    // A fixed text: the rejection's own can quote the body, which is note text.
    let Json(edit) = body.map_err(|_rejection| {
        invalid("The body must be JSON with expected_revision, old_text and new_text only.")
    })?;
    checked_edit(&edit)?;
    // Seeds revision 1 from the rendered file when the note has no stored revision.
    note_of(&app, meeting).await?.ok_or_else(no_note)?;
    let correction = NoteCorrection {
        meeting,
        expected_revision: edit.expected_revision,
        old_text: edit.old_text,
        new_text: edit.new_text,
        origin: edit_origin(&caller),
    };
    let outcome = app
        .library
        .correct_note(&correction, &keeps_section_markers)
        .await
        .map_err(library_failure)?;
    let saved = saved_revision(outcome)?;
    note_view(&app, saved).await.map(Json)
}

/// The owner edits through the main window or an admin token. Any other token that may edit,
/// `agent_control`, belongs to an agent. The MCP `edit_note` tool records `AgentEdit` itself.
fn edit_origin(caller: &Caller) -> NoteRevisionOrigin {
    if caller.is_admin() || caller.scopes.contains(&TokenScope::MainWindow) {
        NoteRevisionOrigin::UserEdit
    } else {
        NoteRevisionOrigin::AgentEdit
    }
}

fn saved_revision(outcome: NoteCorrectionOutcome) -> Result<NoteRevision, ApiError> {
    let conflict = |message: String| ApiError::new(ErrorCode::Conflict, message);
    match outcome {
        NoteCorrectionOutcome::Saved(note) => Ok(note),
        NoteCorrectionOutcome::NoNote => Err(no_note()),
        NoteCorrectionOutcome::RevisionConflict { current_revision } => Err(conflict(format!(
            "The note is at revision {current_revision}. Read it again, then edit."
        ))),
        NoteCorrectionOutcome::OldTextMissing => {
            Err(conflict("old_text does not occur in the note.".to_owned()))
        }
        NoteCorrectionOutcome::OldTextRepeated { occurrence_count } => Err(conflict(format!(
            "old_text occurs {occurrence_count} times. Send a longer old_text that occurs once."
        ))),
        NoteCorrectionOutcome::BreaksNoteShape => Err(conflict(
            "The edit would change a section marker (a %% mc: line). Edit the text between them."
                .to_owned(),
        )),
    }
}
