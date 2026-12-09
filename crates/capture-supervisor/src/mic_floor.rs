//! The mic stem's background level, to tell the user's speech from room noise on any mic and in
//! any call app. The detectors count speech in a remote silence from it: a silent remote stem
//! is a problem only while the user talks.

use capture_protocol::report_lines::MicSpeech;
use capture_protocol::{AudioReport, Stem, StemLevel};

/// A mic second this far above the noise floor is the user speaking. On 2026-11-02 a 34-minute
/// Meet call where the user mostly listened had 95% of its seconds within 6.7 dB of the floor,
/// while a call where the user talked had half its seconds 19 dB or more above it.
const SPEAKING_OVER_FLOOR_DB: f64 = 8.0;
/// How fast the floor climbs each heartbeat it is not undercut, so it follows a room that got
/// louder. 3 dB a minute keeps a minute of steady speech from lifting the floor to the voice.
const FLOOR_RISE_DB_PER_HEARTBEAT: f64 = 0.05;

/// The floor, tracked as a minimum that rises slowly.
#[derive(Debug, Clone, Copy, Default)]
pub struct MicFloor(Floor);

#[derive(Debug, Clone, Copy, Default)]
enum Floor {
    /// No mic level that is not digital silence since the mic stream opened.
    #[default]
    Unknown,
    At {
        /// The floor's level.
        dbfs: f64,
    },
}

impl MicFloor {
    /// Takes one heartbeat's mic level and says whether the user spoke in it.
    pub fn speech(&mut self, mic_level: StemLevel) -> MicSpeech {
        let rms_dbfs = match mic_level {
            StemLevel::Measured { rms_dbfs, .. } => rms_dbfs,
            StemLevel::NoFile | StemLevel::Unmeasured => return MicSpeech::Unmeasured,
        };
        // Digital silence is a gap the writer filled, not the room, so it moves no floor.
        if rms_dbfs <= stem_writer::SILENCE_DBFS {
            return MicSpeech::Quiet;
        }
        let floor_dbfs = match self.0 {
            Floor::Unknown => rms_dbfs,
            Floor::At { dbfs } => rms_dbfs.min(dbfs + FLOOR_RISE_DB_PER_HEARTBEAT),
        };
        self.0 = Floor::At { dbfs: floor_dbfs };
        if rms_dbfs > floor_dbfs + SPEAKING_OVER_FLOOR_DB {
            MicSpeech::Speaking
        } else {
            MicSpeech::Quiet
        }
    }

    /// Takes one helper report. A mic stream that starts to deliver, from another mic or in
    /// another segment, has a background of its own, so the floor is forgotten.
    pub fn note_report(&mut self, report: &AudioReport) {
        match report {
            AudioReport::Recording {
                stream: Stem::Mic, ..
            }
            | AudioReport::DeviceChanged {
                stream: Stem::Mic, ..
            } => self.0 = Floor::Unknown,
            AudioReport::Recording {
                stream: Stem::Remote,
                ..
            }
            | AudioReport::DeviceChanged {
                stream: Stem::Remote,
                ..
            }
            | AudioReport::Gap { .. }
            | AudioReport::Heartbeat { .. }
            | AudioReport::Rotated { .. }
            | AudioReport::StreamLost { .. }
            | AudioReport::MicUnavailable { .. }
            | AudioReport::Permission { .. }
            | AudioReport::SystemSleep { .. }
            | AudioReport::SystemWake
            | AudioReport::Stopped { .. }
            | AudioReport::Error { .. } => {}
        }
    }
}
