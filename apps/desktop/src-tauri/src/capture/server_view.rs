//! What the server's live call list says about one session that captures on this Mac. Meet
//! sessions and the huddle both follow it, so a Stop from another client reaches either one
//! through `call_stop::follow_server_end`, which reads why the call ended and hands the cause
//! back here.

use lifefs_core::{ClosedSet as _, SourceKind};

use crate::server_replies::CallTransitionViewCause;

/// What the server's live call list said about a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ServerView {
    /// No read since the session started listed it. Its lines may not have reached the server
    /// yet, so an absence says nothing.
    Unlisted,
    /// The live call `call_id` of the server holds the session.
    Listed { call_id: String },
    /// A read omitted the session after one listed it: the server ended its call `call_id`,
    /// for `cause`. The server attaches a session again at its next line, so a read that lists
    /// it again brings it back.
    Ended {
        call_id: String,
        cause: ServerEndCause,
    },
}

/// Why the server ended a session's call, from the call's transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerEndCause {
    /// Not read yet, or the read failed. The audio is held until the cause reads or the server
    /// lists the session again, since the end may be a Stop.
    Unread,
    /// The user stopped the call from any client. Only this end stops the session's capture.
    UserStopped,
    /// A split, a sibling's leave or the idle sweep. The session's next lines join or open a
    /// call, so its capture goes on.
    NotStopped,
}

impl ServerEndCause {
    pub const fn of(cause: CallTransitionViewCause) -> Self {
        match cause {
            CallTransitionViewCause::UserStopped => Self::UserStopped,
            CallTransitionViewCause::Heard
            | CallTransitionViewCause::PauseRequested
            | CallTransitionViewCause::ResumeRequested
            | CallTransitionViewCause::SourceEnded
            | CallTransitionViewCause::IdleChecked
            | CallTransitionViewCause::Rejoined
            | CallTransitionViewCause::SessionStartedAfterSilence
            | CallTransitionViewCause::NextMeetingSplit => Self::NotStopped,
        }
    }
}

/// Whether the session still captured when the server ended its call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionCapture {
    /// A Stop from another client is relayed to it.
    Capturing,
    /// The user stopped it on this Mac already, so no stop is relayed.
    StoppedOnMac,
}

/// What the server's view does to a session's audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ServerAudio {
    /// The server lists the session, or ended its call for a reason that is no Stop: the
    /// session's own lines decide.
    FollowsSession,
    /// The end's cause is not known yet.
    Held,
    /// The user stopped the call: the session's capture stops.
    Stopped,
}

/// A session whose call the server ended while it still captured on this Mac.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ServerEnd {
    pub(super) source: SourceKind,
    pub(super) session_id: String,
    /// The call the last read listed the session under.
    pub(super) call_id: String,
    pub(super) capture: SessionCapture,
}

impl ServerView {
    /// The view after one read that lists the session under `listed`, and the call that read
    /// ended: the one the previous read listed the session under.
    pub(super) fn after_read(&self, listed: Option<&String>) -> (Self, Option<String>) {
        match (self, listed) {
            (Self::Unlisted | Self::Listed { .. } | Self::Ended { .. }, Some(call_id)) => (
                Self::Listed {
                    call_id: call_id.clone(),
                },
                None,
            ),
            (Self::Unlisted, None) => (Self::Unlisted, None),
            (ended @ Self::Ended { .. }, None) => (ended.clone(), None),
            (Self::Listed { call_id }, None) => (
                Self::Ended {
                    call_id: call_id.clone(),
                    cause: ServerEndCause::Unread,
                },
                Some(call_id.clone()),
            ),
        }
    }

    /// The view once the end of `ended_call` read as `cause`. A view that moved on since the
    /// read began (listed again, or ended in another call) keeps its own state.
    pub(super) fn with_end_cause(&self, ended_call: &str, cause: ServerEndCause) -> Self {
        match self {
            Self::Ended { call_id, .. } if call_id == ended_call => Self::Ended {
                call_id: call_id.clone(),
                cause,
            },
            Self::Unlisted | Self::Listed { .. } | Self::Ended { .. } => self.clone(),
        }
    }

    pub(super) const fn audio(&self) -> ServerAudio {
        match self {
            Self::Unlisted
            | Self::Listed { .. }
            | Self::Ended {
                cause: ServerEndCause::NotStopped,
                ..
            } => ServerAudio::FollowsSession,
            Self::Ended {
                cause: ServerEndCause::Unread,
                ..
            } => ServerAudio::Held,
            Self::Ended {
                cause: ServerEndCause::UserStopped,
                ..
            } => ServerAudio::Stopped,
        }
    }

    const fn name(&self) -> &'static str {
        match self {
            Self::Unlisted => "unlisted",
            Self::Listed { .. } => "listed",
            Self::Ended {
                cause: ServerEndCause::Unread,
                ..
            } => "ended",
            Self::Ended {
                cause: ServerEndCause::UserStopped,
                ..
            } => "user_stopped",
            Self::Ended {
                cause: ServerEndCause::NotStopped,
                ..
            } => "ended_not_stopped",
        }
    }
}

/// Logs a move between views of a session of `source`.
pub(super) fn log_server_view(source: SourceKind, from: &ServerView, to: &ServerView) {
    if from.name() == to.name() {
        return;
    }
    tracing::info!(
        lifecycle.name = "session_server_view",
        source.kind = source.as_str(),
        lifecycle.from = from.name(),
        lifecycle.to = to.name(),
        "the server's view of a session changed"
    );
}
