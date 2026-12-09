//! Every line name and field key the detectors read, spelled once.
//!
//! A line is named by its `event.name`. `EMITTED` lines are logged by lifefs code today;
//! `AWAITED` lines have no emitter yet (the call lifecycle lines and `huddle.health`), and their
//! rules stay quiet until one logs them. Every
//! line of a call carries `call.id`, the keyed-hash log id.

pub(crate) const CALL_ID: &str = "call.id";
/// The call's platform, as a `SourceKind` code.
pub(crate) const SOURCE_KIND: &str = "source.kind";

// The audio helper's reports, logged by `capture_protocol::report_lines`.
pub(crate) const AUDIO_RECORDING: &str = "capture.audio.recording";
pub(crate) const AUDIO_GAP: &str = "capture.audio.gap";
pub(crate) const AUDIO_ROTATED: &str = "capture.audio.rotated";
pub(crate) const AUDIO_SEGMENT_CLOSED: &str = "capture.audio.segment_closed";
pub(crate) const AUDIO_DEVICE_CHANGED: &str = "capture.audio.device_changed";
pub(crate) const AUDIO_MIC_UNAVAILABLE: &str = "capture.audio.mic_unavailable";
pub(crate) const AUDIO_PERMISSION: &str = "capture.audio.permission";
pub(crate) const AUDIO_SLEEP: &str = "capture.audio.sleep";
pub(crate) const AUDIO_WAKE: &str = "capture.audio.wake";
pub(crate) const AUDIO_ERROR: &str = "capture.audio.error";
pub(crate) const AUDIO_STREAM_LOST: &str = "capture.audio.stream_lost";

// The video helper's reports, logged by `capture_protocol::video`.
pub(crate) const VIDEO_RECORDING: &str = "capture.video.recording";
pub(crate) const VIDEO_GAP: &str = "capture.video.gap";
pub(crate) const VIDEO_WINDOW_CHANGED: &str = "capture.video.window_changed";
pub(crate) const VIDEO_PERMISSION: &str = "capture.video.permission";
pub(crate) const VIDEO_SEGMENT_CLOSED: &str = "capture.video.segment_closed";
pub(crate) const VIDEO_ERROR: &str = "capture.video.error";
pub(crate) const VIDEO_STREAM_LOST: &str = "capture.video.stream_lost";

// The capture supervisor's lines. `capture.audio.down` and `capture.audio.back` report the audio
// outage; the lifecycle lines name the video track's failures, and `lifecycle.name` tells the
// track.
pub(crate) const AUDIO_DOWN: &str = "capture.audio.down";
pub(crate) const AUDIO_BACK: &str = "capture.audio.back";
pub(crate) const AUDIO_OUTAGE_SINCE: &str = "audio.outage_since";
pub(crate) const AUDIO_OUTAGE_END: &str = "audio.outage_end";
pub(crate) const HELPER_FAILED: &str = "helper_failed";
pub(crate) const START_FAILED: &str = "start_failed";
pub(crate) const LIFECYCLE_NAME: &str = "lifecycle.name";
pub(crate) const LIFECYCLE_TO: &str = "lifecycle.to";
pub(crate) const LIFECYCLE_VIDEO_TRACK: &str = "video_track";
pub(crate) const STATE_RESTARTING: &str = "restarting";
pub(crate) const STATE_FAILED: &str = "failed";

pub(crate) const CAPTURE_STEM: &str = "capture.stem";
pub(crate) const AUDIO_CHANGE_CAUSE: &str = "audio.change_cause";
pub(crate) const PERMISSION_SERVICE: &str = "permission.service";
pub(crate) const PERMISSION_STATE: &str = "permission.state";
pub(crate) const ERROR_TYPE: &str = "error.type";
pub(crate) const HUDDLE_HEALTH_FIELD: &str = "huddle.health";
pub(crate) const DURATION_MS: &str = "duration_ms";

// Call, caption and host lines.
pub(crate) const CALL_STARTED: &str = "call.started";
pub(crate) const CALL_RESUMED: &str = "call.resumed";
pub(crate) const CALL_ENDED: &str = "call.ended";
pub(crate) const CALL_RECORDING_STOPPED: &str = "call.recording_stopped";
pub(crate) const CALL_RECORDING_RESUMED: &str = "call.recording_resumed";
pub(crate) const CALL_CAPTIONS: &str = "call.captions";
pub(crate) const MEET_HEALTH: &str = "meet.health";
pub(crate) const MEET_PORT_HELD: &str = "meet.port_held";
pub(crate) const MEET_PAGES_AWAY: &str = "meet.pages_away";
pub(crate) const EXTENSION_CONNECTION: &str = "extension.connection";
pub(crate) const HUDDLE_HEALTH: &str = "huddle.health";
pub(crate) const HOST_SUSPENDED: &str = "host.suspended";
/// One per audio heartbeat, with both stems' levels.
pub(crate) const AUDIO_LEVEL: &str = "capture.audio.level";

// Keys of the call, caption and host lines.
pub(crate) const CALL_CAPTION_COUNT: &str = "call.caption_count";
pub(crate) const CAPTION_LAST_AT: &str = "caption.last_at";
pub(crate) const CAPTION_IS_BACKLOG: &str = "caption.is_backlog";
pub(crate) const MEET_CAPTIONS: &str = "meet.captions";
pub(crate) const MEET_CAPTION_SOURCE: &str = "meet.caption_source";
pub(crate) const MEET_IS_CAPTION_FRAMES_FAILING: &str = "meet.is_caption_frames_failing";
pub(crate) const MEET_IS_PORT_HELD: &str = "meet.is_port_held";
pub(crate) const MEET_IS_PAGES_AWAY: &str = "meet.is_pages_away";
pub(crate) const EXTENSION_IS_CONNECTED: &str = "browser.extension.is_connected";
pub(crate) const HOST_SUSPENDED_MS: &str = "host.suspended_ms";
pub(crate) const MIC_PEAK_DBFS: &str = "stem.mic_peak_dbfs";
pub(crate) const REMOTE_PEAK_DBFS: &str = "stem.remote_peak_dbfs";
pub(crate) const MIC_IS_SPEAKING: &str = "mic.is_speaking";

/// The evidence name of a change a timer made, not a line.
pub(crate) const DEADLINE: &str = "deadline";

/// The lines lifefs code logs today.
pub(crate) const EMITTED: [&str; 29] = [
    AUDIO_RECORDING,
    AUDIO_GAP,
    AUDIO_ROTATED,
    AUDIO_SEGMENT_CLOSED,
    AUDIO_DEVICE_CHANGED,
    AUDIO_MIC_UNAVAILABLE,
    AUDIO_PERMISSION,
    AUDIO_SLEEP,
    AUDIO_WAKE,
    AUDIO_ERROR,
    AUDIO_STREAM_LOST,
    VIDEO_RECORDING,
    VIDEO_GAP,
    VIDEO_WINDOW_CHANGED,
    VIDEO_PERMISSION,
    VIDEO_SEGMENT_CLOSED,
    VIDEO_ERROR,
    VIDEO_STREAM_LOST,
    HELPER_FAILED,
    START_FAILED,
    AUDIO_DOWN,
    AUDIO_BACK,
    HOST_SUSPENDED,
    AUDIO_LEVEL,
    MEET_HEALTH,
    MEET_PORT_HELD,
    MEET_PAGES_AWAY,
    EXTENSION_CONNECTION,
    CALL_CAPTIONS,
];

/// The lines no lifefs code logs yet.
pub(crate) const AWAITED: [&str; 6] = [
    CALL_STARTED,
    CALL_RESUMED,
    CALL_ENDED,
    CALL_RECORDING_STOPPED,
    CALL_RECORDING_RESUMED,
    HUDDLE_HEALTH,
];

/// Whether a log line with this `event.name` is one the detectors read. The desktop's telemetry
/// tap copies only these lines to the host.
#[must_use]
pub fn is_detector_line(event_name: &str) -> bool {
    EMITTED.contains(&event_name) || AWAITED.contains(&event_name)
}
