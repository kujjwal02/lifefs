//! Device, power, video and permission events a debug build injects on a timetable, so the
//! device rules and the sleep path run without touching the user's devices or sleeping the Mac.
//! Set `LIFEFS_CAPTURE_INJECT` to a list such as `5:mic-lost,12:tap-stall,30:sleep,32:wake`:
//! seconds since the process started, then the event. `0:screen-recording-refused` makes the
//! video preflight read Screen Recording as denied from then on, and
//! `screen-recording-restored` lets the real state count again, so the warning runs without
//! revoking the grant. Release builds do not contain this module.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use capture::inject::{Injection, detached_sleep_ack, inject};
use capture::{CallAudioSource, HalChanges, PermissionState, PowerEvent, RemoteSource};
use video_capture::mac::stream::StreamEvent;

mod events;

use events::{DeviceEvent, PermissionInjection, PowerInjection, ScheduledEvent, valid_names};

const SCHEDULE_VARIABLE: &str = "LIFEFS_CAPTURE_INJECT";
const OUTPUT_CHANGED: HalChanges = HalChanges {
    default_input: false,
    default_output: true,
    device_list: false,
};

/// What the mic's samples reach the stem as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MicFeed {
    Heard,
    /// Exact zeros, as a muted mic delivers.
    Zeroed,
}

/// What the next new stream of a kind delivers. Applies to one stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NextStream {
    Delivers,
    Silenced,
}

/// The lid state the record loop reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LidState {
    /// The real state counts.
    Real,
    Open,
    Closed,
}

/// What the video stream's callbacks reach the loop as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VideoFeed {
    Live,
    /// Every callback but a stop is dropped.
    Stalled,
    /// The next callback arrives as an idle status, then every one but a stop is dropped.
    StillBeforeIdle,
    StillAfterIdle,
}

/// Everything the injected events changed, read by the hooks in the record and video loops.
struct Injected {
    device_events: Vec<(Instant, DeviceEvent)>,
    permission_events: Vec<(Instant, PermissionInjection)>,
    mic: MicFeed,
    next_candidate: NextStream,
    next_tap: NextStream,
    lid: LidState,
    video: VideoFeed,
}

static INJECTED: Mutex<Injected> = Mutex::new(Injected {
    device_events: Vec::new(),
    permission_events: Vec::new(),
    mic: MicFeed::Heard,
    next_candidate: NextStream::Delivers,
    next_tap: NextStream::Delivers,
    lid: LidState::Real,
    video: VideoFeed::Live,
});

fn injected() -> std::sync::MutexGuard<'static, Injected> {
    INJECTED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Reads the timetable once at process start. Power events go to `on_power` from their own
/// thread; device events wait for the record or video loop to take them.
pub(crate) fn start(on_power: impl Fn(PowerEvent) + Send + 'static) {
    let Ok(schedule) = std::env::var(SCHEDULE_VARIABLE) else {
        return;
    };
    let started = Instant::now();
    let mut power = Vec::new();
    let mut state = injected();
    for (seconds, event) in schedule_entries(&schedule) {
        let at = started + Duration::from_secs_f64(seconds.max(0.0));
        match event {
            // The first tap opens before the record loop applies any event.
            ScheduledEvent::Device(DeviceEvent::TapSilentOpen) if seconds <= 0.0 => {
                state.next_tap = NextStream::Silenced;
            }
            ScheduledEvent::Device(event) => state.device_events.push((at, event)),
            ScheduledEvent::Power(event) => power.push((at, event)),
            ScheduledEvent::Permission(event) => state.permission_events.push((at, event)),
        }
    }
    drop(state);
    tracing::info!(inject.schedule = schedule, "inject.scheduled");
    if !power.is_empty() {
        spawn_power_thread(power, on_power);
    }
}

fn spawn_power_thread(
    power: Vec<(Instant, PowerInjection)>,
    on_power: impl Fn(PowerEvent) + Send + 'static,
) {
    let spawned = std::thread::Builder::new()
        .name("inject-power".to_owned())
        .spawn(move || send_power_events(power, &on_power));
    if let Err(error) = spawned {
        tracing::warn!(exception.message = %error, "inject.thread_failed");
    }
}

/// The timetable's `<seconds>:<event>` entries, in order. A bad entry is logged and skipped.
fn schedule_entries(schedule: &str) -> Vec<(f64, ScheduledEvent)> {
    schedule
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .filter_map(|entry| {
            let parsed = entry.split_once(':').and_then(|(seconds, name)| {
                Some((seconds.parse::<f64>().ok()?, ScheduledEvent::parse(name)?))
            });
            if parsed.is_none() {
                tracing::warn!(
                    inject.entry = entry,
                    inject.valid_events = %valid_names(),
                    "inject.bad_entry"
                );
            }
            parsed
        })
        .collect()
}

fn send_power_events(power: Vec<(Instant, PowerInjection)>, on_power: &impl Fn(PowerEvent)) {
    for (at, event) in power {
        std::thread::sleep(at.saturating_duration_since(Instant::now()));
        tracing::info!(inject.event = %event, "inject.power");
        match event {
            PowerInjection::Sleep => on_power(PowerEvent::WillSleep(detached_sleep_ack())),
            PowerInjection::Wake => on_power(PowerEvent::Woke),
            PowerInjection::DarkWake => inject(Injection::PoweredOn {
                has_graphics: false,
            }),
        }
    }
}

/// The device events whose time has come, in order.
fn take_due_device_events() -> Vec<DeviceEvent> {
    let mut state = injected();
    if state.device_events.is_empty() {
        return Vec::new();
    }
    let now = Instant::now();
    let (due, later): (Vec<_>, Vec<_>) = state
        .device_events
        .drain(..)
        .partition(|(at, _)| *at <= now);
    state.device_events = later;
    due.into_iter().map(|(_, event)| event).collect()
}

/// Applies the due events in the audio record loop. Video events go unused here.
pub(crate) fn apply_due_audio_events(source: &mut CallAudioSource) {
    for event in take_due_device_events() {
        tracing::info!(inject.event = %event, "inject.device");
        apply_audio_event(event, source);
    }
}

fn apply_audio_event(event: DeviceEvent, source: &mut CallAudioSource) {
    match event {
        DeviceEvent::DefaultInput => inject(Injection::HalChanged(HalChanges {
            default_input: true,
            ..HalChanges::default()
        })),
        DeviceEvent::DefaultOutput => inject(Injection::HalChanged(OUTPUT_CHANGED)),
        DeviceEvent::DeviceList => inject(Injection::HalChanged(HalChanges {
            device_list: true,
            ..HalChanges::default()
        })),
        DeviceEvent::MicLost => {
            if let Some(mic) = source.mic() {
                mic.mark_lost();
            }
        }
        DeviceEvent::MicZeros => injected().mic = MicFeed::Zeroed,
        DeviceEvent::MicSound => injected().mic = MicFeed::Heard,
        DeviceEvent::LidClosed => injected().lid = LidState::Closed,
        DeviceEvent::LidOpen => injected().lid = LidState::Open,
        DeviceEvent::CandidateNoBuffers => injected().next_candidate = NextStream::Silenced,
        DeviceEvent::TapSilentOpen => injected().next_tap = NextStream::Silenced,
        DeviceEvent::TapFormat | DeviceEvent::TapStall | DeviceEvent::TapStallQuiet => {
            if let Some(remote) = source.remote_mut() {
                apply_tap_event(event, remote);
            }
        }
        DeviceEvent::TapDead => {
            if let Some(remote) = source.remote_mut() {
                remote.destroy_aggregate_for_test();
            }
        }
        DeviceEvent::HalProbe => inject(Injection::DeviceListProbe),
        DeviceEvent::VideoStall | DeviceEvent::VideoStill | DeviceEvent::VideoResume => {
            tracing::warn!(inject.event = %event, "inject.not_for_audio");
        }
    }
}

/// The tap's own faults. A stall with a route change is the loud kind; a quiet one waits for
/// the 5 s delivery check.
fn apply_tap_event(event: DeviceEvent, remote: &mut RemoteSource) {
    match event {
        DeviceEvent::TapFormat => remote.mark_format_changed(),
        DeviceEvent::TapStall => {
            remote.stall_for_test();
            inject(Injection::HalChanged(OUTPUT_CHANGED));
        }
        DeviceEvent::TapStallQuiet => remote.stall_for_test(),
        DeviceEvent::DefaultInput
        | DeviceEvent::DefaultOutput
        | DeviceEvent::DeviceList
        | DeviceEvent::MicLost
        | DeviceEvent::MicZeros
        | DeviceEvent::MicSound
        | DeviceEvent::LidClosed
        | DeviceEvent::LidOpen
        | DeviceEvent::CandidateNoBuffers
        | DeviceEvent::TapSilentOpen
        | DeviceEvent::TapDead
        | DeviceEvent::HalProbe
        | DeviceEvent::VideoStall
        | DeviceEvent::VideoStill
        | DeviceEvent::VideoResume => {}
    }
}

/// Applies the due events in the video segment loop. Audio events go unused here.
pub(crate) fn apply_due_video_events() {
    for event in take_due_device_events() {
        apply_video_event(event);
    }
}

fn apply_video_event(event: DeviceEvent) {
    tracing::info!(inject.event = %event, "inject.video");
    let Some(feed) = video_feed_of(event) else {
        tracing::warn!(inject.event = %event, "inject.not_for_video");
        return;
    };
    injected().video = feed;
}

/// The video feed a video event sets; `None` for an event of the audio or power paths.
const fn video_feed_of(event: DeviceEvent) -> Option<VideoFeed> {
    match event {
        DeviceEvent::VideoStall => Some(VideoFeed::Stalled),
        DeviceEvent::VideoStill => Some(VideoFeed::StillBeforeIdle),
        DeviceEvent::VideoResume => Some(VideoFeed::Live),
        DeviceEvent::DefaultInput
        | DeviceEvent::DefaultOutput
        | DeviceEvent::DeviceList
        | DeviceEvent::MicLost
        | DeviceEvent::MicZeros
        | DeviceEvent::MicSound
        | DeviceEvent::LidClosed
        | DeviceEvent::LidOpen
        | DeviceEvent::CandidateNoBuffers
        | DeviceEvent::TapSilentOpen
        | DeviceEvent::TapFormat
        | DeviceEvent::TapStall
        | DeviceEvent::TapStallQuiet
        | DeviceEvent::TapDead
        | DeviceEvent::HalProbe => None,
    }
}

/// The Screen Recording state the latest due injection sets, or `None` while the real one
/// counts.
pub(crate) fn screen_recording_state() -> Option<PermissionState> {
    let state = injected();
    let now = Instant::now();
    let latest = state
        .permission_events
        .iter()
        .filter(|(at, _)| *at <= now)
        .max_by_key(|(at, _)| *at)?;
    match latest.1 {
        PermissionInjection::ScreenRecordingRefused => Some(PermissionState::Denied),
        PermissionInjection::ScreenRecordingRestored => None,
    }
}

/// Zeroes the mic's drained samples while a `mic-zeros` holds.
pub(crate) fn zero_mic_samples(samples: &mut [f32]) {
    if injected().mic == MicFeed::Zeroed {
        samples.fill(0.0);
    }
}

/// What this new mic stream delivers. Takes the injection, so it applies to one stream.
pub(crate) fn take_next_candidate() -> NextStream {
    std::mem::replace(&mut injected().next_candidate, NextStream::Delivers)
}

/// What this new tap delivers. Takes the injection, so it applies to one tap.
pub(crate) fn take_next_tap() -> NextStream {
    std::mem::replace(&mut injected().next_tap, NextStream::Delivers)
}

/// The injected lid state, or `None` while the real one counts.
pub(crate) fn lid_closed() -> Option<bool> {
    match injected().lid {
        LidState::Real => None,
        LidState::Open => Some(false),
        LidState::Closed => Some(true),
    }
}

/// The callback as the injected feed lets it through, if at all. Runs on the stream's queue. A
/// stop always passes, as a hung stream still reports one.
pub(crate) fn pass_video_event(event: StreamEvent) -> Option<StreamEvent> {
    if matches!(event, StreamEvent::Stopped(_)) {
        return Some(event);
    }
    let mut state = injected();
    match state.video {
        VideoFeed::Live => Some(event),
        VideoFeed::Stalled | VideoFeed::StillAfterIdle => None,
        VideoFeed::StillBeforeIdle => {
            state.video = VideoFeed::StillAfterIdle;
            Some(StreamEvent::Idle)
        }
    }
}
