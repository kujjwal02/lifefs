//! What one source line says about its call, and what a line may do to a call that has ended.
//! The call book routes lines by these; `step` stays a function of events alone.

use super::{CallEndReason, CallSignal, SourceEndReason};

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
    PauseRequested,
    ResumeRequested,
    SourceEnded(SourceEndReason),
    /// The user pressed the extension's Stop and did not resume within 5 min: the same end as
    /// the tray's Stop.
    UserStopped,
    /// The call's title, from a line a build before decision 72 sent after its session's first
    /// line. It names a call that has none and moves nothing.
    Titled {
        title: String,
    },
    /// A line that says nothing about the call, such as a kind from a newer extension.
    Unrecognised,
}

/// A line kind by what it may do to a call that has ended. `Speech`, `SessionStart` and `Resume`
/// reopen an ended call or open a new one. `Alive` rejoins a call that ended in a drop, since its
/// session is still in the meeting. An `End` settles a drop end. A `Signal` joins the ended
/// call's record and nothing more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineClass {
    /// A caption, roster or chat line: the meeting goes on, and the line carries its content.
    /// Said before a source end or a Stop, it starts a new input revision.
    Speech,
    /// A session's `call_started` or `started`: the meeting goes on, with no content yet.
    SessionStart,
    /// The user resumed recording. After a Stop, only this opens a new call.
    Resume,
    /// A heartbeat or health line: the session is still in the meeting. After a drop end, such as
    /// an idle guess made while the desktop was away, it rejoins the call.
    Alive,
    /// A source end or a Stop: it ends the call, or settles a drop end to its own reason.
    End,
    /// A pause line, a title, or a kind this build does not know. It says what the source did,
    /// never that the meeting goes on.
    Signal,
}

impl CallLine {
    /// The end a session reports with this line: a source end or a Stop. `None` for every other
    /// line, which agrees with [`LineClass::End`].
    #[must_use]
    pub fn session_end_reason(&self) -> Option<CallEndReason> {
        match self {
            CallLine::SourceEnded(reason) => Some((*reason).into()),
            CallLine::UserStopped => Some(CallEndReason::UserStopped),
            CallLine::Opened { .. }
            | CallLine::Heard(_)
            | CallLine::PauseRequested
            | CallLine::ResumeRequested
            | CallLine::Titled { .. }
            | CallLine::Unrecognised => None,
        }
    }

    #[must_use]
    pub const fn class(&self) -> LineClass {
        match self {
            CallLine::Heard(CallSignal::Caption | CallSignal::Roster | CallSignal::Chat) => {
                LineClass::Speech
            }
            CallLine::Opened { .. } => LineClass::SessionStart,
            CallLine::ResumeRequested => LineClass::Resume,
            CallLine::Heard(CallSignal::Health | CallSignal::Heartbeat) => LineClass::Alive,
            CallLine::SourceEnded(_) | CallLine::UserStopped => LineClass::End,
            CallLine::PauseRequested | CallLine::Titled { .. } | CallLine::Unrecognised => {
                LineClass::Signal
            }
        }
    }
}

/// Whether a line's body holds the meeting's content: a caption, a name, a chat message or a
/// title. After a user Stop the store keeps a content line's arrival and drops its body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineContent {
    Content,
    /// Times and closed codes only: a heartbeat, a health line, a pause, a resume, an end.
    LifeOnly,
}

/// The body the store keeps for a content line said after a user Stop: when it was said, and
/// why its content is gone (decision 101).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "withheld", rename_all = "snake_case")]
pub enum WithheldLine {
    AfterUserStop { at: jiff::Timestamp },
}

impl CallLine {
    /// A line this build cannot read may hold anything, so it counts as content.
    #[must_use]
    pub const fn content(&self) -> LineContent {
        match self {
            CallLine::Opened { .. }
            | CallLine::Heard(CallSignal::Caption | CallSignal::Roster | CallSignal::Chat)
            | CallLine::Titled { .. }
            | CallLine::Unrecognised => LineContent::Content,
            CallLine::Heard(CallSignal::Health | CallSignal::Heartbeat)
            | CallLine::PauseRequested
            | CallLine::ResumeRequested
            | CallLine::SourceEnded(_)
            | CallLine::UserStopped => LineContent::LifeOnly,
        }
    }
}
