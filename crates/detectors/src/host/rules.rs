//! The detectors of one call.

use jiff::Timestamp;

use crate::captions::{HuddleCaptions, MeetCaptions};
use crate::capture::{AudioHelper, Mic, RemoteAudio, Video};
use crate::context::CallPlatform;
use crate::detector::Detector;

/// The caption rules a call runs, by its platform.
pub(crate) enum CaptionRules {
    /// No line named the platform yet.
    Unknown,
    Meet(MeetCaptions),
    Huddle(HuddleCaptions),
}

impl CaptionRules {
    pub(crate) fn platform(&self) -> Option<CallPlatform> {
        match self {
            Self::Unknown => None,
            Self::Meet(_) => Some(CallPlatform::Meet),
            Self::Huddle(_) => Some(CallPlatform::SlackHuddle),
        }
    }

    pub(crate) fn detector(&self) -> Option<&dyn Detector> {
        match self {
            Self::Unknown => None,
            Self::Meet(meet) => Some(meet),
            Self::Huddle(huddle) => Some(huddle),
        }
    }

    fn detector_mut(&mut self) -> Option<&mut dyn Detector> {
        match self {
            Self::Unknown => None,
            Self::Meet(meet) => Some(meet),
            Self::Huddle(huddle) => Some(huddle),
        }
    }
}

pub(crate) struct CallDetectors {
    pub(crate) captions: CaptionRules,
    mic: Mic,
    remote: RemoteAudio,
    audio_helper: AudioHelper,
    video: Video,
}

impl CallDetectors {
    pub(crate) fn new(opened_at: Timestamp) -> Self {
        Self {
            captions: CaptionRules::Unknown,
            mic: Mic::new(),
            remote: RemoteAudio::new(opened_at),
            audio_helper: AudioHelper::new(opened_at),
            video: Video::new(opened_at),
        }
    }

    /// Starts the platform's caption rules. A call keeps the first platform it learns.
    pub(crate) fn learn_platform(&mut self, platform: CallPlatform, opened_at: Timestamp) {
        self.captions = match (&self.captions, platform) {
            (CaptionRules::Unknown, CallPlatform::Meet) => {
                CaptionRules::Meet(MeetCaptions::new(opened_at))
            }
            (CaptionRules::Unknown, CallPlatform::SlackHuddle) => {
                CaptionRules::Huddle(HuddleCaptions::new(opened_at))
            }
            (
                CaptionRules::Meet(_) | CaptionRules::Huddle(_),
                CallPlatform::Meet | CallPlatform::SlackHuddle,
            ) => return,
        };
    }

    /// Captions first: the order edges of one moment come out in.
    pub(crate) fn each(&self) -> impl Iterator<Item = &dyn Detector> {
        let capture: [&dyn Detector; 4] =
            [&self.mic, &self.remote, &self.audio_helper, &self.video];
        self.captions.detector().into_iter().chain(capture)
    }

    pub(crate) fn each_mut(&mut self) -> impl Iterator<Item = &mut dyn Detector> {
        let capture: [&mut dyn Detector; 4] = [
            &mut self.mic,
            &mut self.remote,
            &mut self.audio_helper,
            &mut self.video,
        ];
        self.captions.detector_mut().into_iter().chain(capture)
    }
}
