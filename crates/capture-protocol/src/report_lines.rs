//! The app log line for each helper report. The app and the inject check both log reports
//! through here, so a detector reads the same lines from either.

use crate::{AudioReport, DeviceChangeCause, Stem};

/// Logs one audio helper report for the call. Heartbeats stay DEBUG with no `event.name`:
/// detectors read the level rows instead.
pub fn log_audio_report(call_id: &str, report: &AudioReport) {
    match report {
        AudioReport::Recording { .. } => log_recording(call_id, report),
        AudioReport::Gap { .. } => log_gap(call_id, report),
        AudioReport::Heartbeat { segment, .. } => tracing::debug!(
            call.id = call_id,
            segment.number = segment,
            "audio heartbeat"
        ),
        AudioReport::Rotated {
            from_segment,
            to_segment,
        } => tracing::info!(
            event.name = "capture.audio.rotated",
            call.id = call_id,
            segment.number = to_segment,
            segment.previous_number = from_segment,
            "audio segment rotated"
        ),
        AudioReport::Stopped { segment } => tracing::info!(
            event.name = "capture.audio.segment_closed",
            call.id = call_id,
            segment.number = segment,
            "audio segment closed"
        ),
        AudioReport::DeviceChanged { .. } => log_device_changed(call_id, report),
        AudioReport::StreamLost {
            segment,
            stream,
            cause,
        } => log_audio_stream_lost(call_id, *segment, *stream, *cause),
        AudioReport::MicUnavailable {
            segment,
            cause,
            message,
            ..
        } => log_mic_unavailable(call_id, *segment, *cause, message),
        AudioReport::Permission { service, state } => tracing::info!(
            event.name = "capture.audio.permission",
            call.id = call_id,
            permission.service = %service,
            permission.state = %state,
            "permission checked"
        ),
        AudioReport::SystemSleep { segment } => tracing::info!(
            event.name = "capture.audio.sleep",
            call.id = call_id,
            segment.number = segment,
            "the Mac is going to sleep"
        ),
        AudioReport::SystemWake => tracing::info!(
            event.name = "capture.audio.wake",
            call.id = call_id,
            "the Mac woke"
        ),
        AudioReport::Error { .. } => log_helper_error(call_id, report),
    }
}

fn log_helper_error(call_id: &str, report: &AudioReport) {
    let AudioReport::Error { kind, message } = report else {
        return;
    };
    tracing::error!(
        event.name = "capture.audio.error",
        call.id = call_id,
        error.kind = %kind,
        exception.message = message,
        "audio helper error"
    );
}

fn log_recording(call_id: &str, report: &AudioReport) {
    let AudioReport::Recording {
        segment,
        stream,
        rate_hz,
        first_host_time_ns,
        mic_route,
        ..
    } = report
    else {
        return;
    };
    tracing::info!(
        event.name = "capture.audio.recording",
        call.id = call_id,
        segment.number = segment,
        capture.stem = %stream,
        audio.sample_rate_hz = rate_hz,
        stem.first_host_time_ns = first_host_time_ns,
        mic.reason = mic_route.as_ref().map(|route| route.reason.as_str()),
        "audio stream recording"
    );
}

fn log_gap(call_id: &str, report: &AudioReport) {
    let AudioReport::Gap {
        segment,
        stream,
        start_ms,
        length_ms,
        cause,
        ..
    } = report
    else {
        return;
    };
    tracing::warn!(
        event.name = "capture.audio.gap",
        call.id = call_id,
        segment.number = segment,
        capture.stem = %stream,
        gap.start_ms = start_ms,
        gap.length_ms = length_ms,
        gap.cause = %cause,
        "audio gap"
    );
}

// Apart from `log_audio_report`, which would pass a function's length limit with it.
fn log_device_changed(call_id: &str, report: &AudioReport) {
    let AudioReport::DeviceChanged {
        segment,
        stream,
        rate_hz,
        cause,
        mic_route,
        ..
    } = report
    else {
        return;
    };
    tracing::info!(
        event.name = "capture.audio.device_changed",
        call.id = call_id,
        segment.number = segment,
        capture.stem = %stream,
        audio.sample_rate_hz = rate_hz,
        audio.change_cause = %cause,
        mic.reason = mic_route.as_ref().map(|route| route.reason.as_str()),
        "audio device changed"
    );
}

fn log_audio_stream_lost(call_id: &str, segment: u32, stream: Stem, cause: DeviceChangeCause) {
    tracing::warn!(
        event.name = "capture.audio.stream_lost",
        call.id = call_id,
        segment.number = segment,
        capture.stem = %stream,
        audio.change_cause = %cause,
        "audio stream lost"
    );
}

fn log_mic_unavailable(
    call_id: &str,
    segment: u32,
    cause: Option<DeviceChangeCause>,
    message: &str,
) {
    tracing::warn!(
        event.name = "capture.audio.mic_unavailable",
        call.id = call_id,
        segment.number = segment,
        capture.stem = Stem::Mic.as_str(),
        audio.change_cause = cause.map(|cause| cause.to_string()),
        exception.message = message,
        "audio mic unavailable"
    );
}
