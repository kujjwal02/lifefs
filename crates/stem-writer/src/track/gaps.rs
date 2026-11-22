//! Silence for a gap: through the resampler for a short one, straight to the file for a long one.

use super::StemTrack;
use super::resample::RateEpoch;
use super::time_units::{
    NS_PER_S, ms_for_output, ms_from_ns, ns_for_samples, output_samples_for, samples_for_ns,
    signed_ns, whole_ns,
};
use crate::manifest::{GapCause, GapRecord};
use crate::wav::SampleOrigin;
use crate::{OUTPUT_RATE_HZ, SEGMENT_SAMPLE_LIMIT, StemWriterError};

/// Silence at least this long skips the resampler: zeros at 16 kHz cost nothing to write, and
/// minutes of input zeros through a sinc filter would cost seconds of CPU.
pub(super) const RESAMPLER_BYPASS_NS: u128 = NS_PER_S;

/// Silence of a gap that did not fit in the file before rotation. It opens the next file.
#[derive(Clone, Copy)]
pub(super) struct CarriedGap {
    pub(super) gap: GapRecord,
    pub(super) samples: u64,
}

impl StemTrack {
    pub(super) fn fill_silence(
        &mut self,
        length_ns: u128,
        cause: GapCause,
        start_host_time_ns: u64,
    ) -> Result<(), StemWriterError> {
        let gap = GapRecord {
            start_ms: self.position_ms(),
            start_host_time_ns,
            length_ms: ms_from_ns(signed_ns(length_ns)),
            cause,
        };
        tracing::warn!(
            capture.stem = %self.stem,
            gap.start_ms = gap.start_ms,
            gap.start_host_time_ns = start_host_time_ns,
            gap.length_ms = gap.length_ms,
            gap.cause = %cause,
            "stem.gap_filled"
        );
        self.new_gaps.push(gap);
        if length_ns < RESAMPLER_BYPASS_NS {
            self.gaps.push(gap);
            let silence_samples = samples_for_ns(length_ns, self.epoch.rate_hz);
            return self.queue_input(std::iter::repeat_n(
                0.0,
                usize::try_from(silence_samples).unwrap_or(0),
            ));
        }
        let rate_hz = self.epoch.rate_hz;
        self.close_epoch()?;
        self.write_gap_silence(gap, output_samples_for(length_ns))?;
        self.epoch = RateEpoch::new(
            rate_hz,
            self.wav.samples_written(),
            1.0 + self.steering.stretch,
        )?;
        Ok(())
    }

    /// Writes a gap's silence straight to the file, past the resampler, and lists it. Silence
    /// past the rotation limit carries over to open the next file.
    pub(super) fn write_gap_silence(
        &mut self,
        gap: GapRecord,
        samples: u64,
    ) -> Result<(), StemWriterError> {
        let start_ms = ms_for_output(self.wav.samples_written());
        let room = SEGMENT_SAMPLE_LIMIT.saturating_sub(self.wav.samples_written());
        let in_file = samples.min(room);
        if in_file > 0 {
            self.gaps.push(GapRecord {
                start_ms,
                length_ms: ms_for_output(in_file),
                ..gap
            });
        }
        if in_file < samples {
            self.carried_gap = Some(CarriedGap {
                gap: GapRecord {
                    start_ms: 0.0,
                    start_host_time_ns: gap.start_host_time_ns
                        + whole_ns(ns_for_samples(in_file, OUTPUT_RATE_HZ)),
                    ..gap
                },
                samples: samples - in_file,
            });
        }
        let silence = [0.0; 1_024];
        let mut silence_left = in_file;
        while silence_left > 0 {
            let count =
                usize::try_from(silence_left).map_or(silence.len(), |left| left.min(silence.len()));
            self.wav.write(
                silence.get(..count).unwrap_or(&silence),
                SampleOrigin::Inserted,
            )?;
            silence_left -= count as u64;
        }
        Ok(())
    }
}
