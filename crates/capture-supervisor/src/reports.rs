//! What each line of the helper's stdout does to the call's capture.

use std::time::Instant;

use capture_protocol::{AudioReport, StemLevel, StreamCounters};
use jiff::Timestamp;
use lifefs_core::CallAudioLine;
use stem_writer::core_stem;

use crate::CaptureReport;
use crate::helper::HelperOutput;
use crate::lifecycle::{CaptureEvent, CaptureProcess, SegmentAtSleep, StartCommand};
use crate::liveness::Liveness;
use crate::notices::{DumpedHelper, MicInput};
use crate::run::{CallRun, Failure, StartedLine};
use crate::segments::SegmentEnd;
use crate::video::VideoClose;

impl CallRun {
    /// Takes one output of the current helper.
    pub(crate) fn take_output(&mut self, output: HelperOutput) {
        match output {
            HelperOutput::Closed => match self.state {
                CaptureProcess::Spawning { .. }
                | CaptureProcess::Recording { .. }
                | CaptureProcess::Asleep { .. } => self.fail(Failure::Exited),
                CaptureProcess::Idle
                | CaptureProcess::Pausing
                | CaptureProcess::Paused
                | CaptureProcess::Stopping
                | CaptureProcess::Restarting { .. } => {}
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
        capture_protocol::report_lines::log_audio_report(&self.log_id, report);
        match *report {
            AudioReport::Recording {
                segment,
                stream,
                ref mic_route,
                ..
            } => {
                self.note_stream_input(stream, mic_route.as_ref());
                self.note_samples(segment, stream);
            }
            AudioReport::Heartbeat {
                segment,
                index,
                mic,
                remote,
                mic_level,
                remote_level,
            } => self.note_heartbeat(segment, index, [mic, remote], mic_level, remote_level),
            AudioReport::Rotated {
                from_segment,
                to_segment,
            } => self.note_rotation(from_segment, to_segment),
            AudioReport::Stopped { segment } => self.note_segment_stopped(segment),
            AudioReport::SystemSleep { segment } => self.note_sleep(segment),
            AudioReport::SystemWake => self.note_wake(),
            AudioReport::DeviceChanged {
                stream,
                ref mic_route,
                ..
            } => self.note_stream_input(stream, mic_route.as_ref()),
            AudioReport::MicUnavailable { .. } => {
                // A call that starts with no safe mic still gets its start row, with no mic.
                self.metrics.take_mic_route(None);
                self.note_mic(MicInput::Unavailable);
            }
            AudioReport::Permission { service, state } => self.note_permission(service, state),
            // The helper replaces the stream itself; the recorder keeps what led to the loss.
            AudioReport::Error { .. } | AudioReport::StreamLost { .. } => {
                self.ask_recorder_dump(DumpedHelper::Audio);
            }
            // A gap is the helper's own record of a device switch; `log_audio_report` logged it.
            AudioReport::Gap { .. } => {}
        }
    }

    /// A stream delivers from a device. On the mic that ends a missing input, the new mic or
    /// segment has a noise floor of its own, and a new route writes an environment row.
    fn note_stream_input(
        &mut self,
        stream: capture_protocol::Stem,
        mic_route: Option<&capture_protocol::MicRoute>,
    ) {
        match stream {
            capture_protocol::Stem::Mic => {
                self.mic_floor.reset();
                self.metrics.take_mic_route(mic_route);
                self.note_mic(MicInput::Available);
            }
            capture_protocol::Stem::Remote => {}
        }
    }

    /// The helper closed `segment` and is idle: a sleep report or a wake report follows.
    fn note_segment_stopped(&mut self, segment: u32) {
        self.close_segment_row(segment);
        // A refusal is logged; the rows are closed either way.
        self.apply(CaptureEvent::SegmentStopped).ok();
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

    /// The helper closed its segment, if one was open, and the Mac sleeps. The rows of that
    /// segment end here, whatever line came before, and video closes with the segment.
    fn note_sleep(&mut self, closed_segment: Option<u32>) {
        let segment = match closed_segment {
            Some(number) => {
                self.close_segment_row(number);
                SegmentAtSleep::Closed
            }
            None => SegmentAtSleep::NoneOpen,
        };
        if self.apply(CaptureEvent::Slept { segment }).is_ok() {
            self.stem_watch.reset();
            self.close_video_mid_call();
        }
    }

    /// The Mac woke. The helper waits for a `start`, unless it holds one from before the sleep.
    fn note_wake(&mut self) {
        let start = self.state.wake_start();
        if self.apply(CaptureEvent::Woke).is_err() {
            return;
        }
        match start {
            StartCommand::Owed => {
                // An unannounced wake closed the open segment, video's pair included.
                self.close_video_mid_call();
                if let Err(failure) = self.send_start() {
                    self.fail(failure);
                }
            }
            StartCommand::Sent => {
                self.deadline = Instant::now() + crate::run::SPAWN_LIMIT;
                self.audio_segment_opened(self.liveness.segment);
            }
        }
    }

    fn close_video_mid_call(&mut self) {
        let stop = self.ask_video_to_stop();
        self.close_video(stop, VideoClose::MidCall, Instant::now());
    }

    fn note_heartbeat(
        &mut self,
        segment: u32,
        index: u32,
        counters: [Option<StreamCounters>; 2],
        mic_level: StemLevel,
        remote_level: StemLevel,
    ) {
        let counter_total = counters
            .into_iter()
            .flatten()
            .map(|counters| counters.samples_in.saturating_add(counters.samples_written))
            .fold(0_u64, u64::saturating_add);
        self.liveness.note_progress(segment, counter_total);
        let mic_speech = self.mic_floor.speech(mic_level);
        self.metrics
            .take_levels(mic_level, remote_level, mic_speech);
        capture_protocol::report_lines::log_audio_level(
            &self.log_id,
            mic_level,
            remote_level,
            mic_speech,
        );
        let explained = self.explained_missing();
        let warnings = self
            .stem_watch
            .observe(index, mic_level, remote_level, explained);
        self.note_stem_warnings(warnings);
    }

    /// The helper closed `from_segment` and opened `to_segment`. Video moves to the new pair.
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
        self.close_video_mid_call();
        self.audio_segment_opened(to_segment);
    }

    /// A stem delivered its first buffer into `segment`.
    fn note_samples(&mut self, segment: u32, stream: capture_protocol::Stem) {
        let at = Timestamp::now();
        if let Err(error) =
            self.shared
                .segments
                .open_stem(&self.folder, core_stem(stream), segment, at)
        {
            log_store_failed(&error, "segment row was not opened");
        }
        let is_first_sample = matches!(self.state, CaptureProcess::Spawning { .. });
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
                self.started_line_stored();
            }
        }
    }

    /// `capture_started` is in the outbox: a `capture_ended` is owed from here on.
    fn started_line_stored(&self) {
        if let Err(error) = self
            .shared
            .segments
            .note_started_line(&self.call_key, &self.folder)
        {
            log_store_failed(&error, "the owed end line was not recorded");
        }
        self.report(CaptureReport::Started {
            call_key: self.call_key.clone(),
            folder: self.folder.clone(),
        });
    }
}

fn log_store_failed(error: &rusqlite::Error, what: &'static str) {
    tracing::warn!(exception.message = %error, "{what}");
}
