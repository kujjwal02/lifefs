//! The route table: each route, its template, and the token scopes that open it. Authorization
//! happens once, in [`crate::guard`], from this table; handlers never check callers.
//!
//! The truth table is lifted from mrec `crates/rpc/src/lib.rs` `authorize`, with mrec's
//! callers and agent access setting replaced by token scopes (decision 29): a route accepts a
//! token when any one scope matches, `Admin` opens every route, and `AgentControl` includes
//! `AgentRead`. `MainWindow` opens the routes the desktop's main window calls (decision 68).

use std::collections::BTreeSet;

use lifefs_core::TokenScope;

mod drive;
mod google;
mod notes;
mod settings;

pub use drive::DriveRoute;
pub use google::GoogleRoute;
pub use notes::NotesRoute;
pub use settings::SettingsRoute;

/// Every route the server serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApiRoute {
    Health,
    PutObservation,
    Search,
    ListJobs,
    JobTransitions,
    RetryJob,
    /// Runs the sweep the timer runs, and reports what it did.
    PipelineSweep,
    Journey,
    DebugBundle,
    SourceHealth,
    LiveCalls,
    RecentCalls,
    CallTransitions,
    StopCall,
    /// The Mac menu's Stop of a capture session the server may not have listed (decision 118).
    StopSession,
    SourceConnections,
    PutReaderState,
    /// The settings routes: the notes folder, the summary runner's health, the owner's
    /// settings and the API keys.
    Settings(SettingsRoute),
    PauseSource,
    ResumeSource,
    SttDeepgram,
    /// The Google Drive routes: the archive token, its connection, and Drive playback.
    Drive(DriveRoute),
    /// The Google OAuth client, the app's sign-in, and the accounts.
    Google(GoogleRoute),
    DueReminders,
    ClaimReminder,
    ReminderOutcome,
    Mcp,
    CreateChat,
    ListChats,
    ChatHistory,
    DeleteChat,
    StartChatTurn,
    StopChatTurn,
    ListPeople,
    CreatePerson,
    RenamePerson,
    DeletePerson,
    MeetingSpeakers,
    AssignSpeaker,
    MarkSpeakerUnknown,
    MergeSpeakers,
    ForgetVoice,
    CallMedia,
    ImportedRecording,
    MediaPurgeDue,
    MediaPurgeKept,
    CreateBackup,
    VerifyBackup,
    ListBackups,
    GetBackup,
    ListMeetings,
    GetMeeting,
    MeetingByCallFolder,
    MeetingTranscript,
    DeleteMeeting,
    RestoreMeeting,
    RenameMeeting,
    GetMeetingNote,
    EditMeetingNote,
    /// The tray's "Overwrite my edits" (decision 141).
    ReprocessMeeting,
    Notes(NotesRoute),
    ExportMeetingNote,
}

/// The desktop's tray and inspector read with its device token; agents read too.
const DEVICE_OR_READER: &[TokenScope] = &[TokenScope::Device, TokenScope::AgentRead];

/// What opens a route: a bearer token whose scopes [`ApiRoute::permits`] checks, or a stream
/// ticket the Drive stream checks against the file its path names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Credential {
    Bearer,
    StreamTicket,
}

/// The library reads: agents and the main window.
const LIBRARY_READER: &[TokenScope] = &[TokenScope::AgentRead, TokenScope::MainWindow];

/// The library writes every later reader sees: control agents and the main window.
const LIBRARY_EDITOR: &[TokenScope] = &[TokenScope::AgentControl, TokenScope::MainWindow];

/// The owner's own reads of media state: the device and the main window, never an agent.
const DEVICE_OR_MAIN_WINDOW: &[TokenScope] = &[TokenScope::Device, TokenScope::MainWindow];

/// Reads the device, agents and the main window all make.
const EVERY_READER: &[TokenScope] = &[
    TokenScope::Device,
    TokenScope::AgentRead,
    TokenScope::MainWindow,
];

const EVERY_SCOPE: &[TokenScope] = &[
    TokenScope::Device,
    TokenScope::Admin,
    TokenScope::AgentRead,
    TokenScope::AgentControl,
    TokenScope::MainWindow,
];

impl ApiRoute {
    /// The HTTP method, for the request span.
    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "one arm list over every route; the sub-enums hold the groups that have their own"
    )]
    pub const fn method(self) -> &'static str {
        match self {
            Self::Health
            | Self::Search
            | Self::ListJobs
            | Self::JobTransitions
            | Self::Journey
            | Self::DebugBundle
            | Self::SourceHealth
            | Self::LiveCalls
            | Self::RecentCalls
            | Self::CallTransitions
            | Self::SourceConnections
            | Self::DueReminders
            | Self::CallMedia
            | Self::ImportedRecording
            | Self::MediaPurgeKept
            | Self::ListMeetings
            | Self::GetMeeting
            | Self::MeetingByCallFolder
            | Self::MeetingTranscript
            | Self::GetMeetingNote
            | Self::ListPeople
            | Self::MeetingSpeakers
            | Self::ListChats
            | Self::ChatHistory
            | Self::ListBackups
            | Self::GetBackup => "GET",
            Self::Notes(route) => route.method(),
            Self::Settings(route) => route.method(),
            Self::PutObservation | Self::PutReaderState => "PUT",
            Self::Drive(route) => route.method(),
            Self::Google(route) => route.method(),
            Self::RetryJob
            | Self::PipelineSweep
            | Self::StopCall
            | Self::StopSession
            | Self::PauseSource
            | Self::ResumeSource
            | Self::ClaimReminder
            | Self::ReminderOutcome
            | Self::SttDeepgram
            | Self::EditMeetingNote
            | Self::ExportMeetingNote
            | Self::Mcp
            | Self::CreateChat
            | Self::StartChatTurn
            | Self::CreatePerson
            | Self::AssignSpeaker
            | Self::MarkSpeakerUnknown
            | Self::MergeSpeakers
            | Self::CreateBackup
            | Self::VerifyBackup
            | Self::RestoreMeeting
            | Self::ReprocessMeeting
            | Self::MediaPurgeDue => "POST",
            Self::RenamePerson | Self::RenameMeeting => "PATCH",
            Self::DeleteMeeting
            | Self::StopChatTurn
            | Self::DeleteChat
            | Self::DeletePerson
            | Self::ForgetVoice => "DELETE",
        }
    }

    /// The route template, for the request span. Never the path with ids in it.
    #[must_use]
    pub const fn template(self) -> &'static str {
        match self {
            Self::Health => "/health",
            Self::PutObservation => "/observations/{source}/{external_id}",
            Self::Search => "/search",
            Self::ListJobs => "/jobs",
            Self::JobTransitions => "/jobs/{job_id}/transitions",
            Self::RetryJob => "/jobs/{job_id}/retry",
            Self::PipelineSweep => "/pipeline/sweep",
            Self::Journey => "/debug/journey/{subject}",
            Self::DebugBundle => "/debug/bundle",
            Self::SourceHealth => "/sources/health",
            Self::LiveCalls => "/calls/live",
            Self::RecentCalls => "/calls/recent",
            Self::CallTransitions => "/calls/{call_id}/transitions",
            Self::StopCall => "/calls/{call_id}/stop",
            Self::StopSession => "/sessions/{source}/{session_id}/stop",
            Self::SourceConnections => "/sources",
            Self::PutReaderState => "/sources/{source}/reader-state",
            Self::Settings(route) => route.template(),
            Self::PauseSource => "/sources/{source}/pause",
            Self::ResumeSource => "/sources/{source}/resume",
            Self::SttDeepgram => "/stt/deepgram",
            Self::DueReminders => "/reminders/due",
            Self::ClaimReminder => "/reminders/claim",
            Self::ReminderOutcome => "/reminders/outcome",
            Self::Mcp => "/mcp",
            Self::CreateChat | Self::ListChats => "/chats",
            Self::ChatHistory | Self::DeleteChat => "/chats/{chat_id}",
            Self::StartChatTurn => "/chats/{chat_id}/turns",
            Self::StopChatTurn => "/chats/{chat_id}/turns/current",
            Self::ListPeople | Self::CreatePerson => "/people",
            Self::RenamePerson | Self::DeletePerson => "/people/{id}",
            Self::MeetingSpeakers => "/meetings/{id}/speakers",
            Self::AssignSpeaker => "/meetings/{id}/speakers/{speaker}/assign",
            Self::MarkSpeakerUnknown => "/meetings/{id}/speakers/{speaker}/mark-unknown",
            Self::MergeSpeakers => "/meetings/{id}/speakers/merge",
            Self::ForgetVoice => "/people/{id}/voice",
            Self::CallMedia => "/calls/{call_id}/media",
            Self::ImportedRecording => "/meetings/{meeting_id}/imported-recording",
            Self::Drive(route) => route.template(),
            Self::Google(route) => route.template(),
            Self::MediaPurgeDue => "/media/purge-due",
            Self::MediaPurgeKept => "/media/purge-kept",
            Self::CreateBackup | Self::ListBackups => "/backups",
            Self::GetBackup => "/backups/{backup_id}",
            Self::VerifyBackup => "/backups/{backup_id}/verify",
            Self::ListMeetings => "/meetings",
            Self::GetMeeting | Self::DeleteMeeting | Self::RenameMeeting => {
                "/meetings/{meeting_id}"
            }
            Self::RestoreMeeting => "/meetings/{meeting_id}/restore",
            Self::MeetingByCallFolder => "/meetings/by-call-folder/{folder}",
            Self::MeetingTranscript => "/meetings/{meeting_id}/transcript",
            Self::GetMeetingNote => "/meetings/{meeting_id}/note",
            Self::EditMeetingNote => "/meetings/{meeting_id}/note/edits",
            Self::ReprocessMeeting => "/meetings/{meeting_id}/reprocess",
            Self::Notes(route) => route.template(),
            Self::ExportMeetingNote => "/meetings/{meeting_id}/export",
        }
    }

    /// The scopes this route accepts. `Admin` is implied for every route.
    #[must_use]
    pub const fn accepts(self) -> &'static [TokenScope] {
        match self {
            Self::Health => EVERY_SCOPE,
            Self::PutObservation
            | Self::RetryJob
            // A sweep pulls calendars and calls the title model: the owner's device and admin.
            | Self::PipelineSweep
            | Self::StopCall
            | Self::StopSession
            | Self::PutReaderState
            | Self::PauseSource
            | Self::ResumeSource
            // Reminder text holds event titles, and a claim decides what the Mac shows.
            | Self::DueReminders
            | Self::ClaimReminder
            | Self::ReminderOutcome
            // The server's Deepgram key pays for it: the owner's device only.
            | Self::SttDeepgram
            // Server log lines: the owner's device and admin, never an agent.
            | Self::DebugBundle
            // The delete list: the owner's device and admin, never an agent.
            | Self::MediaPurgeDue
            // It can discard the owner's hand edits: the tray, after the owner confirms, and
            // admin, never an agent.
            | Self::ReprocessMeeting => &[TokenScope::Device],
            // A chat turn spends the owner's model budget, and the main window shows file
            // names, people and speaker names: never an agent, which reads meetings through
            // `/mcp`. A delete hides the owner's meeting, an undo shows it again, an export
            // writes a server file, and the rest change people, speaker names and stored voices.
            // The main window and admin only.
            Self::CallMedia
            | Self::ImportedRecording
            | Self::CreateChat
            | Self::ListChats
            | Self::ChatHistory
            | Self::DeleteChat
            | Self::StartChatTurn
            | Self::StopChatTurn
            | Self::ListPeople
            | Self::MeetingSpeakers
            | Self::DeleteMeeting
            | Self::RestoreMeeting
            | Self::ExportMeetingNote
            | Self::CreatePerson
            | Self::RenamePerson
            | Self::DeletePerson
            | Self::AssignSpeaker
            | Self::MarkSpeakerUnknown
            | Self::MergeSpeakers
            | Self::ForgetVoice => &[TokenScope::MainWindow],
            // `/mcp` opens for any agent token; each tool then checks its own scope in
            // `crate::mcp::tool::MeetingTool::permits`.
            Self::Search | Self::Mcp => &[TokenScope::AgentRead],
            Self::ListMeetings
            | Self::GetMeeting
            | Self::MeetingTranscript
            | Self::GetMeetingNote => LIBRARY_READER,
            Self::Notes(route) => route.accepts(),
            Self::Settings(route) => route.accepts(),
            // The main window finds a media link's meeting by its folder, and the app checks the
            // link with its device token before it opens the window. Today in the main window
            // lists the live calls.
            Self::MeetingByCallFolder | Self::LiveCalls => EVERY_READER,
            // Settings reads with the device token and shows the refused purges; the main window
            // shows them too. Never an agent.
            Self::MediaPurgeKept => DEVICE_OR_MAIN_WINDOW,
            Self::Drive(route) => route.accepts(),
            Self::Google(route) => route.accepts(),
            Self::ListJobs
            | Self::JobTransitions
            | Self::Journey
            | Self::SourceHealth
            | Self::RecentCalls
            | Self::CallTransitions
            | Self::SourceConnections => DEVICE_OR_READER,
            // A note edit or a title changes what every later reader sees: control agents, the
            // main window and admin.
            Self::EditMeetingNote | Self::RenameMeeting => LIBRARY_EDITOR,
            // A backup copies the whole store and a verification creates and drops a database:
            // admin only. A run's failure text can quote stored rows, so the reads are admin
            // only too. `permits` opens every route to admin, so no other scope is listed.
            Self::CreateBackup
            | Self::VerifyBackup
            | Self::ListBackups
            | Self::GetBackup => &[TokenScope::Admin],
        }
    }

    /// What a caller presents to open this route. Only a Drive route can take another
    /// credential than a bearer token, and [`DriveRoute::credential`] names each one.
    #[must_use]
    pub const fn credential(self) -> Credential {
        if let Self::Drive(route) = self {
            route.credential()
        } else {
            Credential::Bearer
        }
    }

    /// Whether a token with `scopes` may call this route.
    #[must_use]
    pub fn permits(self, scopes: &BTreeSet<TokenScope>) -> bool {
        let accepts = self.accepts();
        scopes.iter().any(|held| match held {
            TokenScope::Admin => true,
            TokenScope::AgentControl => {
                accepts.contains(&TokenScope::AgentControl)
                    || accepts.contains(&TokenScope::AgentRead)
            }
            TokenScope::Device | TokenScope::AgentRead | TokenScope::MainWindow => {
                accepts.contains(held)
            }
        })
    }
}
