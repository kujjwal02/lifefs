//! What the server's live call list says about one session that captures on this Mac. Meet
//! sessions and the huddle both follow it, so a Stop from another client reaches either one
//! through `call_stop::follow_server_end`.

use lifefs_core::{ClosedSet as _, SourceKind};

/// What the server's live call list said about a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ServerView {
    /// No read since the session started listed it. Its lines may not have reached the server
    /// yet, so an absence says nothing.
    Unlisted,
    /// The live call `call_id` of the server holds the session.
    Listed { call_id: String },
    /// A read omitted the session after one listed it: the server ended its call. The server
    /// attaches a session again at its next line, so a read that lists it again brings it back.
    Ended,
}

/// A session whose call the server ended while it still captured on this Mac.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ServerEnd {
    pub(super) source: SourceKind,
    pub(super) session_id: String,
    /// The call the last read listed the session under.
    pub(super) call_id: String,
}

impl ServerView {
    /// The view after one read that lists the session under `listed`, and the call that read
    /// ended: the one the previous read listed the session under.
    pub(super) fn after_read(&self, listed: Option<&String>) -> (Self, Option<String>) {
        match (self, listed) {
            (Self::Unlisted | Self::Listed { .. } | Self::Ended, Some(call_id)) => (
                Self::Listed {
                    call_id: call_id.clone(),
                },
                None,
            ),
            (Self::Unlisted, None) => (Self::Unlisted, None),
            (Self::Ended, None) => (Self::Ended, None),
            (Self::Listed { call_id }, None) => (Self::Ended, Some(call_id.clone())),
        }
    }

    const fn name(&self) -> &'static str {
        match self {
            Self::Unlisted => "unlisted",
            Self::Listed { .. } => "listed",
            Self::Ended => "ended",
        }
    }
}

/// Logs a move between views of a session of `source`.
pub(super) fn log_server_view(source: SourceKind, from: &ServerView, to: &ServerView) {
    if std::mem::discriminant(from) == std::mem::discriminant(to) {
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
