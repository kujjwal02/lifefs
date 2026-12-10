//! The meeting tools and the token scopes that open each one (decisions 17, 29 and 35).
//! `POST /mcp` is one route, so the route table cannot tell tools apart: the scope check for a
//! tool is here. [`super::calls::call_tool`] takes a [`PermittedTool`], and only this module
//! makes one, so no caller can run a tool it did not check.

use std::collections::BTreeSet;

use lifefs_core::TokenScope;
use lifefs_store::MAX_CORRECTION_TEXT_CHARS;
use serde_json::{Map, Value, json};

use crate::access::{ApiRoute, CallRoute};

/// A tool whose scope check passed. Only [`MeetingTool::permit`] and
/// [`MeetingTool::permit_in_chat`] make one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermittedTool(MeetingTool);

impl PermittedTool {
    #[must_use]
    pub const fn tool(self) -> MeetingTool {
        self.0
    }
}

/// Whether one held scope opens a read or note tool.
const fn agent_scope_opens(held: TokenScope, access: ToolAccess) -> bool {
    match held {
        TokenScope::Admin | TokenScope::AgentControl => true,
        TokenScope::AgentRead => match access {
            ToolAccess::Read => true,
            ToolAccess::Control | ToolAccess::CallStop => false,
        },
        TokenScope::Device | TokenScope::MainWindow => false,
    }
}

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
enum ToolAccess {
    /// Reads meetings. `AgentRead` opens it.
    Read,
    /// Changes a note. Only `AgentControl` opens it.
    Control,
    /// Stops a live call. The scopes of `POST /calls/{call_id}/stop` open it, so one action
    /// has one rule on both transports.
    CallStop,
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
    const fn access(self) -> ToolAccess {
        match self {
            Self::SearchMeetings
            | Self::ListMeetings
            | Self::GetMeeting
            | Self::GetTranscript
            | Self::GetNote => ToolAccess::Read,
            Self::EditNote => ToolAccess::Control,
            Self::StopRecording => ToolAccess::CallStop,
        }
    }

    /// Whether a token with `scopes` may call this tool. `Admin` opens every tool,
    /// `AgentControl` includes `AgentRead`, and `Device` and `MainWindow` open no read or note
    /// tool. `stop_recording` asks the route table, so no agent scope stops a call (decision 56).
    #[must_use]
    pub fn permits(self, scopes: &BTreeSet<TokenScope>) -> bool {
        match self.access() {
            ToolAccess::CallStop => ApiRoute::Calls(CallRoute::Stop).permits(scopes),
            access @ (ToolAccess::Read | ToolAccess::Control) => {
                scopes.iter().any(|held| agent_scope_opens(*held, access))
            }
        }
    }

    /// The tool, checked against the token's scopes.
    #[must_use]
    pub fn permit(self, scopes: &BTreeSet<TokenScope>) -> Option<PermittedTool> {
        self.permits(scopes).then_some(PermittedTool(self))
    }

    /// The tool, checked for an Ask chat. A chat runs the `Read` tools only, whatever token
    /// opened it: transcripts and notes are untrusted text for the model, and a read-only tool
    /// set bounds what that text can cause.
    #[must_use]
    pub const fn permit_in_chat(self) -> Option<PermittedTool> {
        match self.access() {
            ToolAccess::Read => Some(PermittedTool(self)),
            ToolAccess::Control | ToolAccess::CallStop => None,
        }
    }

    /// The weakest scope that opens the tool, as the token commands spell it.
    #[must_use]
    pub const fn needed_scope(self) -> &'static str {
        match self.access() {
            ToolAccess::Read => "agent_read",
            ToolAccess::Control => "agent_control",
            // No agent scope stops a call (decision 56): the tool follows
            // `POST /calls/{call_id}/stop`, and of its scopes only admin also opens `/mcp`.
            ToolAccess::CallStop => "admin",
        }
    }

    /// One sentence for the model.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::SearchMeetings => {
                "Search meeting titles, transcript text and notes. Returns matching meetings, \
                 each with a snippet around its best match."
            }
            Self::ListMeetings => "List meetings, newest first, one page at a time.",
            Self::GetMeeting => "Get one meeting: title, times, attendees and media state.",
            Self::GetTranscript => {
                "Get one page of a meeting's transcript. Each line has seq, speaker, start_ms, text."
            }
            Self::GetNote => "Get a meeting's note as Markdown, with its revision.",
            Self::EditNote => {
                "Replace old_text with new_text in a meeting's note. Send the revision you read. \
                 old_text must occur once, and the edit must stay inside one section."
            }
            Self::StopRecording => {
                "Stop the recording of a call, and of the call its tab or huddle is in now. A \
                 call that already ended takes the stop at its end time; a second stop keeps \
                 the first stop's time and only stops a next call the first left running."
            }
        }
    }

    /// The JSON schema of the tool's arguments: always an object, as MCP's `inputSchema` is.
    #[must_use]
    pub fn input_schema(self) -> Map<String, Value> {
        let meeting_id = json!({ "type": "string", "format": "uuid" });
        let page = json!({ "type": "integer", "minimum": 0, "description": "Page number from 0." });
        let (properties, required) = match self {
            Self::SearchMeetings => (
                json!({
                    "query": { "type": "string", "minLength": 1, "maxLength": 128 },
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
                    "old_text": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": MAX_CORRECTION_TEXT_CHARS,
                    },
                    "new_text": { "type": "string", "maxLength": MAX_CORRECTION_TEXT_CHARS },
                }),
                json!(["meeting_id", "expected_revision", "old_text", "new_text"]),
            ),
            Self::StopRecording => (
                json!({ "call_id": { "type": "string", "format": "uuid" } }),
                json!(["call_id"]),
            ),
        };
        Map::from_iter([
            ("type".to_owned(), json!("object")),
            ("properties".to_owned(), properties),
            ("required".to_owned(), required),
            ("additionalProperties".to_owned(), json!(false)),
        ])
    }
}
