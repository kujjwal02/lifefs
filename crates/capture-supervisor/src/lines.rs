//! The call's lines in the outbox, and the platform a call key names.

use lifefs_core::{CallAudioLine, CallKey, Platform, SourceKind};
use lifefs_outbox::{Outbox, PendingUpload};

use crate::run::CallRun;

/// The outbox did not take a line. The log has the reason.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LineNotStored;

impl CallRun {
    /// Puts one line of the call into the outbox.
    pub(crate) fn write_line(&self, line: &CallAudioLine) -> Result<(), LineNotStored> {
        store_line(&self.shared.outbox, &self.call_key, line)
    }
}

/// Puts one line of `call_key` into the outbox. `at` of the line is its observation time.
pub(crate) fn store_line(
    outbox: &Outbox,
    call_key: &CallKey,
    line: &CallAudioLine,
) -> Result<(), LineNotStored> {
    let observed_at = match line {
        CallAudioLine::CaptureStarted { at, .. }
        | CallAudioLine::CaptureEnded { at, .. }
        | CallAudioLine::TranscriptsComplete { at, .. }
        | CallAudioLine::Diarization { at, .. } => *at,
        CallAudioLine::MediaFinalized { at, .. }
        | CallAudioLine::MediaFinalizeFailed { at, .. }
        | CallAudioLine::MediaArchived { at, .. }
        | CallAudioLine::MediaPurged { at, .. }
        | CallAudioLine::MediaPurgeKept { at, .. }
        | CallAudioLine::MediaRestored { at, .. }
        | CallAudioLine::MediaErased { at, .. } => at.timestamp(),
        CallAudioLine::TranscriptWindow {
            window_started_at, ..
        } => *window_started_at,
    };
    let body = encoded(line)?;
    let upload = PendingUpload {
        source: SourceKind::CallAudio,
        external_id: line.external_id(),
        stream_key: call_key.as_str().to_owned(),
        observed_at,
        body,
    };
    match outbox.enqueue(upload) {
        Ok(_) => Ok(()),
        Err(error) => {
            tracing::error!(exception.message = %error, "call audio line was not stored");
            Err(LineNotStored)
        }
    }
}

fn encoded(line: &CallAudioLine) -> Result<String, LineNotStored> {
    serde_json::to_string(line).map_err(|error| {
        tracing::error!(exception.message = %error, "call audio line did not encode");
        LineNotStored
    })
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
