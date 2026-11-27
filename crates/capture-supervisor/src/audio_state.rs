//! What one call's audio is doing, as the app shows it, and the lines a long outage owes: one
//! when the quick restarts did not bring the audio back, one when the outage ends. The app
//! gets a notice for the start and for a steady run's end.

use std::sync::{Arc, Mutex, PoisonError};

use capture_protocol::AudioOutageEnd;
use jiff::Timestamp;

use crate::CaptureReport;
use crate::lifecycle::{CaptureProcess, Outage, Recovery};
use crate::run::CallRun;

/// What one call's audio is doing now. Each move of the call's capture writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallAudioState {
    /// A helper starts and has recorded nothing yet: at the call's start, a resume or a wake.
    Starting,
    Recording,
    /// A helper failed at `since` and the quick restarts run, seconds apart.
    Restarting {
        since: Timestamp,
    },
    /// The audio has been down since `since` and the quick restarts did not bring it back. A
    /// restart runs every [`crate::AUDIO_LATE_DELAY`], and 1.5 s after a device change, until
    /// the call ends.
    Down {
        since: Timestamp,
    },
    /// The Mac sleeps. The helper records again at the wake.
    Asleep,
    /// The user paused the call, so nothing records.
    Paused,
    /// The call ended and its capture closes.
    Ending,
}

impl CallAudioState {
    const fn of(process: CaptureProcess) -> Self {
        match process {
            CaptureProcess::Spawning {
                recovery: Recovery::Fresh,
                ..
            } => Self::Starting,
            CaptureProcess::Spawning {
                recovery: Recovery::From(outage),
                ..
            }
            | CaptureProcess::Restarting { outage, .. } => match outage {
                Outage::Brief { since } => Self::Restarting { since },
                Outage::Long { since } => Self::Down { since },
            },
            CaptureProcess::Recording { .. } => Self::Recording,
            CaptureProcess::Asleep { .. } => Self::Asleep,
            CaptureProcess::Pausing | CaptureProcess::Paused => Self::Paused,
            CaptureProcess::Idle | CaptureProcess::Stopping => Self::Ending,
        }
    }
}

/// The audio state the call thread writes and the app reads.
#[derive(Debug, Clone)]
pub(crate) struct SharedAudioState(Arc<Mutex<CallAudioState>>);

impl SharedAudioState {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Mutex::new(CallAudioState::Starting)))
    }

    pub(crate) fn read(&self) -> CallAudioState {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self, state: CallAudioState) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = state;
    }
}

impl CallRun {
    /// Writes the audio state after a move, and logs a long outage when it starts and when it
    /// ends. Only a steady run's end is reported to the app: a pause or a stop was the owner's
    /// choice, so no notice says the audio is back.
    pub(crate) fn note_moved(&self, from: CaptureProcess, to: CaptureProcess) {
        self.audio_state.write(CallAudioState::of(to));
        match OutageMove::of(from, to) {
            OutageMove::Began { since } => self.report_down(since),
            OutageMove::Ended(AudioOutageEnd::Recorded) => self.report_back(),
            OutageMove::Ended(end @ (AudioOutageEnd::Paused | AudioOutageEnd::Stopped)) => {
                log_outage_closed(end);
            }
            OutageMove::Unchanged => {}
        }
    }

    // Each tracing call expands to several branches, so each report has its own function.
    fn report_down(&self, since: Timestamp) {
        tracing::warn!(
            event.name = "capture.audio.down",
            audio.outage_since = %since,
            "call audio is down after the quick restarts"
        );
        self.report(CaptureReport::AudioDown {
            call_key: self.call_key.clone(),
        });
    }

    fn report_back(&self) {
        tracing::info!(
            event.name = "capture.audio.back",
            audio.outage_end = %AudioOutageEnd::Recorded,
            "call audio has recorded steadily after a long outage"
        );
        self.report(CaptureReport::AudioBack {
            call_key: self.call_key.clone(),
        });
    }
}

/// The detectors close the outage on this line whatever ended it, so a pause or a stop does not
/// leave the call's audio down in their view.
fn log_outage_closed(end: AudioOutageEnd) {
    tracing::info!(
        event.name = "capture.audio.back",
        audio.outage_end = %end,
        "a long call audio outage ended with no recording"
    );
}

/// What one move did to a long outage, for its line.
enum OutageMove {
    Began { since: Timestamp },
    Ended(AudioOutageEnd),
    Unchanged,
}

impl OutageMove {
    const fn of(from: CaptureProcess, to: CaptureProcess) -> Self {
        match (long_outage_since(from), long_outage_since(to)) {
            (None, Some(since)) => Self::Began { since },
            (Some(_), None) => match to {
                CaptureProcess::Recording {
                    recovery: Recovery::Fresh,
                } => Self::Ended(AudioOutageEnd::Recorded),
                CaptureProcess::Pausing | CaptureProcess::Paused => {
                    Self::Ended(AudioOutageEnd::Paused)
                }
                CaptureProcess::Stopping | CaptureProcess::Idle => {
                    Self::Ended(AudioOutageEnd::Stopped)
                }
                // The lifecycle keeps the outage on every other move out of one.
                CaptureProcess::Spawning { .. }
                | CaptureProcess::Recording { .. }
                | CaptureProcess::Asleep { .. }
                | CaptureProcess::Restarting { .. } => Self::Unchanged,
            },
            (None, None) | (Some(_), Some(_)) => Self::Unchanged,
        }
    }
}

/// When the long outage `process` carries began. `None` when it carries none.
const fn long_outage_since(process: CaptureProcess) -> Option<Timestamp> {
    match process {
        CaptureProcess::Restarting {
            outage: Outage::Long { since },
            ..
        }
        | CaptureProcess::Spawning {
            recovery: Recovery::From(Outage::Long { since }),
            ..
        }
        | CaptureProcess::Asleep {
            recovery: Recovery::From(Outage::Long { since }),
            ..
        }
        | CaptureProcess::Recording {
            recovery: Recovery::From(Outage::Long { since }),
        } => Some(since),
        CaptureProcess::Idle
        | CaptureProcess::Spawning { .. }
        | CaptureProcess::Recording { .. }
        | CaptureProcess::Asleep { .. }
        | CaptureProcess::Pausing
        | CaptureProcess::Paused
        | CaptureProcess::Stopping
        | CaptureProcess::Restarting { .. } => None,
    }
}
