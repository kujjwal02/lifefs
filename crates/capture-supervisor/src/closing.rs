//! Closing the call's helpers: at a pause, at a stop and after an audio failure.

use std::time::{Duration, Instant};

use capture_protocol::AudioCommand;

use crate::helper::HelperExit;
use crate::helper_slot::HelperRole;
use crate::lifecycle::HelperStop;
use crate::run::{CallRun, PAUSE_LIMIT, STOP_LIMIT};
use crate::segments::SegmentEnd;
use crate::stop_cut::CutHold;
use crate::video::VideoClose;

/// Why the call's helpers close, which sets how long each may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HelperClose {
    /// `stop` is what the state before the pause said the audio helper needs.
    Pause(HelperStop),
    Stop(HelperStop),
    /// The audio helper failed: it is killed at once.
    Failed,
}

/// How the audio helper is closed.
enum AudioClose {
    Kill,
    By { limit: Duration, stop: HelperStop },
}

impl HelperClose {
    const fn audio(self) -> AudioClose {
        match self {
            Self::Pause(stop) => AudioClose::By {
                limit: PAUSE_LIMIT,
                stop,
            },
            Self::Stop(stop) => AudioClose::By {
                limit: STOP_LIMIT,
                stop,
            },
            Self::Failed => AudioClose::Kill,
        }
    }

    const fn video(self) -> VideoClose {
        match self {
            Self::Pause(_) => VideoClose::Pause,
            Self::Stop(_) => VideoClose::Stop,
            Self::Failed => VideoClose::AudioFailed,
        }
    }
}

impl CallRun {
    /// Closes the helpers, if they run, by the limit of `close`, ends the segment rows and runs a
    /// held Stop's cut. Both helpers get their stop first and close side by side on one deadline.
    /// When this returns no process writes to the folder.
    pub(crate) fn drop_helper(&mut self, close: HelperClose) {
        let began = Instant::now();
        self.silence.reset();
        // Lines the closed helper already queued are stale.
        self.generation += 1;
        let video_stop = self.ask_video_to_stop();
        let end = match (self.helper.take(), close.audio()) {
            (Some(helper), AudioClose::Kill) => {
                helper.kill();
                SegmentEnd::Interrupted
            }
            (Some(helper), AudioClose::By { limit, stop }) => {
                let exit = match stop {
                    HelperStop::Send => helper.close(&AudioCommand::Stop, began + limit),
                    HelperStop::Skip => helper.wait_closed(began + limit),
                };
                match exit {
                    HelperExit::Clean => SegmentEnd::Closed,
                    HelperExit::Forced => SegmentEnd::Interrupted,
                }
            }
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
        self.run_held_cut(CutHold::in_state(self.state));
    }

    fn repair_folder(&self) {
        if let Err(error) = stem_writer::repair_folder(&self.folder) {
            tracing::warn!(exception.message = %error, "call folder repair failed");
        }
    }
}
