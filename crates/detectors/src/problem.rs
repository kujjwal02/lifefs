//! The closed list of problems a call can have, and the layer each one points at.

use crate::context::ExtensionLink;

/// The part of the system a problem points at. Declaration order is depth order, lowest layer
/// first: on a tie, the verdict blames the earlier layer, since a lower layer's fault explains
/// the symptoms above it. Reordering the variants changes verdicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Layer {
    /// The audio capture helper process.
    AudioHelper,
    /// The video helper, its stream or Screen Recording.
    Video,
    /// The process tap, its aggregate or its permission.
    AudioRemote,
    /// The mic stream, its device or its permission.
    AudioMic,
    /// The extension's port or the browser.
    Extension,
    /// The Meet tab.
    MeetPage,
    /// Meet's caption feature or its button.
    MeetCaptions,
    /// The extension's caption frame parser.
    CaptionDecoder,
    /// The Slack window reader.
    HuddleReader,
    /// No caption arrives and no cause is in view.
    Captions,
}

impl Layer {
    /// The layer's code, as the verdict names it.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::AudioHelper => "audio_helper",
            Self::Video => "video",
            Self::AudioRemote => "audio_remote",
            Self::AudioMic => "audio_mic",
            Self::Extension => "extension",
            Self::MeetPage => "meet_page",
            Self::MeetCaptions => "meet_captions",
            Self::CaptionDecoder => "caption_decoder",
            Self::HuddleReader => "huddle_reader",
            Self::Captions => "captions",
        }
    }

    /// Whether the layer records media rather than captions.
    #[must_use]
    pub fn is_capture(self) -> bool {
        match self {
            Self::AudioHelper | Self::Video | Self::AudioRemote | Self::AudioMic => true,
            Self::Extension
            | Self::MeetPage
            | Self::MeetCaptions
            | Self::CaptionDecoder
            | Self::HuddleReader
            | Self::Captions => false,
        }
    }
}

/// Why part of a call is not recording. One closed list for every detector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Problem {
    /// Meet's captions are off, so no caption arrives.
    MeetCaptionsOff,
    /// Meet refuses captions: its button is disabled or says they are unavailable.
    MeetCaptionsUnavailable,
    /// Frames arrive on a caption channel, and none of them decode.
    CaptionParseFailures,
    /// Captions are on and nothing arrived for 2 minutes.
    CaptionsSilent,
    /// Nothing arrived for 2 minutes, and the source cannot tell whether captions are on.
    NoCaptions,
    /// No extension port holds the call: the browser quit or crashed, or the extension stopped.
    ExtensionDisconnected,
    /// Every Meet tab of the call closed, reloaded or crashed, and none came back yet.
    MeetPageAway,
    /// Slack's captions are off.
    HuddleCaptionsOff,
    /// No layout profile can read the huddle window.
    HuddleCaptionsUnreadable,
    MicPermissionRefused,
    /// The mic stream stopped and no replacement records yet.
    MicLost,
    /// The mic delivers only zeros.
    MicDigitalSilence,
    AudioCapturePermissionRefused,
    /// The process tap stopped or died and no rebuilt tap records yet.
    RemoteLost,
    /// The tap delivers only zeros while the user talks, so nobody answers in the recording.
    RemoteDigitalSilence,
    /// The audio helper exited, hung or did not start.
    AudioHelperDown,
    /// The Mac woke and no audio segment opened.
    AudioNotResumed,
    ScreenRecordingRefused,
    /// The video helper exited, hung or did not start.
    VideoHelperDown,
    /// The window stream stopped or stalled and the helper rebuilds it.
    VideoStreamLost,
}

impl Problem {
    /// The code in `error.type`. Meet's and Slack's captions off share one: the layer tells
    /// them apart.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::MeetCaptionsOff | Self::HuddleCaptionsOff => "captions_off",
            Self::MeetCaptionsUnavailable => "meet_captions_unavailable",
            Self::CaptionParseFailures => "caption_parse_failures",
            Self::CaptionsSilent => "captions_silent",
            Self::NoCaptions => "no_captions",
            Self::ExtensionDisconnected => "extension_disconnected",
            Self::MeetPageAway => "meet_page_away",
            Self::HuddleCaptionsUnreadable => "huddle_captions_unreadable",
            Self::MicPermissionRefused => "mic_permission_refused",
            Self::MicLost => "mic_lost",
            Self::MicDigitalSilence => "mic_digital_silence",
            Self::AudioCapturePermissionRefused => "audio_capture_permission_refused",
            Self::RemoteLost => "remote_lost",
            Self::RemoteDigitalSilence => "remote_digital_silence",
            Self::AudioHelperDown => "audio_helper_down",
            Self::AudioNotResumed => "audio_not_resumed",
            Self::ScreenRecordingRefused => "screen_recording_refused",
            Self::VideoHelperDown => "video_helper_down",
            Self::VideoStreamLost => "video_stream_lost",
        }
    }

    /// What the user reads about the problem, lower case unless it starts with a name. The tray,
    /// the notifications and the extension's popup and toolbar show the same words for one
    /// problem.
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            Self::MeetCaptionsOff | Self::HuddleCaptionsOff => "captions are off",
            Self::MeetCaptionsUnavailable => "Meet refuses captions in this call",
            Self::CaptionParseFailures => "captions arrive but cannot be read",
            Self::CaptionsSilent => "no caption for 2 min while captions are on",
            Self::NoCaptions => "no caption for 2 min",
            Self::ExtensionDisconnected => "the desktop app lost the Chrome extension",
            Self::MeetPageAway => "the Meet tab is gone",
            Self::HuddleCaptionsUnreadable => "the huddle window cannot be read",
            Self::MicPermissionRefused => "Microphone access is off",
            Self::MicLost => "your mic is lost",
            Self::MicDigitalSilence => "your mic records only silence",
            Self::AudioCapturePermissionRefused => "System Audio Recording access is off",
            Self::RemoteLost => "the other people's sound is lost",
            Self::RemoteDigitalSilence => "the other people's sound records only silence",
            Self::AudioHelperDown => "the audio recorder is not running",
            Self::AudioNotResumed => "audio did not restart after sleep",
            Self::ScreenRecordingRefused => "Screen Recording access is off",
            Self::VideoHelperDown => "the video recorder is not running",
            Self::VideoStreamLost => "the call video stopped",
        }
    }

    /// The problem in a row that already names captions, such as `Captions: off · 12 captions`,
    /// so the row does not say "caption" three times. Other problems keep `describe`.
    #[must_use]
    pub const fn caption_status(self) -> &'static str {
        match self {
            Self::MeetCaptionsOff | Self::HuddleCaptionsOff => "off",
            Self::MeetCaptionsUnavailable => "refused by Meet",
            Self::CaptionParseFailures => "unreadable",
            Self::CaptionsSilent => "silent for 2 min",
            Self::NoCaptions => "none for 2 min",
            Self::HuddleCaptionsUnreadable => "huddle window unreadable",
            Self::ExtensionDisconnected
            | Self::MeetPageAway
            | Self::MicPermissionRefused
            | Self::MicLost
            | Self::MicDigitalSilence
            | Self::AudioCapturePermissionRefused
            | Self::RemoteLost
            | Self::RemoteDigitalSilence
            | Self::AudioHelperDown
            | Self::AudioNotResumed
            | Self::ScreenRecordingRefused
            | Self::VideoHelperDown
            | Self::VideoStreamLost => self.describe(),
        }
    }

    #[must_use]
    pub fn layer(self) -> Layer {
        match self {
            Self::ExtensionDisconnected => Layer::Extension,
            Self::MeetPageAway => Layer::MeetPage,
            Self::MeetCaptionsOff | Self::MeetCaptionsUnavailable => Layer::MeetCaptions,
            Self::CaptionParseFailures => Layer::CaptionDecoder,
            Self::HuddleCaptionsOff | Self::HuddleCaptionsUnreadable => Layer::HuddleReader,
            Self::CaptionsSilent | Self::NoCaptions => Layer::Captions,
            Self::MicPermissionRefused | Self::MicLost | Self::MicDigitalSilence => Layer::AudioMic,
            Self::AudioCapturePermissionRefused | Self::RemoteLost | Self::RemoteDigitalSilence => {
                Layer::AudioRemote
            }
            Self::AudioHelperDown | Self::AudioNotResumed => Layer::AudioHelper,
            Self::ScreenRecordingRefused | Self::VideoHelperDown | Self::VideoStreamLost => {
                Layer::Video
            }
        }
    }

    /// Whether the problem gets a notification once it lasts 30 s.
    // A tab that went away usually means the call ended, and the extension ends it if no tab
    // comes back. A disconnect with no extension port left is a browser that quit; with one
    // left, the extension lost the call while the browser runs.
    pub(crate) fn deserves_notice(self, extension: ExtensionLink) -> bool {
        match self {
            Self::MeetPageAway => false,
            Self::ExtensionDisconnected => extension == ExtensionLink::Connected,
            Self::MeetCaptionsOff
            | Self::MeetCaptionsUnavailable
            | Self::CaptionParseFailures
            | Self::CaptionsSilent
            | Self::NoCaptions
            | Self::HuddleCaptionsOff
            | Self::HuddleCaptionsUnreadable
            | Self::MicPermissionRefused
            | Self::MicLost
            | Self::MicDigitalSilence
            | Self::AudioCapturePermissionRefused
            | Self::RemoteLost
            | Self::RemoteDigitalSilence
            | Self::AudioHelperDown
            | Self::AudioNotResumed
            | Self::ScreenRecordingRefused
            | Self::VideoHelperDown
            | Self::VideoStreamLost => true,
        }
    }
}
