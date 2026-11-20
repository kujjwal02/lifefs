//! Closing the call's helpers: at a pause, at a stop and after an audio failure.

use std::time::{Duration, Instant};

use capture_protocol::AudioCommand;

use crate::helper::HelperExit;
use crate::helper_slot::HelperRole;
use crate::run::{CallRun, PAUSE_LIMIT, STOP_LIMIT};
use crate::segments::SegmentEnd;
use crate::video::VideoClose;

/// Why the call's helpers close, which sets how long each may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HelperClose {
    Pause,
    Stop,
    /// The audio helper failed: it is killed at once.
    Failed,
}

impl HelperClose {
    /// The audio helper's limit, or `None` for a kill at once.
    const fn audio_limit(self) -> Option<Duration> {
        match self {
            Self::Pause => Some(PAUSE_LIMIT),
            Self::Stop => Some(STOP_LIMIT),
            Self::Failed => None,
        }
    }

    const fn video(self) -> VideoClose {
        match self {
            Self::Pause => VideoClose::Pause,
            Self::Stop => VideoClose::Stop,
            Self::Failed => VideoClose::AudioFailed,
        }
    }
}

impl CallRun {
    /// Closes the helpers, if they run, by the limit of `close`, and ends the segment rows. Both
    /// get their stop first and close side by side on one deadline. When this returns no process
    /// writes to the folder.
    pub(crate) fn drop_helper(&mut self, close: HelperClose) {
        let began = Instant::now();
        self.silence.reset();
        // Lines the closed helper already queued are stale.
        self.generation += 1;
        let video_stop = self.ask_video_to_stop();
        let end = match (self.helper.take(), close.audio_limit()) {
            (Some(helper), None) => {
                helper.kill();
                SegmentEnd::Interrupted
            }
            (Some(helper), Some(limit)) => match helper.close(&AudioCommand::Stop, began + limit) {
                HelperExit::Clean => SegmentEnd::Closed,
                HelperExit::Forced => SegmentEnd::Interrupted,
            },
            (None, _) => SegmentEnd::Interrupted,
        };
        self.close_video(video_stop, close.video(), began);
        self.helper_slot.note_gone(HelperRole::Audio);
        match end {
            SegmentEnd::Closed => {}
            // A killed writer leaves a WAV header that does not match the file.
            SegmentEnd::Interrupted => self.repair_folder(),
        }
        if let Err(error) = self.shared.segments.end_all(&self.folder, end) {
            tracing::warn!(exception.message = %error, "segment rows were not ended");
        }
    }

    fn repair_folder(&self) {
        if let Err(error) = stem_writer::repair_folder(&self.folder) {
            tracing::warn!(exception.message = %error, "call folder repair failed");
        }
    }
}
