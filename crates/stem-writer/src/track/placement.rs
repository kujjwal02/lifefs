//! Placing held samples at their host time: stamps, drift, stalls and runs ahead.

use rubato::Adjustable;
use stem_timing::BufferStamp;

use super::StemTrack;
use super::steering::DRIFT_LIMIT_NS;
use super::time_units::{ms_from_ns, ns_for_samples, signed_ns, u128_from_f64, whole_ns};
use crate::manifest::{AheadRecord, GapCause};
use crate::{OUTPUT_RATE_HZ, StemWriterError};

/// A run ahead ends once the file is back within this of host time.
pub(super) const AHEAD_CLOSED_NS: i128 = 1_000_000;

/// Samples without a stamp wait this long for one, then go into the file unplaced. Only an
/// untimed device or a lost stamp makes them wait this long.
pub(super) const HOLD_LIMIT_MS: u64 = 500;

impl StemTrack {
    /// The low-passed drift, or the raw one before steering has run.
    pub(super) fn filtered_drift_ns(&self) -> Option<i128> {
        self.steering.filtered_drift_ns().or(self.drift_ns)
    }

    pub(super) fn received_index(&self) -> u64 {
        self.held_start_index + self.held.len() as u64
    }

    pub(super) fn write_everything_held(&mut self) -> Result<(), StemWriterError> {
        self.place_held()?;
        let received = self.received_index();
        self.write_held_until(received)
    }

    /// Writes held samples up to each pending stamp, then applies the stamp. Samples past the
    /// newest buffer's accepted ones wait for their own stamp, so a gap lands before them. Once
    /// silence carries over to the next file, everything waits for the rotation.
    pub(super) fn place_held(&mut self) -> Result<(), StemWriterError> {
        while let Some(&stamp) = self.pending.front() {
            if stamp.sample_index > self.received_index() || self.carried_gap.is_some() {
                break;
            }
            self.write_held_until(stamp.sample_index)?;
            self.apply_stamp(stamp)?;
            self.pending.pop_front();
        }
        if self.carried_gap.is_some() {
            return Ok(());
        }
        if let Some(newest) = self.newest_stamp {
            let buffer_end = newest.sample_index + u64::from(newest.accepted_count);
            self.write_held_until(buffer_end.min(self.received_index()))?;
        }
        let hold_limit = u64::from(self.epoch.rate_hz) * HOLD_LIMIT_MS / 1_000;
        if self.held.len() as u64 > hold_limit {
            let received = self.received_index();
            self.write_held_until(received)?;
        }
        Ok(())
    }

    /// Writes held samples up to a stream index. Where a buffer lost its tail to a full ring,
    /// silence of the lost length goes in right after its last accepted sample.
    pub(super) fn write_held_until(&mut self, end_index: u64) -> Result<(), StemWriterError> {
        if let Some((loss_index, lost)) = self.pending_loss
            && loss_index <= end_index
        {
            self.feed_held_until(loss_index)?;
            if self.held_start_index == loss_index {
                self.pending_loss = None;
                let start_host_time_ns = self.host_time_at_position_ns();
                self.fill_silence(
                    ns_for_samples(lost, self.epoch.rate_hz),
                    GapCause::RingOverflow,
                    start_host_time_ns,
                )?;
            }
        }
        self.feed_held_until(end_index)
    }

    pub(super) fn feed_held_until(&mut self, end_index: u64) -> Result<(), StemWriterError> {
        let Some(count) = end_index.checked_sub(self.held_start_index) else {
            return Ok(());
        };
        let count = usize::try_from(count)
            .unwrap_or(usize::MAX)
            .min(self.held.len());
        if count == 0 {
            return Ok(());
        }
        let mut held = std::mem::take(&mut self.held);
        let outcome = self.feed(held.get(..count).unwrap_or(&held));
        held.drain(..count);
        self.held = held;
        self.held_start_index += count as u64;
        outcome
    }

    pub(super) fn apply_stamp(&mut self, stamp: BufferStamp) -> Result<(), StemWriterError> {
        let next_index = self.held_start_index;
        let previous = self
            .newest_stamp
            .map(|newest| (newest, self.newest_loss_frames));
        if stamp.sample_rate_hz != 0 && stamp.sample_rate_hz != self.epoch.rate_hz {
            self.switch_rate(stamp.sample_rate_hz)?;
        }
        self.newest_loss_frames = 0;
        if stamp.sample_index == next_index && stamp.frame_count > stamp.accepted_count {
            let lost = u64::from(stamp.frame_count - stamp.accepted_count);
            self.pending_loss = Some((stamp.sample_index + u64::from(stamp.accepted_count), lost));
            self.newest_loss_frames = lost;
        }

        // A stamp whose samples went in unplaced (they waited past the hold limit) still places
        // what comes next.
        let since_stamp_ns = ns_for_samples(
            next_index.saturating_sub(stamp.sample_index),
            self.epoch.rate_hz,
        );
        let host_next_ns = whole_ns(u128::from(stamp.host_time_ns) + since_stamp_ns);
        if self.anchor_host_ns.is_none() {
            let anchor_ns = host_next_ns.saturating_sub(whole_ns(self.position_ns()));
            self.anchor_host_ns = Some(anchor_ns);
            self.drift_ns = Some(0);
            tracing::info!(
                capture.stem = %self.stem,
                stem.first_host_time_ns = anchor_ns,
                audio.sample_rate_hz = self.epoch.rate_hz,
                "stem.anchored"
            );
        } else {
            if let Some((previous, previous_loss_frames)) = previous {
                let rate_hz = if previous.sample_rate_hz == 0 {
                    self.epoch.rate_hz
                } else {
                    previous.sample_rate_hz
                };
                let frames =
                    stamp.sample_index.saturating_sub(previous.sample_index) + previous_loss_frames;
                let step_ns = i128::from(stamp.host_time_ns)
                    - i128::from(previous.host_time_ns)
                    - signed_ns(ns_for_samples(frames, rate_hz));
                if self.stalls.is_stall(step_ns) {
                    self.fill_stall(step_ns, host_next_ns)?;
                }
            }
            let drift_ns = self.drift_at(host_next_ns);
            self.drift_ns = Some(drift_ns);
            self.follow_host_time(drift_ns, host_next_ns)?;
        }
        self.is_after_switch = false;
        self.newest_stamp = Some(stamp);
        Ok(())
    }

    /// Host time minus the file's position in host time, for the next input sample. Silence
    /// waiting for the next file counts as written.
    pub(super) fn drift_at(&self, host_next_ns: u64) -> i128 {
        let anchor_ns = self.anchor_host_ns.unwrap_or(host_next_ns);
        let carried_ns = self
            .carried_gap
            .map_or(0, |carried| ns_for_samples(carried.samples, OUTPUT_RATE_HZ));
        let file_host_ns = u128::from(anchor_ns) + self.position_ns() + carried_ns;
        i128::from(host_next_ns) - signed_ns(file_host_ns)
    }

    /// Host time of the next input sample, by the file position and the newest drift.
    pub(super) fn host_time_at_position_ns(&self) -> u64 {
        self.anchor_host_ns.map_or(0, |anchor_ns| {
            let position_ns = signed_ns(u128::from(anchor_ns) + self.position_ns());
            u64::try_from(position_ns + self.drift_ns.unwrap_or(0)).unwrap_or(anchor_ns)
        })
    }

    /// The device delivered nothing for `step_ns`. Outside a run ahead the step becomes silence.
    /// Inside one, the silence also takes up the lead: the span closes at the gap with the lead
    /// it had, and the audio after the gap sits at its host time again.
    pub(super) fn fill_stall(
        &mut self,
        step_ns: i128,
        host_next_ns: u64,
    ) -> Result<(), StemWriterError> {
        let start_host_time_ns = u64::try_from(i128::from(host_next_ns) - step_ns).unwrap_or(0);
        let Some(index) = self.open_ahead.take() else {
            return self.fill_silence(
                u128::try_from(step_ns).unwrap_or(0),
                GapCause::NoAudioDelivered,
                start_host_time_ns,
            );
        };
        let drift_ns = self.drift_at(host_next_ns);
        self.close_ahead(index, (step_ns - drift_ns).max(0));
        self.steering.restart_filter();
        if drift_ns > 0 {
            self.fill_silence(
                u128::try_from(drift_ns).unwrap_or(0),
                GapCause::NoAudioDelivered,
                start_host_time_ns,
            )
        } else {
            if -drift_ns > AHEAD_CLOSED_NS {
                self.open_ahead_span(-drift_ns, host_next_ns);
            }
            Ok(())
        }
    }

    /// Drift past the limit with no stall step to explain it is filled with silence, or opens a
    /// run ahead. Anything smaller goes to steering, which stretches or squeezes the audio by at
    /// most 1,000 ppm. The anchor never moves.
    pub(super) fn follow_host_time(
        &mut self,
        drift_ns: i128,
        host_ns: u64,
    ) -> Result<(), StemWriterError> {
        if drift_ns > DRIFT_LIMIT_NS {
            let cause = if self.is_after_switch {
                GapCause::DeviceSwitch
            } else {
                GapCause::NoAudioDelivered
            };
            if let Some(index) = self.open_ahead.take() {
                self.close_ahead(index, 0);
            }
            let start_host_time_ns = u64::try_from(i128::from(host_ns) - drift_ns).unwrap_or(0);
            self.fill_silence(
                u128::try_from(drift_ns).unwrap_or(0),
                cause,
                start_host_time_ns,
            )?;
            self.drift_ns = Some(0);
            self.steering.last_host_ns = Some(host_ns);
            self.steering.restart_filter();
            return Ok(());
        }
        if drift_ns < -DRIFT_LIMIT_NS {
            if let Some(index) = self.open_ahead {
                if let Some(span) = self.runs_ahead.get_mut(index) {
                    span.max_ahead_ms = span.max_ahead_ms.max(ms_from_ns(-drift_ns));
                }
            } else {
                self.open_ahead_span(-drift_ns, host_ns);
                self.steering.restart_filter();
            }
        }
        let ratio = self.steering.update(drift_ns, host_ns);
        if let Some(index) = self.open_ahead
            && self.filtered_drift_ns().unwrap_or(drift_ns) > -AHEAD_CLOSED_NS
        {
            self.open_ahead = None;
            self.close_ahead(index, 0);
        }
        self.epoch
            .resampler
            .set_resample_ratio_relative(ratio, true)
            .map_err(|source| StemWriterError::Resample { source })
    }

    pub(super) fn open_ahead_span(&mut self, ahead_ns: i128, host_ns: u64) {
        let start_ms = self.position_ms();
        let lead_ms = ms_from_ns(ahead_ns);
        tracing::warn!(
            capture.stem = %self.stem,
            stem.position_ms = start_ms,
            stem.ahead_ms = lead_ms,
            "stem.audio_ahead"
        );
        self.open_ahead = Some(self.runs_ahead.len());
        self.runs_ahead.push(AheadRecord {
            start_ms,
            start_host_time_ns: host_ns,
            start_ahead_ms: lead_ms,
            max_ahead_ms: lead_ms,
            end_ms: None,
            end_ahead_ms: 0.0,
        });
    }

    /// Ends a run ahead at the current position, with the lead the file still has there.
    pub(super) fn close_ahead(&mut self, index: usize, lead_ns: i128) {
        let end_ms = self.position_ms();
        if let Some(span) = self.runs_ahead.get_mut(index) {
            span.end_ms = Some(end_ms);
            span.end_ahead_ms = ms_from_ns(lead_ns);
        }
    }

    /// Host-time span from the file's first sample to the next input sample.
    #[expect(
        clippy::cast_precision_loss,
        reason = "a file holds at most 24 h of samples, far below 2^52"
    )]
    pub(super) fn position_ns(&self) -> u128 {
        let position_samples = self.epoch.start_sample as f64 + self.epoch.out_position;
        u128_from_f64(position_samples * 1e9 / f64::from(OUTPUT_RATE_HZ))
    }

    pub(super) fn position_ms(&self) -> f64 {
        ms_from_ns(signed_ns(self.position_ns()))
    }
}
