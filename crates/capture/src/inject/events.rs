//! The timetable's event names: each closed list, its spelling, and the parse that checks an
//! entry against every list once, at process start.

use std::fmt;

/// Events the record or video loop applies itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DeviceEvent {
    /// The listeners' flags, as if the HAL had reported the change.
    DefaultInput,
    DefaultOutput,
    DeviceList,
    /// The recording mic's stream reports its device gone.
    MicLost,
    /// The mic delivers exact zeros from now on, as a muted mic does.
    MicZeros,
    /// The mic delivers what its device hears again.
    MicSound,
    /// The lid reads closed from now on, or open again.
    LidClosed,
    LidOpen,
    /// The next new mic stream delivers no buffers.
    CandidateNoBuffers,
    /// The next tap to open delivers no buffers. At 0 s it is the segment's first tap.
    TapSilentOpen,
    /// The tap's format listener reports a rate change.
    TapFormat,
    /// The tap's device stops, followed by an output route change.
    TapStall,
    /// The tap's device stops with no route change: a rebuild follows after 5 s.
    TapStallQuiet,
    /// The tap's aggregate is destroyed under its running IO proc.
    TapDead,
    /// A private aggregate appears and goes, so the real device-list listener fires.
    HalProbe,
    /// The video stream's callbacks are dropped from now on, as a hung stream sends none.
    VideoStall,
    /// The video stream sends one idle status and then nothing, as `ScreenCaptureKit` does for
    /// a window whose picture stops changing.
    VideoStill,
    /// The video stream's callbacks arrive again.
    VideoResume,
}

impl DeviceEvent {
    const ALL: [Self; 18] = [
        Self::DefaultInput,
        Self::DefaultOutput,
        Self::DeviceList,
        Self::MicLost,
        Self::MicZeros,
        Self::MicSound,
        Self::LidClosed,
        Self::LidOpen,
        Self::CandidateNoBuffers,
        Self::TapSilentOpen,
        Self::TapFormat,
        Self::TapStall,
        Self::TapStallQuiet,
        Self::TapDead,
        Self::HalProbe,
        Self::VideoStall,
        Self::VideoStill,
        Self::VideoResume,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::DefaultInput => "default-input",
            Self::DefaultOutput => "default-output",
            Self::DeviceList => "device-list",
            Self::MicLost => "mic-lost",
            Self::MicZeros => "mic-zeros",
            Self::MicSound => "mic-sound",
            Self::LidClosed => "lid-closed",
            Self::LidOpen => "lid-open",
            Self::CandidateNoBuffers => "candidate-no-buffers",
            Self::TapSilentOpen => "tap-silent-open",
            Self::TapFormat => "tap-format",
            Self::TapStall => "tap-stall",
            Self::TapStallQuiet => "tap-stall-quiet",
            Self::TapDead => "tap-dead",
            Self::HalProbe => "hal-probe",
            Self::VideoStall => "video-stall",
            Self::VideoStill => "video-still",
            Self::VideoResume => "video-resume",
        }
    }
}

impl fmt::Display for DeviceEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// Power events, sent from their own thread as the sleep watch would send them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PowerInjection {
    Sleep,
    Wake,
    /// A wake without graphics. The sleep watch then waits for the real full wake.
    DarkWake,
}

impl PowerInjection {
    const ALL: [Self; 3] = [Self::Sleep, Self::Wake, Self::DarkWake];

    const fn name(self) -> &'static str {
        match self {
            Self::Sleep => "sleep",
            Self::Wake => "wake",
            Self::DarkWake => "dark-wake",
        }
    }
}

impl fmt::Display for PowerInjection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// What the video preflight reads for Screen Recording, from the event's time on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PermissionInjection {
    ScreenRecordingRefused,
    /// The real state counts again.
    ScreenRecordingRestored,
}

impl PermissionInjection {
    const ALL: [Self; 2] = [Self::ScreenRecordingRefused, Self::ScreenRecordingRestored];

    const fn name(self) -> &'static str {
        match self {
            Self::ScreenRecordingRefused => "screen-recording-refused",
            Self::ScreenRecordingRestored => "screen-recording-restored",
        }
    }
}

/// One timetable entry's event, of whichever kind.
pub(super) enum ScheduledEvent {
    Device(DeviceEvent),
    Power(PowerInjection),
    Permission(PermissionInjection),
}

impl ScheduledEvent {
    /// The event `name` spells, or `None` when it names none.
    pub(super) fn parse(name: &str) -> Option<Self> {
        if let Some(event) = DeviceEvent::ALL
            .into_iter()
            .find(|event| event.name() == name)
        {
            return Some(Self::Device(event));
        }
        if let Some(event) = PowerInjection::ALL
            .into_iter()
            .find(|event| event.name() == name)
        {
            return Some(Self::Power(event));
        }
        PermissionInjection::ALL
            .into_iter()
            .find(|event| event.name() == name)
            .map(Self::Permission)
    }
}

/// Every valid event name, for the error that names a bad entry.
pub(super) fn valid_names() -> String {
    let device = DeviceEvent::ALL.map(DeviceEvent::name);
    let power = PowerInjection::ALL.map(PowerInjection::name);
    let permission = PermissionInjection::ALL.map(PermissionInjection::name);
    device
        .into_iter()
        .chain(power)
        .chain(permission)
        .collect::<Vec<_>>()
        .join(", ")
}
