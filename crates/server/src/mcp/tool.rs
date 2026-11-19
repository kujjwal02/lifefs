//! The meeting tools and the token scopes that open each one (decisions 17, 29 and 35).
//! `POST /mcp` is one route, so the route table cannot tell tools apart: the scope check for a
//! tool is [`MeetingTool::permits`], and every caller of a tool runs it first.

use std::collections::BTreeSet;

use lifefs_core::TokenScope;
use serde_json::{Value, json};

/// Every tool the MCP server has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MeetingTool {
    SearchMeetings,
    ListMeetings,
    GetMeeting,
    GetTranscript,
    GetNote,
    EditNote,
    StopRecording,
}

/// What a tool does to lifefs data. A closed set, so a new tool must choose one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolAccess {
    /// Reads meetings. `AgentRead` opens it.
    Read,
    /// Changes a note or a live call. Only `AgentControl` opens it.
    Control,
}

impl MeetingTool {
    pub const ALL: [Self; 7] = [
        Self::SearchMeetings,
        Self::ListMeetings,
        Self::GetMeeting,
        Self::GetTranscript,
        Self::GetNote,
        Self::EditNote,
        Self::StopRecording,
    ];

    /// The name in `tools/list` and `tools/call`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::SearchMeetings => "search_meetings",
            Self::ListMeetings => "list_meetings",
            Self::GetMeeting => "get_meeting",
            Self::GetTranscript => "get_transcript",
            Self::GetNote => "get_note",
            Self::EditNote => "edit_note",
            Self::StopRecording => "stop_recording",
        }
    }

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }

    #[must_use]
    pub const fn access(self) -> ToolAccess {
        match self {
            Self::SearchMeetings
            | Self::ListMeetings
            | Self::GetMeeting
            | Self::GetTranscript
            | Self::GetNote => ToolAccess::Read,
            Self::EditNote | Self::StopRecording => ToolAccess::Control,
        }
    }

    /// Whether a token with `scopes` may call this tool. `Admin` opens every tool,
    /// `AgentControl` includes `AgentRead`, and a `Device` token opens no tool.
    #[must_use]
    pub fn permits(self, scopes: &BTreeSet<TokenScope>) -> bool {
        scopes.iter().any(|held| match (held, self.access()) {
            (TokenScope::Admin | TokenScope::AgentControl, ToolAccess::Read | ToolAccess::Control)
            | (TokenScope::AgentRead, ToolAccess::Read) => true,
            (TokenScope::AgentRead, ToolAccess::Control)
            | (TokenScope::Device, ToolAccess::Read | ToolAccess::Control) => false,
        })
    }

    /// One sentence for the model.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::SearchMeetings => {
                "Search meeting titles, notes and transcripts. Returns matching meetings."
            }
            Self::ListMeetings => "List meetings, newest first, one page at a time.",
            Self::GetMeeting => "Get one meeting: title, times, attendees and media state.",
            Self::GetTranscript => {
                "Get one page of a meeting's transcript. Each line has seq, speaker, start_ms, text."
            }
            Self::GetNote => "Get a meeting's note as Markdown, with its revision.",
            Self::EditNote => {
                "Replace old_text with new_text in a meeting's note. Send the revision you read."
            }
            Self::StopRecording => "Stop the recording of a live call.",
        }
    }

    /// The JSON schema of the tool's arguments.
    #[must_use]
    pub fn input_schema(self) -> Value {
        let meeting_id = json!({ "type": "string", "format": "uuid" });
        let page = json!({ "type": "integer", "minimum": 0, "description": "Page number from 0." });
        let (properties, required) = match self {
            Self::SearchMeetings => (
                json!({
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 },
                }),
                json!(["query"]),
            ),
            Self::ListMeetings => (json!({ "page": page }), json!([])),
            Self::GetMeeting | Self::GetNote => {
                (json!({ "meeting_id": meeting_id }), json!(["meeting_id"]))
            }
            Self::GetTranscript => (
                json!({ "meeting_id": meeting_id, "page": page }),
                json!(["meeting_id"]),
            ),
            Self::EditNote => (
                json!({
                    "meeting_id": meeting_id,
                    "expected_revision": { "type": "integer", "minimum": 0 },
                    "old_text": { "type": "string" },
                    "new_text": { "type": "string" },
                }),
                json!(["meeting_id", "expected_revision", "old_text", "new_text"]),
            ),
            Self::StopRecording => (
                json!({ "call_id": { "type": "string", "format": "uuid" } }),
                json!(["call_id"]),
            ),
        };
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        })
    }
}
