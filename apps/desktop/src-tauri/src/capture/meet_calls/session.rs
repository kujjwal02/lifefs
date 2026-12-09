//! One Meet session this Mac follows, and what its tab's own lines say about recording.

use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::CallKey;

use super::super::call_audio::CaptureWish;
use super::super::server_view::{ServerAudio, ServerView};
use super::SILENT_SESSION_AFTER;
use crate::call_stop::mac_sessions::MacRecording;

/// Whether the tab records, as its own lines say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TabRecording {
    Recording,
    StoppedByUser,
    /// A line of the session did not read: it may have been a stop. Held until the tab says it
    /// records again (fails closed).
    Unread,
}

/// A Meet session this Mac follows, for the menu's Stop and Resume rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveMeetSession {
    pub session_id: String,
    /// The Meet title, or the meeting code when the tab read none.
    pub title: String,
    pub recording: MacRecording,
}

#[derive(Debug, Clone)]
pub(super) struct MeetSession {
    pub(super) call_key: CallKey,
    pub(super) title: String,
    pub(super) tab: TabRecording,
    pub(super) started_at: Timestamp,
    pub(super) last_line_at: Timestamp,
    pub(super) server: ServerView,
}

impl MeetSession {
    /// A Meet call declined at its start has no lines here, since the host refused them all,
    /// so only the tab's own state decides.
    pub(super) const fn wish(&self) -> CaptureWish {
        match self.tab {
            TabRecording::Recording => CaptureWish::Record,
            TabRecording::StoppedByUser | TabRecording::Unread => CaptureWish::Hold,
        }
    }

    /// The menu's view of the session. A tab the popup or the menu stopped, or whose server call
    /// another client stopped, is stopped. A tab whose line did not read records here, so the
    /// menu still offers its Stop. A tab silent past `SILENT_SESSION_AFTER` gets no Stop row, and
    /// a Stop of it stays resumable until the session is dropped.
    pub(super) fn menu_recording(&self, now: Timestamp) -> MacRecording {
        if self.silence(now) >= SILENT_SESSION_AFTER {
            return MacRecording::Stopped;
        }
        match (self.tab, self.server.audio()) {
            (
                TabRecording::Recording | TabRecording::Unread,
                ServerAudio::FollowsSession | ServerAudio::Held,
            ) => MacRecording::Recording,
            (TabRecording::Recording | TabRecording::Unread, ServerAudio::Stopped)
            | (
                TabRecording::StoppedByUser,
                ServerAudio::FollowsSession | ServerAudio::Held | ServerAudio::Stopped,
            ) => MacRecording::Stopped,
        }
    }

    pub(super) fn silence(&self, now: Timestamp) -> Duration {
        now.duration_since(self.last_line_at).unsigned_abs()
    }
}
