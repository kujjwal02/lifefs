//! A mic stream opened beside the recording one, and what it hands the stem at takeover.

use std::time::{Duration, Instant};

use capture::{BufferStamp, MicStream, StemReader};
use capture_protocol::DeviceChangeCause;

use super::Delivery;

/// A new mic stream that delivers only digital zeros this long after its first buffer takes
/// over anyway: the rule chose it, and the old one may be gone.
const MIC_SWAP_SILENCE_LIMIT: Duration = Duration::from_secs(2);
/// A new mic stream with no buffer by this long after its open is dropped.
const MIC_SWAP_FIRST_BUFFER_LIMIT: Duration = Duration::from_secs(5);

/// What a new mic stream is ready for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CandidateState {
    Waiting,
    Ready,
    /// No buffer within 5 s of its open.
    NoBuffers,
}

/// A mic stream opened beside the recording one. It records nothing until it takes over.
pub(crate) struct MicCandidate {
    pub stream: MicStream,
    pub reader: StemReader,
    pub cause: DeviceChangeCause,
    stamps: Vec<BufferStamp>,
    samples: Vec<f32>,
    /// Stream index of the first sample that is not exactly zero.
    first_sound_index: Option<u64>,
    opened_at: Instant,
    first_buffer_at: Option<Instant>,
    delivery: Delivery,
}

/// What a candidate hands the stem at takeover: its buffers from the switch point on,
/// renumbered from 0, and how many of its samples were dropped before that point.
pub(crate) struct Takeover {
    pub stream: MicStream,
    pub reader: StemReader,
    pub stamps: Vec<BufferStamp>,
    pub samples: Vec<f32>,
    pub dropped_samples: u64,
}

impl MicCandidate {
    pub(crate) fn new(stream: MicStream, reader: StemReader, cause: DeviceChangeCause) -> Self {
        Self {
            stream,
            reader,
            cause,
            stamps: Vec::new(),
            samples: Vec::new(),
            first_sound_index: None,
            opened_at: Instant::now(),
            first_buffer_at: None,
            delivery: Delivery::of_new_candidate(),
        }
    }

    pub(crate) fn collect(&mut self) {
        match self.delivery {
            Delivery::Recorded => {}
            Delivery::Discarded => {
                self.reader.drain(|_| {}, |_| {});
                return;
            }
        }
        let start = self.samples.len();
        let (stamps, samples) = (&mut self.stamps, &mut self.samples);
        self.reader.drain(
            |stamp| stamps.push(stamp),
            |chunk| samples.extend_from_slice(chunk),
        );
        if self.first_buffer_at.is_none() && !self.stamps.is_empty() {
            self.first_buffer_at = Some(Instant::now());
        }
        if self.first_sound_index.is_none()
            && let Some(offset) = self.samples.iter().skip(start).position(|&s| s != 0.0)
        {
            self.first_sound_index = Some((start + offset) as u64);
        }
    }

    /// Ready on its first non-zero buffer, or after 2 s of zeros from its first buffer. A lost
    /// mic's stream delivers nothing, so the new one takes over on its first buffer.
    pub(crate) fn state(&self, now: Instant) -> CandidateState {
        let Some(first_buffer_at) = self.first_buffer_at else {
            return if now.duration_since(self.opened_at) >= MIC_SWAP_FIRST_BUFFER_LIMIT {
                CandidateState::NoBuffers
            } else {
                CandidateState::Waiting
            };
        };
        let is_ready = self.first_sound_index.is_some()
            || self.cause != DeviceChangeCause::MicPickChanged
            || now.duration_since(first_buffer_at) >= MIC_SWAP_SILENCE_LIMIT;
        if is_ready {
            CandidateState::Ready
        } else {
            CandidateState::Waiting
        }
    }

    pub(crate) fn has_sound(&self) -> bool {
        self.first_sound_index.is_some()
    }

    /// Keeps the buffers from the first one that holds sound and starts at or after
    /// `old_end_ns`, where the old stream's last buffer ended. Earlier ones are the device
    /// warming up, or time the old stream already covers.
    pub(crate) fn take_over(self, old_end_ns: Option<u64>) -> Takeover {
        let first_sound_index = self.first_sound_index.unwrap_or(0);
        let kept_from = self.stamps.iter().position(|stamp| {
            let end_index = stamp.sample_index + u64::from(stamp.accepted_count);
            end_index > first_sound_index
                && old_end_ns.is_none_or(|old_end| stamp.host_time_ns >= old_end)
        });
        let kept = kept_from
            .and_then(|index| self.stamps.get(index..))
            .unwrap_or_default();
        let (dropped_samples, stamps) = match kept.first() {
            Some(first) => {
                let dropped = first.sample_index;
                let stamps = kept
                    .iter()
                    .map(|stamp| BufferStamp {
                        sample_index: stamp.sample_index - dropped,
                        ..*stamp
                    })
                    .collect();
                (dropped, stamps)
            }
            None => (self.samples.len() as u64, Vec::new()),
        };
        let dropped_len = usize::try_from(dropped_samples).unwrap_or(self.samples.len());
        let samples = self.samples.get(dropped_len..).unwrap_or_default().to_vec();
        Takeover {
            stream: self.stream,
            reader: self.reader,
            stamps,
            samples,
            dropped_samples,
        }
    }
}

/// When the end of a buffer falls in host time.
pub(crate) fn buffer_end_ns(stamp: &BufferStamp) -> u64 {
    if stamp.sample_rate_hz == 0 {
        return stamp.host_time_ns;
    }
    let length_ns = u64::from(stamp.frame_count) * 1_000_000_000 / u64::from(stamp.sample_rate_hz);
    stamp.host_time_ns + length_ns
}
