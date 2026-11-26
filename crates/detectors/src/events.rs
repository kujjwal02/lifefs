//! The `event.name` values and field keys detectors read. Copied from meeting-capture's
//! `telemetry::events` at 9ea7e3a: lifefs's telemetry crate has no such module.

pub const DETECTOR_EVENTS: &[&str] = &[
    CALL_STARTED,
    CALL_RESUMED,
    CALL_ENDED,
    CALL_RECORDING_STOPPED,
    CALL_RECORDING_RESUMED,
    CALL_CAPTIONS,
    MEET_HEALTH,
    MEET_PORT_HELD,
    MEET_PAGES_AWAY,
    EXTENSION_CONNECTION,
    HUDDLE_HEALTH,
    HOST_SUSPENDED,
    CAPTURE_AUDIO_RECORDING,
    CAPTURE_AUDIO_GAP,
    CAPTURE_AUDIO_ROTATED,
    CAPTURE_AUDIO_SEGMENT_CLOSED,
    CAPTURE_AUDIO_DEVICE_CHANGED,
    CAPTURE_AUDIO_MIC_UNAVAILABLE,
    CAPTURE_AUDIO_PERMISSION,
    CAPTURE_AUDIO_SLEEP,
    CAPTURE_AUDIO_WAKE,
    CAPTURE_AUDIO_ERROR,
    CAPTURE_AUDIO_STREAM_LOST,
    CAPTURE_VIDEO_RECORDING,
    CAPTURE_VIDEO_GAP,
    CAPTURE_VIDEO_WINDOW_CHANGED,
    CAPTURE_VIDEO_PERMISSION,
    CAPTURE_VIDEO_SEGMENT_CLOSED,
    CAPTURE_VIDEO_ERROR,
    CAPTURE_VIDEO_STREAM_LOST,
    CAPTURE_PROCESS_FAILED,
];

pub const AUDIO_CHANGE_CAUSE: &str = "audio.change_cause";
pub const AUDIO_LEVEL_PEAK: &str = "mc.audio.level.peak";
pub const AUDIO_SELF_SPEAKING: &str = "mc.audio.self_speaking";
pub const AUDIO_STEM: &str = "mc.audio.stem";
pub const AUDIO_STREAM: &str = "audio.stream";
pub const CALL_CAPTION_COUNT: &str = "call.caption_count";
pub const CALL_CAPTIONS: &str = "call.captions";
pub const CALL_ENDED: &str = "call.ended";
pub const CALL_ID: &str = "call.id";
pub const CALL_PLATFORM: &str = "call.platform";
pub const CALL_RECORDING_RESUMED: &str = "call.recording_resumed";
pub const CALL_RECORDING_STOPPED: &str = "call.recording_stopped";
pub const CALL_RESUMED: &str = "call.resumed";
pub const CALL_STARTED: &str = "call.started";
pub const CAPTION_IS_BACKLOG: &str = "mc.caption.is_backlog";
pub const CAPTION_LAST_AT: &str = "mc.caption.last_at";
pub const CAPTURE_AUDIO_DEVICE_CHANGED: &str = "capture.audio.device_changed";
pub const CAPTURE_AUDIO_MIC_UNAVAILABLE: &str = "capture.audio.mic_unavailable";
pub const CAPTURE_AUDIO_PERMISSION: &str = "capture.audio.permission";
pub const CAPTURE_AUDIO_RECORDING: &str = "capture.audio.recording";
pub const CAPTURE_AUDIO_SLEEP: &str = "capture.audio.sleep";
pub const CAPTURE_AUDIO_STREAM_LOST: &str = "capture.audio.stream_lost";
pub const CAPTURE_AUDIO_WAKE: &str = "capture.audio.wake";
pub const CAPTURE_HELPER: &str = "mc.capture.helper";
pub const CAPTURE_IS_FAILING: &str = "capture.is_failing";
pub const CAPTURE_PROCESS_FAILED: &str = "capture.process_failed";
pub const CAPTURE_VIDEO_ERROR: &str = "capture.video.error";
pub const CAPTURE_VIDEO_GAP: &str = "capture.video.gap";
pub const CAPTURE_VIDEO_PERMISSION: &str = "capture.video.permission";
pub const CAPTURE_VIDEO_RECORDING: &str = "capture.video.recording";
pub const CAPTURE_VIDEO_STREAM_LOST: &str = "capture.video.stream_lost";
pub const ERROR_TYPE: &str = "error.type";
pub const EXTENSION_CONNECTION: &str = "extension.connection";
pub const EXTENSION_IS_CONNECTED: &str = "browser.extension.is_connected";
pub const HOST_SUSPENDED: &str = "host.suspended";
pub const HOST_SUSPENDED_MS: &str = "mc.host.suspended_ms";
pub const HUDDLE_HEALTH: &str = "huddle.health";
pub const HUDDLE_HEALTH_FIELD: &str = "mc.huddle.health";
pub const MEET_CAPTION_SOURCE: &str = "mc.meet.caption_source";
pub const MEET_CAPTIONS: &str = "mc.meet.captions";
pub const MEET_HEALTH: &str = "meet.health";
pub const MEET_IS_CAPTION_FRAMES_FAILING: &str = "mc.meet.is_caption_frames_failing";
pub const MEET_IS_PAGES_AWAY: &str = "mc.meet.is_pages_away";
pub const MEET_IS_PORT_HELD: &str = "mc.meet.is_port_held";
pub const MEET_PAGES_AWAY: &str = "meet.pages_away";
pub const MEET_PORT_HELD: &str = "meet.port_held";
pub const PERMISSION_SERVICE: &str = "permission.service";
pub const PERMISSION_STATE: &str = "permission.state";
pub const CAPTURE_AUDIO_GAP: &str = "capture.audio.gap";
pub const CAPTURE_AUDIO_ROTATED: &str = "capture.audio.rotated";
pub const CAPTURE_AUDIO_SEGMENT_CLOSED: &str = "capture.audio.segment_closed";
pub const CAPTURE_AUDIO_ERROR: &str = "capture.audio.error";
pub const CAPTURE_VIDEO_WINDOW_CHANGED: &str = "capture.video.window_changed";
pub const CAPTURE_VIDEO_SEGMENT_CLOSED: &str = "capture.video.segment_closed";
pub const EVENT_NAME: &str = "event.name";
