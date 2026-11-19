//! Runs one meeting tool: typed arguments in, the library's view out as JSON.
//!
//! Nothing here knows who called. The scope check is [`MeetingTool::permits`], and the caller
//! runs it before [`call_tool`].

use lifefs_core::CallId;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use uuid::Uuid;

use super::meeting_port::{MeetingPortError, NoteEdit};
use super::tool::MeetingTool;
use crate::app::AppState;
use crate::call_port::CallStoreError;
use crate::routes::calls::CallView;

const DEFAULT_SEARCH_LIMIT: u32 = 10;
const MAX_SEARCH_LIMIT: u32 = 50;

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

impl From<MeetingPortError> for ToolFailure {
    fn from(error: MeetingPortError) -> Self {
        match error {
            MeetingPortError::NotFound => Self::NotFound,
            MeetingPortError::Conflict => Self::Conflict,
            MeetingPortError::Unreachable => Self::Unavailable,
            MeetingPortError::Internal => Self::Internal,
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
struct SearchArguments {
    query: String,
    limit: Option<u32>,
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
    expected_revision: i64,
    old_text: String,
    new_text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopRecordingArguments {
    call_id: Uuid,
}

/// Runs `tool` with `arguments` and returns its view as a JSON object.
///
/// This function does NOT check scope. The caller must run [`MeetingTool::permits`] with the
/// token's scopes first and refuse the call when it is false: `EditNote` and `StopRecording`
/// change data, and nothing below this line knows the caller.
///
/// # Errors
/// [`ToolFailure`] when the arguments do not parse or the library refuses the call.
pub async fn call_tool(
    app: &AppState,
    tool: MeetingTool,
    arguments: &Value,
) -> Result<Value, ToolFailure> {
    match tool {
        MeetingTool::SearchMeetings => search_meetings(app, arguments).await,
        MeetingTool::ListMeetings => {
            let PageArguments { page } = parsed(arguments)?;
            let meetings = app.meetings.list_meetings(page.unwrap_or(0)).await?;
            Ok(json!({ "meetings": as_json(&meetings)? }))
        }
        MeetingTool::GetMeeting => {
            let MeetingArguments { meeting_id } = parsed(arguments)?;
            as_json(&app.meetings.meeting(meeting_id).await?)
        }
        MeetingTool::GetTranscript => {
            let TranscriptArguments { meeting_id, page } = parsed(arguments)?;
            let page = page.unwrap_or(0);
            let lines = app.meetings.transcript(meeting_id, page).await?;
            Ok(json!({ "page": page, "lines": as_json(&lines)? }))
        }
        MeetingTool::GetNote => {
            let MeetingArguments { meeting_id } = parsed(arguments)?;
            as_json(&app.meetings.note(meeting_id).await?)
        }
        MeetingTool::EditNote => edit_note(app, arguments).await,
        MeetingTool::StopRecording => {
            let StopRecordingArguments { call_id } = parsed(arguments)?;
            let record = app
                .calls
                .stop_call(CallId::from_uuid(call_id), &app.pipeline_version)
                .await?;
            as_json(&CallView::from(&record))
        }
    }
}

async fn search_meetings(app: &AppState, arguments: &Value) -> Result<Value, ToolFailure> {
    let SearchArguments { query, limit } = parsed(arguments)?;
    let limit = limit.unwrap_or(DEFAULT_SEARCH_LIMIT);
    if !(1..=MAX_SEARCH_LIMIT).contains(&limit) {
        return Err(ToolFailure::InvalidArguments(format!(
            "limit must be 1 to {MAX_SEARCH_LIMIT}"
        )));
    }
    let meetings = app.meetings.search_meetings(&query, limit).await?;
    Ok(json!({ "meetings": as_json(&meetings)? }))
}

async fn edit_note(app: &AppState, arguments: &Value) -> Result<Value, ToolFailure> {
    let EditNoteArguments {
        meeting_id,
        expected_revision,
        old_text,
        new_text,
    } = parsed(arguments)?;
    let edit = NoteEdit {
        expected_revision,
        old_text,
        new_text,
    };
    as_json(&app.meetings.edit_note(meeting_id, &edit).await?)
}

/// Parses the arguments object. serde's message names the missing or unknown field.
fn parsed<Arguments: DeserializeOwned>(arguments: &Value) -> Result<Arguments, ToolFailure> {
    Arguments::deserialize(arguments)
        .map_err(|error| ToolFailure::InvalidArguments(error.to_string()))
}

fn as_json<View: serde::Serialize>(view: &View) -> Result<Value, ToolFailure> {
    serde_json::to_value(view).map_err(|_unserializable| ToolFailure::Internal)
}
