//! `lifefs-capture video`: the second process the app supervises. It records one window per segment
//! through `ScreenCaptureKit`, encodes it in hardware, and writes 2 s HLS fragments with
//! `video.json`, in the `capture-protocol` shapes: commands on stdin, reports on stdout, logs on
//! stderr. Closing stdin stops the segment, then the process exits.
//!
//! One thread owns the stream, the encoder, the muxer and the segment writer. The frameworks'
//! callbacks only send to channels, which the loop drains every 20 ms. Frames carry their host
//! time. When no new frame comes for 200 ms, the loop repeats the last one on the 15 fps grid, so
//! a hidden or missing window leaves a still picture and a gap in `video.json`, not a hole.
//!
//! The app stops the segment when the audio process reports a sleep, and starts the next one at
//! wake, so the stream never runs across a sleep.

mod segment;
mod stdio;

use std::sync::mpsc::Receiver;

use capture::{PermissionService, PermissionState};
use capture_protocol::{VideoCommand, VideoErrorKind, VideoReport};

use self::segment::{SegmentEnd, SegmentRequest, record_segment};
use self::stdio::{HelperInput, ReportWriter, StopCount};
use crate::app_requests;

/// Serves commands until stdin closes. Returns an error, and so exits non-zero, when a segment
/// fails: the app then restarts the process with the call's next segment number.
pub(crate) fn serve() -> anyhow::Result<()> {
    let served = serve_commands();
    app_requests::join_recorder_dumps();
    served
}

fn serve_commands() -> anyhow::Result<()> {
    video_capture::mac::window::connect_window_server();
    let writer = ReportWriter::new();
    let (inputs, stops) = stdio::start_reader(&writer)?;
    #[cfg(debug_assertions)]
    crate::inject::start(|_| {});
    tracing::info!(process.pid = std::process::id(), "video.ready");
    loop {
        let Ok(input) = inputs.recv() else {
            return Ok(());
        };
        let (command, stops_before) = match input {
            HelperInput::Command {
                command,
                stops_before,
                ..
            } => (command, stops_before),
            HelperInput::StdinClosed { .. } => return Ok(()),
        };
        match command {
            VideoCommand::Stop => writer.error(
                VideoErrorKind::BadCommand,
                "stop arrived with no segment open".to_owned(),
            )?,
            // The app keeps the latest hint and sends it with the next start.
            VideoCommand::Window { window_hint } => tracing::info!(
                video.window_id = window_hint.window_id,
                "video.window_hint_between_segments"
            ),
            VideoCommand::DumpRecorder { path } => app_requests::spawn_recorder_dump(path),
            VideoCommand::SetDebug { until } => app_requests::follow_debug_mode(until.as_deref()),
            VideoCommand::Start {
                call_id,
                folder,
                segment,
                audio_segment,
                platform,
                window_hint,
            } => {
                let request = SegmentRequest {
                    folder,
                    number: segment,
                    audio_segment,
                    call_id,
                    platform,
                    hint: window_hint,
                };
                let stop_count = StopCount {
                    stops: &stops,
                    stops_at_start: stops_before,
                };
                match serve_segment(&request, &writer, &inputs, stop_count)? {
                    SegmentEnd::Stopped => {}
                    SegmentEnd::StdinClosed => return Ok(()),
                }
            }
        }
    }
}

/// Records one segment once Screen Recording is granted. A refusal ends no more than the segment.
///
/// # Errors
///
/// Fails when the segment fails, after reporting why.
fn serve_segment(
    request: &SegmentRequest,
    writer: &ReportWriter,
    inputs: &Receiver<HelperInput>,
    stop_count: StopCount<'_>,
) -> anyhow::Result<SegmentEnd> {
    let state = screen_recording_state();
    writer.send(&VideoReport::Permission {
        service: PermissionService::ScreenRecording,
        state,
    })?;
    if state != PermissionState::Granted {
        writer.error(
            VideoErrorKind::PermissionDenied,
            format!(
                "screen recording is {state}: video stays off for segment {}",
                request.number
            ),
        )?;
        return Ok(SegmentEnd::Stopped);
    }
    match record_segment(request, writer, inputs, stop_count) {
        Ok(end) => Ok(end),
        Err(error) => {
            if let Some(kind) = error.kind() {
                // The exit code tells the app too, so a failed report adds nothing.
                let _unheard = writer.error(kind, error.to_string());
            }
            Err(error.into())
        }
    }
}

/// Screen Recording as the preflight reads it. A debug build's injection can report it refused.
fn screen_recording_state() -> PermissionState {
    #[cfg(debug_assertions)]
    if let Some(state) = crate::inject::screen_recording_state() {
        tracing::info!(permission.state = %state, "inject.screen_recording_state");
        return state;
    }
    capture::permission_state(PermissionService::ScreenRecording)
}
