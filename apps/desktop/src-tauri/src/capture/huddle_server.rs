//! The server's view of the huddle the reader records. When the server ends the huddle's call
//! while the huddle still records, the end is handed back as a Meet session's is, so a Stop from
//! another client stops the huddle as the menu's Stop does.

use std::collections::BTreeMap;

use jiff::Timestamp;
use lifefs_core::{CallKey, SourceKind};

use super::call_audio::CaptureWish;
use super::server_view::{ServerEnd, ServerEndCause, ServerView, SessionCapture, log_server_view};

/// The huddle the reader last reported, with what the server said about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum HuddleServer {
    NoHuddle,
    Followed {
        /// The huddle id, which is also the huddle's session id on the server.
        call_key: CallKey,
        /// The reconcile that first saw the huddle. A read that began before it says nothing.
        seen_at: Timestamp,
        wish: CaptureWish,
        server: ServerView,
    },
}

impl HuddleServer {
    /// Takes the reader's huddle at a reconcile. A new huddle starts unlisted.
    pub(super) fn see(&mut self, huddle: Option<&(CallKey, CaptureWish)>, now: Timestamp) {
        match (&mut *self, huddle) {
            (Self::Followed { call_key, wish, .. }, Some((seen_key, seen_wish)))
                if call_key == seen_key =>
            {
                *wish = *seen_wish;
            }
            (Self::NoHuddle | Self::Followed { .. }, Some((call_key, wish))) => {
                *self = Self::Followed {
                    call_key: call_key.clone(),
                    seen_at: now,
                    wish: *wish,
                    server: ServerView::Unlisted,
                };
            }
            (Self::NoHuddle | Self::Followed { .. }, None) => *self = Self::NoHuddle,
        }
    }

    /// Takes one read of the server's live huddle calls, made at `read_at`, as the call id of
    /// each session they hold. Returns the end when the read ended the huddle's call while the
    /// huddle recorded; a huddle the user stopped already gives none.
    pub(super) fn take_server_read(
        &mut self,
        listed: &BTreeMap<String, String>,
        read_at: Timestamp,
    ) -> Option<ServerEnd> {
        let Self::Followed {
            call_key,
            seen_at,
            wish,
            server,
        } = self
        else {
            return None;
        };
        if *seen_at >= read_at {
            return None;
        }
        let (next, ended_call) = server.after_read(listed.get(call_key.as_str()));
        log_server_view(SourceKind::SlackHuddle, server, &next);
        *server = next;
        let call_id = ended_call?;
        match wish {
            CaptureWish::Record => Some(ServerEnd {
                source: SourceKind::SlackHuddle,
                session_id: call_key.as_str().to_owned(),
                call_id,
                capture: SessionCapture::Capturing,
            }),
            CaptureWish::Hold | CaptureWish::Ended => None,
        }
    }

    /// Takes why the server ended `call_id`. The huddle's audio follows the reader's cursor,
    /// which a Stop moves, so the cause only changes the view.
    pub(super) fn take_end_cause(&mut self, call_id: &str, cause: ServerEndCause) {
        if let Self::Followed { server, .. } = self {
            let next = server.with_end_cause(call_id, cause);
            log_server_view(SourceKind::SlackHuddle, server, &next);
            *server = next;
        }
    }
}
