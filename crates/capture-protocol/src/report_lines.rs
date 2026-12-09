//! The app log line for each helper report. The app and the inject check both log reports
//! through here, so a detector reads the same lines from either.

use crate::{AudioReport, DeviceChangeCause, PermissionService, PermissionState, Stem, StemLevel};

/// Logs one audio helper report for the call. `call_id` is the call's log id, never its call
/// key: these lines leave the Mac (decision 78). Heartbeats stay DEBUG with no `event.name`:
/// detectors read the `capture.audio.level` line that [`log_audio_level`] writes instead.
pub fn log_audio_report(call_id: &str, report: &AudioReport) {
    match report {
        AudioReport::Recording { .. } => log_recording(call_id, report),
        AudioReport::Gap { .. } => log_gap(call_id, report),
        AudioReport::Heartbeat { segment, .. } => log_heartbeat(call_id, *segment),
        AudioReport::Rotated {
            from_segment,
            to_segment,
        } => log_rotated(call_id, *from_segment, *to_segment),
        AudioReport::Stopped { segment } => log_segment_closed(call_id, *segment),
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
        AudioReport::Permission { service, state } => log_permission(call_id, *service, *state),
        AudioReport::SystemSleep { segment } => log_system_sleep(call_id, *segment),
        AudioReport::SystemWake => log_system_wake(call_id),
        AudioReport::Error { .. } => log_helper_error(call_id, report),
    }
}

/// Whether the user spoke over one heartbeat: the mic level against the mic's noise floor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicSpeech {
    Speaking,
    Quiet,
    /// The heartbeat has no mic level to judge.
    Unmeasured,
}

/// Logs `capture.audio.level` for one heartbeat: both stems' peaks and whether the user spoke.
/// DEBUG, so the daily file at INFO skips one line a second per call; the detector tap reads it
/// at any level.
pub fn log_audio_level(
    call_id: &str,
    mic_level: StemLevel,
    remote_level: StemLevel,
    mic_speech: MicSpeech,
) {
    let is_speaking = match mic_speech {
        MicSpeech::Speaking => Some(true),
        MicSpeech::Quiet => Some(false),
        MicSpeech::Unmeasured => None,
    };
    tracing::debug!(
        event.name = "capture.audio.level",
        call.id = call_id,
        stem.mic_peak_dbfs = peak_dbfs(mic_level),
        stem.remote_peak_dbfs = peak_dbfs(remote_level),
        mic.is_speaking = is_speaking,
        "audio level"
    );
}

fn peak_dbfs(level: StemLevel) -> Option<f64> {
    match level {
        StemLevel::Measured { peak_dbfs, .. } => Some(peak_dbfs),
        StemLevel::NoFile | StemLevel::Unmeasured => None,
    }
}

fn log_heartbeat(call_id: &str, segment: u32) {
    tracing::debug!(
        call.id = call_id,
        segment.number = segment,
        "audio heartbeat"
    );
}

fn log_rotated(call_id: &str, from_segment: u32, to_segment: u32) {
    tracing::info!(
        event.name = "capture.audio.rotated",
        call.id = call_id,
        segment.number = to_segment,
        segment.previous_number = from_segment,
        "audio segment rotated"
    );
}

fn log_segment_closed(call_id: &str, segment: u32) {
    tracing::info!(
        event.name = "capture.audio.segment_closed",
        call.id = call_id,
        segment.number = segment,
        "audio segment closed"
    );
}

fn log_permission(call_id: &str, service: PermissionService, state: PermissionState) {
    tracing::info!(
        event.name = "capture.audio.permission",
        call.id = call_id,
        permission.service = %service,
        permission.state = %state,
        "permission checked"
    );
}

fn log_system_sleep(call_id: &str, segment: Option<u32>) {
    tracing::info!(
        event.name = "capture.audio.sleep",
        call.id = call_id,
        segment.number = segment,
        "the Mac is going to sleep"
    );
}

fn log_system_wake(call_id: &str) {
    tracing::info!(
        event.name = "capture.audio.wake",
        call.id = call_id,
        "the Mac woke"
    );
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
