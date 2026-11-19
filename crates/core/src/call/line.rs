//! What one source line says about its call, and what a line may do to a call that has ended.
//! The call book routes lines by these; `step` stays a function of events alone.

use super::{CallSignal, SourceEndReason};

/// What one source line says about its call. The server reads it from the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallLine {
    /// The first line of a session: a Meet `call_started` or a huddle `started`. `meeting_key`
    /// is the Meet code or the huddle id; a later session with the same key may rejoin.
    Opened {
        meeting_key: String,
        title: Option<String>,
    },
    Heard(CallSignal),
    /// The call's real title, said after an `Opened` line that had a neutral one: a huddle that
    /// started while paused (decision 54). It names people, so it counts as content.
    Titled {
        title: String,
    },
    PauseRequested,
    ResumeRequested,
    SourceEnded(SourceEndReason),
    /// The user pressed the extension's Stop and did not resume within 5 min: the same end as
    /// the tray's Stop.
    UserStopped,
    /// A line that says nothing about the call, such as a kind from a newer extension.
    Unrecognised,
}

/// A line kind by what it may do to a call that has ended. Only `Speech`, `SessionStart` and
/// `Resume` reopen an ended call or open a new one; a `Signal` joins the ended call's record
/// and nothing more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineClass {
    /// A caption, roster or chat line: the meeting goes on, and the line carries its content.
    /// Said before a source end or a Stop, it starts a new input revision.
    Speech,
    /// A session's `call_started` or `started`: the meeting goes on, with no content yet.
    SessionStart,
    /// The user resumed recording. After a Stop, only this opens a new call.
    Resume,
    /// A heartbeat, health, pause, Stop or end line, or a kind this build does not know. It says
    /// the source is alive or what it did, never that the meeting goes on.
    Signal,
}

impl CallLine {
    #[must_use]
    pub const fn class(&self) -> LineClass {
        match self {
            CallLine::Heard(CallSignal::Caption | CallSignal::Roster | CallSignal::Chat)
            | CallLine::Titled { .. } => LineClass::Speech,
            CallLine::Opened { .. } => LineClass::SessionStart,
            CallLine::ResumeRequested => LineClass::Resume,
            CallLine::Heard(CallSignal::Health | CallSignal::Heartbeat)
            | CallLine::PauseRequested
            | CallLine::SourceEnded(_)
            | CallLine::UserStopped
            | CallLine::Unrecognised => LineClass::Signal,
        }
    }
}
