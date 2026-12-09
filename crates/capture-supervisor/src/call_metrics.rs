//! The metric and environment rows of a call that records. Each audio heartbeat brings one
//! heartbeat of stem levels and whether the user spoke in it, written as its own row stamped when
//! it arrives. The call's scope samples the host gauges and the video frame counts into
//! `metrics.jsonl` in the call's dump folder, one row a second. The mic's first stream and each
//! mic route change write an `env.jsonl` row.
//! Behaviour from meeting-capture `crates/app/src/call_metrics.rs:24-395` at 9ea7e3a.

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Instant;

use capture_protocol::report_lines::MicSpeech;
use capture_protocol::{MicRoute, Stem, StemLevel};
use jiff::Timestamp;
use serde_json::Value;
use telemetry::env::{AudioDevice, ChosenMic, EnvReason, EnvSnapshot};
use telemetry::metrics::{Counter, GaugeSample, GaugeSet, MetricsScope, RowPoints};

use lifefs_core::CallKey;

use crate::run::Shared;

const CALL_INTERVAL_MS: u32 = 1_000;

/// The scopes of the calls that record now, for the host gauges the app samples.
static OPEN_CALLS: Mutex<Vec<HostRows>> = Mutex::new(Vec::new());
/// Wakes the host sampler when a call starts or stops recording, so its interval follows at once.
static OPEN_CALLS_CHANGED: Condvar = Condvar::new();

struct HostRows {
    log_id: String,
    scope: Arc<MetricsScope>,
    gauges: GaugeSet,
}

/// One call's rows, from its capture start to the end of its thread.
pub(crate) struct CallMetrics {
    log_id: String,
    dump_folder: PathBuf,
    log_dir: PathBuf,
    scope: Arc<MetricsScope>,
    video: VideoFrames,
    mic_env: MicEnv,
}

/// The video frame counters, made on the first video heartbeat so an audio-only call has no
/// video points.
enum VideoFrames {
    NotSeen,
    Counting {
        encoded: Counter,
        repeated: Counter,
        /// The last heartbeat's counts. A new segment starts its counts from zero.
        last: VideoTally,
    },
}

#[derive(Clone, Copy)]
struct VideoTally {
    segment: u32,
    encoded: u64,
    repeated: u64,
}

/// The mic route of the last environment row.
#[derive(Clone, PartialEq, Eq)]
enum MicEnv {
    NotWritten,
    Written(MicRouteCodes),
}

/// What an environment row says of the mic: codes only.
#[derive(Clone, PartialEq, Eq)]
enum MicRouteCodes {
    /// The call started with no mic that is safe to record.
    NoMic,
    Chosen {
        transport: &'static str,
        reason: &'static str,
        default_input_transport: &'static str,
    },
}

impl CallMetrics {
    /// Opens the scope on `<debug folder>/<log id>/metrics.jsonl`. The rows stop when this is
    /// dropped.
    pub(crate) fn open(shared: &Shared, call_key: &CallKey) -> Self {
        let log_id = shared.call_log_key.log_id(call_key.as_str());
        let log_id = log_id.as_str();
        let folders = &shared.helper_log_folders;
        let dump_folder = folders.debug.join(log_id);
        let scope = Arc::new(MetricsScope::open_call(
            &dump_folder,
            log_id,
            CALL_INTERVAL_MS,
        ));
        lock_open_calls().push(HostRows {
            log_id: log_id.to_owned(),
            scope: Arc::clone(&scope),
            gauges: GaugeSet::default(),
        });
        OPEN_CALLS_CHANGED.notify_all();
        Self {
            log_id: log_id.to_owned(),
            dump_folder,
            log_dir: folders.log.clone(),
            scope,
            video: VideoFrames::NotSeen,
            mic_env: MicEnv::NotWritten,
        }
    }

    /// One row of a heartbeat's levels and whether the user spoke, stamped when it arrives.
    /// Gauges sampled on the scope's own grid would drop or double a level whenever a heartbeat
    /// lands near a row's edge.
    pub(crate) fn take_levels(&self, mic: StemLevel, remote: StemLevel, mic_speech: MicSpeech) {
        let mut points = RowPoints::default();
        // A 0 or 1 gauge per heartbeat: a reader sums it over the rows, with no counter
        // baseline to carry across them.
        let self_speaking = match mic_speech {
            MicSpeech::Speaking => Some(1.0),
            MicSpeech::Quiet => Some(0.0),
            MicSpeech::Unmeasured => None,
        };
        if let Some(self_speaking) = self_speaking {
            points.gauge("audio.self_speaking", "1", &[], self_speaking);
        }
        for (stem, level) in [(Stem::Mic, mic), (Stem::Remote, remote)] {
            let StemLevel::Measured {
                rms_dbfs,
                peak_dbfs,
            } = level
            else {
                continue;
            };
            let attributes = [("audio.stem", Value::from(stem.as_str()))];
            points.gauge("audio.level.rms", "dBFS", &attributes, rms_dbfs);
            points.gauge("audio.level.peak", "dBFS", &attributes, peak_dbfs);
        }
        self.scope.write_row(Timestamp::now(), &points);
    }

    /// Adds the frames a video heartbeat counted since the last one. `encoded` holds the
    /// repeats, as the helper counts it.
    pub(crate) fn take_video_frames(&mut self, segment: u32, encoded: u64, repeated: u64) {
        let tally = VideoTally {
            segment,
            encoded: encoded.saturating_sub(repeated),
            repeated,
        };
        match &mut self.video {
            VideoFrames::NotSeen => {
                let frames = |kind| {
                    self.scope
                        .counter("video.frames", "{frame}", &[("video.frame.kind", kind)])
                };
                let (encoded, repeated) = (frames("encoded"), frames("repeated"));
                encoded.add(tally.encoded);
                repeated.add(tally.repeated);
                self.video = VideoFrames::Counting {
                    encoded,
                    repeated,
                    last: tally,
                };
            }
            VideoFrames::Counting {
                encoded,
                repeated,
                last,
            } => {
                // A restarted helper or a new segment counts from zero again.
                let since = if last.segment == tally.segment {
                    *last
                } else {
                    VideoTally {
                        segment,
                        encoded: 0,
                        repeated: 0,
                    }
                };
                encoded.add(tally.encoded.saturating_sub(since.encoded));
                repeated.add(tally.repeated.saturating_sub(since.repeated));
                *last = tally;
            }
        }
    }

    /// Writes an environment row for the call's first mic, and for each later mic route that
    /// differs from the last row's. `None` is a call with no mic it may record.
    pub(crate) fn take_mic_route(&mut self, route: Option<&MicRoute>) {
        let codes = route.map_or(MicRouteCodes::NoMic, |route| MicRouteCodes::Chosen {
            transport: route.transport.as_str(),
            reason: route.reason.as_str(),
            default_input_transport: route.default_input_transport.as_str(),
        });
        let reason = match &self.mic_env {
            MicEnv::NotWritten => EnvReason::CallStart,
            MicEnv::Written(last) if *last == codes => return,
            MicEnv::Written(_) => EnvReason::Change,
        };
        self.mic_env = MicEnv::Written(codes.clone());
        let mut snapshot = EnvSnapshot::default();
        if let MicRouteCodes::Chosen {
            transport,
            reason,
            default_input_transport,
        } = codes
        {
            snapshot.audio_input_default = Some(AudioDevice {
                transport: Some(default_input_transport),
            });
            snapshot.mic_chosen = Some(ChosenMic { transport, reason });
        }
        if let Err(error) = snapshot.write(reason, &self.log_dir, Some(&self.dump_folder)) {
            tracing::warn!(
                exception.message = %error,
                "could not write the environment row"
            );
        }
    }
}

impl Drop for CallMetrics {
    fn drop(&mut self) {
        // Out of the list before the last row, so the host sampler never writes after it.
        lock_open_calls().retain(|open| open.log_id != self.log_id);
        OPEN_CALLS_CHANGED.notify_all();
    }
}

fn lock_open_calls() -> std::sync::MutexGuard<'static, Vec<HostRows>> {
    OPEN_CALLS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sets the app's host gauges in every recording call's rows.
pub fn set_host_samples(samples: &[GaugeSample]) {
    for open in lock_open_calls().iter_mut() {
        open.gauges.set_all(&open.scope, samples);
    }
}

/// Waits until `until`, or until the number of recording calls differs from `seen`, and returns
/// the number then.
pub fn wait_recording_calls(seen: usize, until: Instant) -> usize {
    let mut open = lock_open_calls();
    loop {
        let wait = until.saturating_duration_since(Instant::now());
        if open.len() != seen || wait.is_zero() {
            return open.len();
        }
        open = match OPEN_CALLS_CHANGED.wait_timeout(open, wait) {
            Ok((open, _)) => open,
            Err(poisoned) => poisoned.into_inner().0,
        };
    }
}
