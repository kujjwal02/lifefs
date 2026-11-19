//! What each line of the helper's stdout does to the call's capture.

use std::time::Instant;

use capture_protocol::{AudioErrorKind, AudioReport, StemLevel, StreamCounters};
use jiff::Timestamp;
use lifefs_core::{CallAudioLine, Stem};

use crate::CaptureReport;
use crate::helper::HelperOutput;
use crate::lifecycle::{CaptureEvent, CaptureProcess};
use crate::liveness::Liveness;
use crate::run::{CallRun, Failure, StartedLine};
use crate::segments::SegmentEnd;

fn log_helper_error(kind: AudioErrorKind) {
    tracing::warn!(error.kind = %kind, "capture helper reported an error");
}

const fn core_stem(stem: capture_protocol::Stem) -> Stem {
    match stem {
        capture_protocol::Stem::Mic => Stem::Local,
        capture_protocol::Stem::Remote => Stem::Remote,
    }
}

impl CallRun {
    /// Takes one output of the current helper.
    pub(crate) fn take_output(&mut self, output: HelperOutput) {
        match output {
            HelperOutput::Closed => match self.state {
                CaptureProcess::Spawning | CaptureProcess::Recording => self.fail(Failure::Exited),
                CaptureProcess::Idle
                | CaptureProcess::Paused
                | CaptureProcess::Stopping
                | CaptureProcess::Restarting { .. }
                | CaptureProcess::Failed => {}
            },
            HelperOutput::Line(line) => match capture_protocol::decode::<AudioReport>(&line) {
                Ok(report) => self.take_report(&report.message),
                Err(error) => tracing::warn!(
                    exception.message = %error,
                    "ignored a helper line that is not valid"
                ),
            },
        }
    }

    fn take_report(&mut self, report: &AudioReport) {
        match *report {
            AudioReport::Recording {
                segment, stream, ..
            } => self.note_samples(segment, stream),
            AudioReport::Heartbeat {
                segment,
                mic,
                remote,
                mic_level,
                remote_level,
            } => self.note_heartbeat(segment, [mic, remote], mic_level, remote_level),
            AudioReport::Rotated {
                from_segment,
                to_segment,
            } => self.note_rotation(from_segment, to_segment),
            AudioReport::Stopped { segment } => self.close_segment_row(segment),
            AudioReport::SystemSleep { .. } => self.note_sleep(),
            AudioReport::SystemWake => self.note_wake(),
            AudioReport::Error { kind, .. } => log_helper_error(kind),
            // The helper handles these itself; its own log has them.
            AudioReport::Gap { .. }
            | AudioReport::DeviceChanged { .. }
            | AudioReport::StreamLost { .. }
            | AudioReport::MicUnavailable { .. }
            | AudioReport::Permission { .. } => {}
        }
    }

    fn close_segment_row(&self, segment: u32) {
        if let Err(error) =
            self.shared
                .segments
                .end_segment(&self.folder, segment, SegmentEnd::Closed)
        {
            tracing::warn!(exception.message = %error, "segment row was not closed");
        }
    }

    fn note_sleep(&mut self) {
        if self.apply(CaptureEvent::Slept).is_ok() {
            self.silence.reset();
            // The wait for the wake is not a failed start.
            self.deadline = Instant::now() + SLEEP_ENTRY_LIMIT;
        }
    }

    fn note_wake(&mut self) {
        if self.apply(CaptureEvent::Woke).is_ok()
            && let Err(failure) = self.send_start()
        {
            self.fail(failure);
        }
    }

    fn note_heartbeat(
        &mut self,
        segment: u32,
        counters: [Option<StreamCounters>; 2],
        mic_level: Option<StemLevel>,
        remote_level: Option<StemLevel>,
    ) {
        let counter_total = counters
            .into_iter()
            .flatten()
            .map(|counters| counters.samples_in.saturating_add(counters.samples_written))
            .fold(0_u64, u64::saturating_add);
        self.liveness.note_progress(segment, counter_total);
        let at_ms = u64::try_from(self.thread_started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        if self
            .silence
            .observe(at_ms, mic_level, remote_level)
            .is_some()
        {
            self.shared
                .reports
                .send(CaptureReport::BothStemsSilent {
                    call_key: self.call_key.clone(),
                })
                .ok();
        }
    }

    fn note_rotation(&mut self, from_segment: u32, to_segment: u32) {
        let segments = &self.shared.segments;
        let rows = segments
            .end_segment(&self.folder, from_segment, SegmentEnd::Closed)
            .and_then(|()| {
                segments.request(&self.call_key, &self.folder, to_segment, Timestamp::now())
            });
        if let Err(error) = rows {
            tracing::warn!(exception.message = %error, "segment rows missed a rotation");
        }
        self.liveness.note_progress(to_segment, 0);
    }

    /// A stem delivered its first buffer into `segment`.
    fn note_samples(&mut self, segment: u32, stream: capture_protocol::Stem) {
        let at = Timestamp::now();
        if let Err(error) =
            self.shared
                .segments
                .open_stem(&self.folder, core_stem(stream), segment, at)
        {
            tracing::warn!(exception.message = %error, "segment row was not opened");
        }
        let is_first_sample = self.state == CaptureProcess::Spawning;
        if self.apply(CaptureEvent::SamplesFlowing).is_err() {
            return;
        }
        if is_first_sample {
            // The hang limit counts from the first sample, not from the start command: the
            // first buffer may come up to `SPAWN_LIMIT` after it.
            self.liveness = Liveness::new(segment);
            self.backoff.note_recording(Instant::now());
        }
        match self.started_line {
            StartedLine::Written => {}
            StartedLine::Owed => {
                let line = CallAudioLine::CaptureStarted {
                    call_key: self.call_key.clone(),
                    at,
                };
                // The line stays owed when the outbox refuses it, so no `capture_ended`
                // follows without it. The first buffer of the next stem or segment retries.
                if self.write_line(&line).is_err() {
                    return;
                }
                self.started_line = StartedLine::Written;
                self.shared
                    .reports
                    .send(CaptureReport::Started {
                        call_key: self.call_key.clone(),
                        folder: self.folder.clone(),
                    })
                    .ok();
            }
        }
    }
}

/// macOS holds a sleep up to 20 s for the helper, and the clock stands still while asleep.
const SLEEP_ENTRY_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);
