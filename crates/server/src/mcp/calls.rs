//! Runs one meeting tool: typed arguments in, the library's view out as JSON.
//!
//! Nothing here knows who called. [`call_tool`] takes a [`PermittedTool`], which only the scope
//! checks in [`super::tool`] make.

use lifefs_core::{CallId, MeetingId};
use lifefs_store::{
    CorrectionFault, MAX_CORRECTION_TEXT_CHARS, MeetingListQuery, NoteCorrection,
    NoteCorrectionOutcome, NoteRevision, NoteRevisionOrigin,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use uuid::Uuid;

use super::tool::{MeetingTool, PermittedTool};
use super::views::{self, PAGE_SIZE, page_offset};
use crate::api_error::named_field;
use crate::app::AppState;
use crate::call_port::CallStoreError;
use crate::library_port::{CurrentNote, LibraryError};
use crate::routes::calls::CallView;

/// Why a tool call failed. The message goes to the agent, so it holds no store text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolFailure {
    /// The arguments do not parse. The text names the field and comes from the arguments'
    /// shape only, so it is never logged.
    InvalidArguments(String),
    NotFound,
    Conflict,
    Unavailable,
    Internal,
}

impl ToolFailure {
    /// A sentence the agent can act on.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::InvalidArguments(reason) => format!("Invalid arguments: {reason}"),
            Self::NotFound => "No meeting or call has this id.".to_owned(),
            Self::Conflict => {
                "The current state refuses this. Read the note or the call again, then retry."
                    .to_owned()
            }
            Self::Unavailable => "The database cannot be reached. Try again later.".to_owned(),
            Self::Internal => "The tool failed. The server log has the kind.".to_owned(),
        }
    }

    /// The `error.kind` log value.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::InvalidArguments(_) => "tool_invalid_arguments",
            Self::NotFound => "tool_not_found",
            Self::Conflict => "tool_conflict",
            Self::Unavailable => "tool_unavailable",
            Self::Internal => "tool_internal",
        }
    }
}

impl From<LibraryError> for ToolFailure {
    fn from(error: LibraryError) -> Self {
        match error {
            LibraryError::Unreachable => Self::Unavailable,
            LibraryError::Internal => Self::Internal,
        }
    }
}

impl From<CallStoreError> for ToolFailure {
    fn from(error: CallStoreError) -> Self {
        match error {
            CallStoreError::Unreachable => Self::Unavailable,
            CallStoreError::CallNotFound => Self::NotFound,
            CallStoreError::TransitionRefused => Self::Conflict,
            CallStoreError::Invalid => Self::InvalidArguments("call_id".to_owned()),
            CallStoreError::Internal => Self::Internal,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PageArguments {
    page: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MeetingArguments {
    meeting_id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TranscriptArguments {
    meeting_id: Uuid,
    page: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditNoteArguments {
    meeting_id: Uuid,
    expected_revision: u32,
    old_text: String,
    new_text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopRecordingArguments {
    call_id: Uuid,
}

/// Runs the tool with `arguments` and returns its view as a JSON object.
///
/// # Errors
/// [`ToolFailure`] when the arguments do not parse or the library refuses the call.
pub async fn call_tool(
    app: &AppState,
    tool: PermittedTool,
    arguments: &Value,
) -> Result<Value, ToolFailure> {
    match tool.tool() {
        MeetingTool::SearchMeetings => super::search::search_meetings(app, arguments).await,
        MeetingTool::ListMeetings => {
            let PageArguments { page } = parsed(arguments)?;
            let query = MeetingListQuery {
                title_text: None,
                limit: PAGE_SIZE,
                offset: page_offset(page.unwrap_or(0)),
            };
            let listed = app.library.list_meetings(&query).await?;
            let meetings: Vec<_> = listed.meetings.into_iter().map(views::summary).collect();
            Ok(json!({ "meetings": as_json(&meetings)? }))
        }
        MeetingTool::GetMeeting => {
            let MeetingArguments { meeting_id } = parsed(arguments)?;
            let detail = app
                .library
                .meeting_detail(MeetingId::from_uuid(meeting_id))
                .await?
                .ok_or(ToolFailure::NotFound)?;
            as_json(&views::detail(detail))
        }
        MeetingTool::GetTranscript => {
            let TranscriptArguments { meeting_id, page } = parsed(arguments)?;
            let page = page.unwrap_or(0);
            let lines = app
                .library
                .transcript_page(
                    MeetingId::from_uuid(meeting_id),
                    page_offset(page),
                    PAGE_SIZE,
                )
                .await?
                .ok_or(ToolFailure::NotFound)?
                .lines;
            let lines: Vec<_> = lines.into_iter().map(views::line).collect();
            Ok(json!({ "page": page, "lines": as_json(&lines)? }))
        }
        MeetingTool::GetNote => {
            let MeetingArguments { meeting_id } = parsed(arguments)?;
            let note = current_note(app, MeetingId::from_uuid(meeting_id)).await?;
            as_json(&views::note(note))
        }
        MeetingTool::EditNote => edit_note(app, arguments).await,
        MeetingTool::StopRecording => {
            let StopRecordingArguments { call_id } = parsed(arguments)?;
            let record = app
                .calls
                .stop_call(CallId::from_uuid(call_id), None, &app.pipeline_version)
                .await?;
            as_json(&CallView::from(&record))
        }
    }
}

/// The newest revision, seeded from the rendered file as the HTTP note routes do, so both
/// transports read and edit the same revision numbers.
async fn current_note(app: &AppState, meeting: MeetingId) -> Result<NoteRevision, ToolFailure> {
    match app.library.current_note(meeting).await? {
        CurrentNote::Revision(note) => Ok(note),
        CurrentNote::NoMeeting | CurrentNote::NoNote => Err(ToolFailure::NotFound),
    }
}

async fn edit_note(app: &AppState, arguments: &Value) -> Result<Value, ToolFailure> {
    let EditNoteArguments {
        meeting_id,
        expected_revision,
        old_text,
        new_text,
    } = parsed(arguments)?;
    let meeting = MeetingId::from_uuid(meeting_id);
    current_note(app, meeting).await?;
    let correction = NoteCorrection {
        meeting,
        expected_revision,
        old_text,
        new_text,
        origin: NoteRevisionOrigin::AgentEdit,
    };
    let outcome = app.library.correct_note(&correction).await?;
    as_json(&views::note(saved_note(outcome)?))
}

/// A refusal the agent can fix by sending other text is `InvalidArguments`, so it is not retried
/// as a conflict. A refusal that turns on the note's current text is a conflict, as over HTTP:
/// reading the note again shows the agent a revision or an `old_text` that occurs once.
fn saved_note(outcome: NoteCorrectionOutcome) -> Result<NoteRevision, ToolFailure> {
    let invalid = |reason: &str| Err(ToolFailure::InvalidArguments(reason.to_owned()));
    match outcome {
        NoteCorrectionOutcome::Saved(note) => Ok(note),
        NoteCorrectionOutcome::NoNote => Err(ToolFailure::NotFound),
        NoteCorrectionOutcome::RevisionConflict { .. }
        | NoteCorrectionOutcome::OldTextMissing
        | NoteCorrectionOutcome::OldTextRepeated { .. } => Err(ToolFailure::Conflict),
        NoteCorrectionOutcome::BreaksNoteShape => invalid(
            "the edit must change text inside one section only, between its %% mc: lines, \
                 and not the your-notes section",
        ),
        NoteCorrectionOutcome::LeavesNoteBlank => {
            invalid("the edit would leave the note blank; keep at least one line")
        }
        NoteCorrectionOutcome::Refused(CorrectionFault::OldTextEmpty) => {
            invalid("old_text must not be empty")
        }
        NoteCorrectionOutcome::Refused(CorrectionFault::Unchanged) => {
            invalid("new_text must differ from old_text")
        }
        NoteCorrectionOutcome::Refused(CorrectionFault::TooLong) => {
            Err(ToolFailure::InvalidArguments(format!(
                "old_text and new_text must be at most {MAX_CORRECTION_TEXT_CHARS} characters"
            )))
        }
    }
}

/// Parses the arguments object. The reason names the field path and never holds serde's text,
/// which can quote the value the caller sent.
pub(super) fn parsed<Arguments: DeserializeOwned>(
    arguments: &Value,
) -> Result<Arguments, ToolFailure> {
    serde_path_to_error::deserialize(arguments).map_err(|error| {
        let reason = named_field(error.path()).map_or_else(
            || "a required field is missing, or a field is not in the input schema".to_owned(),
            |path| format!("the field `{path}` has the wrong type or value"),
        );
        ToolFailure::InvalidArguments(reason)
    })
}

pub(super) fn as_json<View: serde::Serialize>(view: &View) -> Result<Value, ToolFailure> {
    serde_json::to_value(view).map_err(|_unserializable| ToolFailure::Internal)
}
