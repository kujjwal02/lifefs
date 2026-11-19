//! The call's lines in the outbox, and the platform a call key names.

use lifefs_core::{CallAudioLine, CallKey, Platform, SourceKind};
use lifefs_outbox::PendingUpload;

use crate::run::CallRun;

impl CallRun {
    /// Puts one line of the call into the outbox. `at` of the line is its observation time.
    pub(crate) fn write_line(&self, line: &CallAudioLine) {
        let observed_at = match line {
            CallAudioLine::CaptureStarted { at, .. }
            | CallAudioLine::CaptureEnded { at, .. }
            | CallAudioLine::TranscriptsComplete { at, .. } => *at,
            CallAudioLine::TranscriptWindow {
                window_started_at, ..
            } => *window_started_at,
        };
        let body = match serde_json::to_string(line) {
            Ok(body) => body,
            Err(error) => {
                tracing::error!(exception.message = %error, "call audio line did not encode");
                return;
            }
        };
        let upload = PendingUpload {
            source: SourceKind::CallAudio,
            external_id: line.external_id(),
            stream_key: self.call_key.as_str().to_owned(),
            observed_at,
            body,
        };
        if let Err(error) = self.shared.outbox.enqueue(upload) {
            tracing::error!(exception.message = %error, "call audio line was not stored");
        }
    }
}

/// A Meet code is three, four and three lowercase letters. Every other key is a huddle id.
pub(crate) fn platform_of(call_key: &CallKey) -> Platform {
    let parts: Vec<&str> = call_key.as_str().split('-').collect();
    let is_meet_code = parts.iter().map(|part| part.len()).eq([3, 4, 3])
        && parts
            .iter()
            .all(|part| part.bytes().all(|byte| byte.is_ascii_lowercase()));
    if is_meet_code {
        Platform::Meet
    } else {
        Platform::Slack
    }
}
