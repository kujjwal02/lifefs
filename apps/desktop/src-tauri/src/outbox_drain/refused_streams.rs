//! "Part of a Meet call not recorded" and "Part of a Slack huddle not recorded" (decision 134):
//! one notification for each Meet or huddle stream with a row the server refuses for good.
//! meeting-capture told it when it could not store a finished call log; lifefs has no such logs
//! (decision 8), and a refused row is the one way a call's captions never reach the server. One
//! refused row loses only its own captions, and the rest of the stream may be stored, so the
//! words name a part of the call.

use std::collections::VecDeque;

use lifefs_core::SourceKind;
use lifefs_outbox::{PendingUpload, RowFault};
use tauri::AppHandle;

use crate::notifications::{self, CAPTURE_ALERT_ID, NoteAlert};

/// Streams up to this many keep their notice, so a stream refused row after row notifies once
/// while the list stays small for the app's whole run.
const KEPT_STREAMS: usize = 64;

/// The call sources whose refused rows lose a call's captions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CallStream {
    Meet,
    SlackHuddle,
}

impl CallStream {
    const fn of(source: SourceKind) -> Option<Self> {
        match source {
            SourceKind::Meet => Some(Self::Meet),
            SourceKind::SlackHuddle => Some(Self::SlackHuddle),
            SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => None,
        }
    }

    const fn heading(self) -> &'static str {
        match self {
            Self::Meet => "Part of a Meet call not recorded",
            Self::SlackHuddle => "Part of a Slack huddle not recorded",
        }
    }
}

/// Why the server refused a row, as the user reads it. `None` for a conflict: the server holds
/// other bytes under the row's key, so that part has a record and "not recorded" would be false.
const fn refusal_words(fault: RowFault) -> Option<&'static str> {
    match fault {
        RowFault::Invalid => Some("The server refused some of its captions as invalid."),
        RowFault::TooLarge => Some("The server refused some of its captions as too large."),
        RowFault::Conflict => None,
    }
}

/// The stream keys already told of, newest last.
pub(super) struct RefusedStreams {
    app: AppHandle,
    told: VecDeque<String>,
}

impl RefusedStreams {
    pub(super) const fn new(app: AppHandle) -> Self {
        Self {
            app,
            told: VecDeque::new(),
        }
    }

    /// Notifies once for the stream of `upload`, which the server refused for `fault`, when the
    /// refusal loses a call's captions.
    pub(super) fn follow(&mut self, upload: &PendingUpload, fault: RowFault) {
        let (Some(stream), Some(words)) = (CallStream::of(upload.source), refusal_words(fault))
        else {
            return;
        };
        if self.told.contains(&upload.stream_key) {
            return;
        }
        self.told.push_back(upload.stream_key.clone());
        while self.told.len() > KEPT_STREAMS {
            self.told.pop_front();
        }
        log_told(upload.source, fault);
        let alert = NoteAlert {
            title: stream.heading().to_owned(),
            body: format!("{words} The refused rows stay in this Mac's outbox."),
            click_target: CAPTURE_ALERT_ID.to_owned(),
        };
        let app = self.app.clone();
        tauri::async_runtime::spawn(async move {
            // `send` logs its own failure.
            notifications::send(&app, alert).await.ok();
        });
    }
}

// The stream key names a meeting session, so it stays out of the line.
fn log_told(source: SourceKind, fault: RowFault) {
    tracing::warn!(
        notice.kind = "outbox.call_not_recorded",
        source.kind = source.to_string(),
        error.kind = fault.name(),
        "a call not recorded reached the user"
    );
}
