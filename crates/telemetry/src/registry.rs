use serde::Serialize;

/// What a field's value is. The class decides where the value may be stored or sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldClass {
    /// Opaque identifier: ULID, hash, or a hashed name.
    Id,
    /// Value from a closed set, such as an error kind or a state name.
    Code,
    Count,
    DurationMs,
    Bytes,
    Version,
    Timestamp,
    /// Path with the home folder and personal names replaced.
    PathRedacted,
    /// Free text. Stays in local `debug/<scope>/text.jsonl`, never uploaded or kept in daily logs.
    Text,
}

impl FieldClass {
    /// Whether a value of this class may leave the device once upload exists.
    #[must_use]
    pub const fn is_shippable(self) -> bool {
        match self {
            Self::Id
            | Self::Code
            | Self::Count
            | Self::DurationMs
            | Self::Bytes
            | Self::Version
            | Self::Timestamp
            | Self::PathRedacted => true,
            Self::Text => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FieldSpec {
    pub key: &'static str,
    pub class: FieldClass,
    pub doc: &'static str,
}

const fn field(key: &'static str, class: FieldClass, doc: &'static str) -> FieldSpec {
    FieldSpec { key, class, doc }
}

/// Every log field key, sorted by key. Add a key here before a log line uses it.
// One field per line keeps the registry readable as a table.
#[rustfmt::skip]
static FIELDS: &[FieldSpec] = &[
    field("agent.runner", FieldClass::Code, "AgentRunner that made a model call, such as claude-code"),
    field("audio.change_cause", FieldClass::Code, "Why an audio stream moved to another device or was lost"),
    field("audio.delivered_rate_hz", FieldClass::Count, "Sample rate the tap delivered over a window, in Hz"),
    field("audio.previous_sample_rate_hz", FieldClass::Count, "Input sample rate of a stem before a rate change"),
    field("audio.sample_rate_hz", FieldClass::Count, "Input sample rate of an audio stream"),
    field("ax.error", FieldClass::Code, "Accessibility API error code of a failed read or press"),
    field("bluetooth.default_input", FieldClass::Code, "Whether the default input is a Bluetooth device"),
    field("bluetooth.default_output", FieldClass::Code, "Whether the default output is a Bluetooth device"),
    field("bluetooth.devices", FieldClass::Count, "Bluetooth audio devices the HAL lists"),
    field("browser.count", FieldClass::Count, "Browsers the native messaging manifest was written for"),
    field("calendar.unreadable_events", FieldClass::Count, "Stored calendar event bodies a match could not read"),
    field("call.count", FieldClass::Count, "Calls an idle sweep or a server start ended"),
    field("call.id", FieldClass::Id, "ULID made by the desktop at Call::Detected"),
    field("caption.overlay_lines", FieldClass::Count, "Overlay caption lines a huddle sent"),
    field("caption.row_edits", FieldClass::Count, "Times a caption row grew after it was first read"),
    field("caption.rows", FieldClass::Count, "Caption rows a huddle sent"),
    field("capture.stem", FieldClass::Code, "Stem a line is about: mic or remote"),
    field("cli.command", FieldClass::Code, "CLI subcommand path, such as tokens issue"),
    field("code.column", FieldClass::Count, "Source column of a panic"),
    field("code.filepath", FieldClass::PathRedacted, "Source file of a panic"),
    field("code.lineno", FieldClass::Count, "Source line of a panic"),
    field("coreaudio.os_status", FieldClass::Code, "OSStatus a Core Audio call returned"),
    field("debug_mode.until", FieldClass::Timestamp, "When debug mode ends, UTC"),
    field("device.id", FieldClass::Id, "Device id from enrolment"),
    field("device.is_alive", FieldClass::Code, "Whether the HAL reports an audio device as alive"),
    field("device.open_ms", FieldClass::DurationMs, "Time an audio device took to open"),
    field("device.settle_ms", FieldClass::DurationMs, "Wait after a device change before the helper acts on it"),
    field("device.uid", FieldClass::Text, "Core Audio UID of an audio device, which can hold a product name"),
    field("display.id", FieldClass::Id, "Core Graphics id of a display"),
    field("duration_ms", FieldClass::DurationMs, "Duration of the operation the line closes"),
    field("error.kind", FieldClass::Code, "Closed error kind of a failure"),
    field("error.type", FieldClass::Code, "Closed error or cause name of a failure"),
    field("event.name", FieldClass::Code, "What happened, such as process.panic"),
    field("exception.message", FieldClass::Text, "Panic or error message"),
    field("exception.stacktrace", FieldClass::Text, "Backtrace of a panic"),
    field("extraction.items.dropped", FieldClass::Count, "Note items the quote check dropped for having no found quote"),
    field("extraction.prompt_version", FieldClass::Version, "Prompt version an extraction ran with"),
    field("extraction.quotes.exact", FieldClass::Count, "Quotes found word for word in the cited line"),
    field("extraction.quotes.failed", FieldClass::Count, "Quotes found nowhere in the transcript"),
    field("extraction.quotes.fuzzy", FieldClass::Count, "Quotes mostly found in the cited line or a neighbour"),
    field("extraction.quotes.moved", FieldClass::Count, "Quotes found away from the cited line"),
    field("extraction.quotes.neighbour", FieldClass::Count, "Quotes found in the line next to the cited one"),
    field("extraction.repair.error_count", FieldClass::Count, "Errors a repair turn sends back to the model"),
    field("extraction.repair_turns", FieldClass::Count, "Repair turns an extraction used, at most 2"),
    field("file.directory", FieldClass::PathRedacted, "Folder a line is about"),
    field("file.name", FieldClass::Code, "Generated name of a media file, such as 00001.m4s, never a user file name"),
    field("file.path", FieldClass::PathRedacted, "File a line is about"),
    field("file.size", FieldClass::Bytes, "Size of a written file"),
    field("gap.cause", FieldClass::Code, "Why a stem span was filled with silence"),
    field("gap.length_ms", FieldClass::DurationMs, "Length of a silence gap in a stem"),
    field("gap.start_host_time_ns", FieldClass::Count, "Host clock time at the start of a gap, in ns"),
    field("gap.start_ms", FieldClass::DurationMs, "Position in the stem file where a gap starts"),
    field("gen_ai.request.model", FieldClass::Code, "Model a model call asked for"),
    field("gen_ai.usage.input_tokens", FieldClass::Count, "Input tokens a model call used"),
    field("gen_ai.usage.output_tokens", FieldClass::Count, "Output tokens a model call used"),
    field("hal.default_input_changed", FieldClass::Code, "Whether the default input changed since the last read"),
    field("hal.default_output_changed", FieldClass::Code, "Whether the default output changed since the last read"),
    field("hal.device_list_changed", FieldClass::Code, "Whether the audio device list changed since the last read"),
    field("hal.property", FieldClass::Code, "HAL property a change listener fired for"),
    field("http.request.method", FieldClass::Code, "HTTP method of a request"),
    field("http.response.status_code", FieldClass::Code, "HTTP status code of a response"),
    field("http.route", FieldClass::Code, "Route template of a request, without ids"),
    field("huddle.busy_reads", FieldClass::Count, "Caption list reads in a row that Slack did not answer in time"),
    field("huddle.health", FieldClass::Code, "How well the reader sees a huddle, such as healthy or degraded"),
    field("huddle.is_resumed", FieldClass::Code, "Whether a huddle continues one from the earlier run"),
    field("huddle.last_seq", FieldClass::Count, "Seq of the last huddle line the outbox accepted"),
    field("huddle.list_matches_cache", FieldClass::Code, "Whether a window walk found the caption list the reader reads"),
    field("input.revision", FieldClass::Id, "Input revision a pipeline run reads"),
    field("iokit.status", FieldClass::Code, "Status an IOKit power call returned"),
    field("job.attempt", FieldClass::Count, "Attempt number of a job, from 1"),
    field("job.count", FieldClass::Count, "Jobs a deploy or a lease sweep moved"),
    field("job.id", FieldClass::Id, "Job row id"),
    field("job.kind", FieldClass::Code, "Job kind"),
    field("job.owner_action", FieldClass::Code, "What the owner does so a waiting desktop job can run"),
    field("job.step", FieldClass::Code, "Step of a desktop job: repair, transcribe, finalize, diarize or archive"),
    field("job.window_count", FieldClass::Count, "Transcript windows a desktop job wrote lines for"),
    field("lifecycle.from", FieldClass::Code, "State before a transition"),
    field("lifecycle.name", FieldClass::Code, "Lifecycle enum name, such as call or job"),
    field("lifecycle.to", FieldClass::Code, "State after a transition"),
    field("log.line_bytes", FieldClass::Bytes, "Size of a line dropped for the line cap"),
    field("meet.caption.channel.age_ms", FieldClass::DurationMs, "Age of a caption channel when it was first read"),
    field("meet.caption.channel.id", FieldClass::Id, "Data channel id Meet gave a caption channel"),
    field("meet.caption.channel.is_own", FieldClass::Code, "Whether lifefs opened the channel itself"),
    field("meet.caption.channel.label", FieldClass::Code, "Label of a caption data channel"),
    field("meet.caption.channel.lifetime_ms", FieldClass::DurationMs, "How long a caption channel stayed open"),
    field("meet.caption.channel.max_retransmits", FieldClass::Count, "Retransmit limit of a caption channel"),
    field("meet.caption.channel.negotiated", FieldClass::Code, "Whether the channel was negotiated out of band"),
    field("meet.caption.channel.ordered", FieldClass::Code, "Whether the channel delivers in order"),
    field("meet.caption.channel.serial", FieldClass::Count, "Order in which caption channels opened in a page"),
    field("meet.caption.channels.is_meet_channel_seen", FieldClass::Code, "Whether Meet's own caption channel was seen"),
    field("meet.caption.channels.reopen_number", FieldClass::Count, "Times lifefs reopened its caption channels"),
    field("meet.caption.channels.wait_ms", FieldClass::DurationMs, "Wait before lifefs opened its caption channels"),
    field("meet.caption.control.kind", FieldClass::Code, "Kind of Meet's captions control"),
    field("meet.caption.control.label", FieldClass::Code, "Code for the captions control label"),
    field("meet.caption.control.notice", FieldClass::Code, "Code for the notice Meet shows about captions"),
    field("meet.caption.control.state", FieldClass::Code, "State of Meet's captions control"),
    field("meet.caption.control.state_before", FieldClass::Code, "State of Meet's captions control before the change"),
    field("meet.caption.press.active_element", FieldClass::Code, "Tag of the focused element at a captions press"),
    field("meet.caption.press.has_focus", FieldClass::Code, "Whether the page had focus at a captions press"),
    field("meet.caption.press.is_key_default_prevented", FieldClass::Code, "Whether the page cancelled the shortcut key"),
    field("meet.caption.press.is_visible", FieldClass::Code, "Whether the captions button was visible at a press"),
    field("meet.caption.press.kind", FieldClass::Code, "Click or shortcut"),
    field("meet.caption.press.number", FieldClass::Count, "Captions presses so far in the call"),
    field("meet.caption.press.reason", FieldClass::Code, "Why the extension pressed the captions control"),
    field("meet.session.id", FieldClass::Id, "Extension session id per Meet tab"),
    field("meeting.id", FieldClass::Id, "Meeting id written to note frontmatter"),
    field("message.id", FieldClass::Count, "Seq of a command the capture helper read"),
    field("mic.default_input_transport", FieldClass::Code, "Transport of the default input at a mic pick"),
    field("mic.dropped_samples", FieldClass::Count, "Samples of a new mic dropped before its first written sample"),
    field("mic.has_sound", FieldClass::Code, "Whether a new mic delivered sound before the swap"),
    field("mic.is_lost", FieldClass::Code, "Whether a mic stream error ended the stream"),
    field("mic.reason", FieldClass::Code, "Why the mic rule chose the input"),
    field("mic.rule", FieldClass::Code, "Mic pick rule in force"),
    field("mic.transport", FieldClass::Code, "Transport of the picked mic, such as built_in or bluetooth"),
    field("note.bytes_written", FieldClass::Bytes, "Bytes a note render wrote, 0 when the note was unchanged"),
    field("note.status", FieldClass::Code, "Whether a written note is complete or partial"),
    field("observation.id", FieldClass::Id, "Outbox and observation id"),
    field("permission.preflight_code", FieldClass::Code, "Code the screen recording preflight returned"),
    field("permission.service", FieldClass::Code, "macOS permission a check read, such as microphone"),
    field("permission.state", FieldClass::Code, "State of a macOS permission, such as granted or denied"),
    field("pipeline.outcome", FieldClass::Code, "What a meeting pipeline step did, such as too_short or reused"),
    field("power.ack_limit_ms", FieldClass::DurationMs, "Time macOS gives the helper to answer a sleep notice"),
    field("power.capabilities", FieldClass::Code, "Capability bits of a system power notice"),
    field("power.is_full_wake", FieldClass::Code, "Whether a power notice is a full wake"),
    field("process.pid", FieldClass::Count, "Process id"),
    field("recorder.is_file_full", FieldClass::Code, "A recorder dump file reached its cap"),
    field("recorder.line_count", FieldClass::Count, "Lines a recorder dump added"),
    field("recorder.reason", FieldClass::Code, "Why a recorder dump was written"),
    field("reminder.due_count", FieldClass::Count, "Calendar reminders a due read handed out"),
    field("reminder.outcome", FieldClass::Code, "What became of a calendar reminder, such as accepted or rejected"),
    field("reminder.recording_state", FieldClass::Code, "What the live recording meant for a reminded event, such as idle"),
    field("reminder.stage", FieldClass::Code, "Which reminder of an event: at_start or five_minutes_in"),
    field("repair.fixes", FieldClass::Code, "Fixes a repair made to a stem file, comma separated"),
    field("repair.fragments_added", FieldClass::Count, "Fragments on disk that repair added to the playlist"),
    field("repair.header_samples_before", FieldClass::Count, "Samples the stem header counted before repair"),
    field("repair.is_rebuilt_from_files", FieldClass::Code, "Whether repair rebuilt a segment entry from the files on disk"),
    field("repair.listed_samples_before", FieldClass::Count, "Samples audio.json listed for the stem before repair"),
    field("repair.partial_fragments_dropped", FieldClass::Count, "Partial fragment files that repair removed"),
    field("repair.positions_dropped", FieldClass::Count, "Recorded positions past the file end that repair capped"),
    field("repair.samples_after", FieldClass::Count, "Samples in the stem file after repair"),
    field("repair.trailing_bytes_cut", FieldClass::Bytes, "Bytes of a partial last sample that repair cut"),
    field("retry.delay_ms", FieldClass::DurationMs, "Wait before a failed outbox row is sent again"),
    field("segment.number", FieldClass::Count, "Number of a call audio segment, from 1"),
    field("segment.previous_number", FieldClass::Count, "Segment number before a rotation"),
    field("service.instance.id", FieldClass::Id, "Process instance id, set at start"),
    field("service.name", FieldClass::Code, "Service that wrote the line: desktop, server, cli, native-host, capture or jobs"),
    field("service.version", FieldClass::Version, "Version of the running binary"),
    field("slack.layout_profile", FieldClass::Code, "Layout profile id that matched the huddle window"),
    field("slack.version", FieldClass::Version, "Slack app version"),
    field("source.kind", FieldClass::Code, "SourceKind variant"),
    field("stem.ahead_ms", FieldClass::DurationMs, "How far a stem file runs ahead of host time"),
    field("stem.first_host_time_ns", FieldClass::Count, "Host clock time of the first buffer of a stem, in ns"),
    field("stem.position_ms", FieldClass::DurationMs, "Position in the stem file where an event applies"),
    field("stt.language", FieldClass::Code, "Call language code a desktop job transcribes in"),
    field("stt.limit", FieldClass::Code, "Which proxy limit refused a request: requests or bytes"),
    field("stt.route", FieldClass::Code, "Where a call's windows are heard: on_mac, on_mac_only or deepgram"),
    field("stt.upload_bytes", FieldClass::Bytes, "Audio bytes a speech-to-text request sent"),
    field("stt.upstream_status", FieldClass::Code, "HTTP status the speech-to-text provider answered"),
    field("tap.live_aggregates", FieldClass::Count, "Aggregate devices of this app alive at a tap sweep"),
    field("tap.mismatched_windows", FieldClass::Count, "Windows in a row where the tap rate differed from its stamp"),
    field("tap.rebuilds_in_episode", FieldClass::Count, "Tap rebuilds in the current run of device changes"),
    field("tap.stale_destroyed", FieldClass::Count, "Stale taps and aggregates a sweep destroyed"),
    field("tap.stale_found", FieldClass::Count, "Stale taps and aggregates a sweep found"),
    field("telemetry.dropped.fields_over_cap", FieldClass::Count, "Fields past 64 on a line, dropped since start"),
    field("telemetry.dropped.lines_over_disk_cap", FieldClass::Count, "Lines dropped at the 1 GB log cap since start"),
    field("telemetry.dropped.lines_over_size_cap", FieldClass::Count, "Lines over 16 KiB replaced since start"),
    field("telemetry.dropped.secret_fields", FieldClass::Count, "Secret-named keys dropped since start"),
    field("telemetry.dropped.unknown_fields", FieldClass::Count, "Unknown keys dropped since start"),
    field("thread.name", FieldClass::Code, "Thread name of a panic"),
    field("tool.name", FieldClass::Code, "Name of the MCP tool called"),
    field("trace.id", FieldClass::Id, "Trace id from an inbound W3C traceparent header"),
    field("transcript.caption_lines", FieldClass::Count, "Caption lines a window merge kept"),
    field("transcript.echo_words", FieldClass::Count, "Mic words a window merge dropped as echo of remote speech"),
    field("transcript.muted_echo_lines", FieldClass::Count, "Mic lines the echo step muted as repeats of remote speech"),
    field("transcript.segments", FieldClass::Count, "Segments in a parsed transcript"),
    field("transcript.speech_lines", FieldClass::Count, "Speech-to-text lines a window merge put in place of captions"),
    field("transcript.unnamed_lines", FieldClass::Count, "Remote speech lines a window merge could not name from a caption speaker"),
    field("transcript.unreadable_bodies", FieldClass::Count, "Stored bodies the parser skipped as unreadable"),
    field("update.version", FieldClass::Version, "App version an update check downloaded or installed"),
    field("video.capture_id", FieldClass::Id, "Id of one tab capture run in the extension"),
    field("video.change_cause", FieldClass::Code, "Why the captured window changed"),
    field("video.clock_offset_ms", FieldClass::DurationMs, "Offset of the tab clock from the call clock"),
    field("video.clock_step_ms", FieldClass::DurationMs, "Jump of the tab clock offset between two parts"),
    field("video.codec", FieldClass::Code, "Video codec of a segment"),
    field("video.duration_ms", FieldClass::DurationMs, "Length of a video fragment"),
    field("video.encoder_id", FieldClass::Code, "Id of the encoder VideoToolbox chose"),
    field("video.first_host_time_ns", FieldClass::Count, "Host clock time of the first frame of a segment, in ns"),
    field("video.fragment_count", FieldClass::Count, "Fragments in a video segment"),
    field("video.frames_captured", FieldClass::Count, "Frames the stream delivered in a segment"),
    field("video.frames_dropped", FieldClass::Count, "Frames dropped in a segment"),
    field("video.frames_encoded", FieldClass::Count, "Frames the encoder returned in a segment"),
    field("video.frames_output", FieldClass::Count, "Frames written to a segment"),
    field("video.frames_repeated", FieldClass::Count, "Frames repeated to hold the frame rate"),
    field("video.gap_cause", FieldClass::Code, "Why a video gap started"),
    field("video.gap_length_ms", FieldClass::DurationMs, "Length of a video gap in a report"),
    field("video.gap_ms", FieldClass::DurationMs, "Length of a video gap"),
    field("video.height_px", FieldClass::Count, "Height of the video frame, in pixels"),
    field("video.is_hardware", FieldClass::Code, "Whether the encoder runs in hardware"),
    field("video.is_on_screen", FieldClass::Code, "Whether the captured window is on screen"),
    field("video.is_open_gop_allowed", FieldClass::Code, "Whether the encoder may emit open GOPs"),
    field("video.is_recorded", FieldClass::Code, "Whether a segment kept any video"),
    field("video.lookup_id", FieldClass::Id, "Sequence id of a window lookup"),
    field("video.lookup_purpose", FieldClass::Code, "Why a window lookup ran"),
    field("video.part", FieldClass::Count, "Part number of a tab video capture"),
    field("video.quiet_ms", FieldClass::DurationMs, "Time since the stream last delivered a frame"),
    field("video.rebuild_cause", FieldClass::Code, "Why the video stream was rebuilt"),
    field("video.rebuilds", FieldClass::Count, "Stream rebuilds in a segment"),
    field("video.source", FieldClass::Code, "Where the video of a segment comes from"),
    field("video.status", FieldClass::Code, "OS status code of a failed video call"),
    field("video.stream_rebuilds", FieldClass::Count, "Stream rebuilds in a segment, in a report"),
    field("video.stream_stop", FieldClass::Code, "Why the capture stream stopped"),
    field("video.width_px", FieldClass::Count, "Width of the video frame, in pixels"),
    field("video.window_change", FieldClass::Code, "Why the captured window changed, at the capture helper"),
    field("video.window_hint.bundle_id", FieldClass::Code, "Bundle id of the app the window hint names"),
    field("video.window_hint.window_id", FieldClass::Id, "Window id the window hint names"),
    field("video.window_id", FieldClass::Id, "Core Graphics id of the captured window"),
];

/// The whole registry, sorted by key.
#[must_use]
pub fn fields() -> &'static [FieldSpec] {
    FIELDS
}

#[must_use]
pub fn lookup(key: &str) -> Option<&'static FieldSpec> {
    FIELDS
        .binary_search_by(|spec| spec.key.cmp(key))
        .ok()
        .and_then(|index| FIELDS.get(index))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCheck {
    Known(&'static FieldSpec),
    /// Dropped and counted in release builds.
    Unknown,
}

/// Look up a key at log time. Debug builds stop on an unknown key so it is fixed before release.
#[must_use]
pub fn check_key(key: &str) -> KeyCheck {
    let check = lookup(key).map_or(KeyCheck::Unknown, KeyCheck::Known);
    debug_assert!(
        check != KeyCheck::Unknown,
        "log field `{key}` is not in the telemetry registry"
    );
    check
}
