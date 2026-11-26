//! Meet's caption rules, over what the extension reports about the page and its port.

use jiff::Timestamp;
use strum::{EnumString, IntoStaticStr, VariantArray};

use super::{CAPTION_STALL, SILENCE_LIMIT};
use crate::context::CallContext;
use crate::detector::{Detector, DetectorKind};
use crate::problem::Problem;
use crate::signal::{CallMoment, CallSignal, MeetSignal, PagePresence, PortHold};

/// What Meet's captions button says, from `meet.captions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumString, IntoStaticStr, VariantArray)]
#[strum(serialize_all = "snake_case")]
pub(crate) enum MeetCaptionsShown {
    On,
    Off,
    /// Meet refuses captions: the button is disabled or says they are unavailable.
    Unavailable,
}

/// Where the extension reads captions from, from `meet.caption_source`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumString, IntoStaticStr, VariantArray)]
#[strum(serialize_all = "snake_case")]
pub enum CaptionSource {
    Channel,
    Dom,
    #[strum(serialize = "none")]
    Neither,
}

/// What the page said of its caption source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptionSourceReport {
    /// The page has not said yet. A rejoin forgets what the old page said.
    Unreported,
    Reported(CaptionSource),
}

/// Whether the frames on the caption channels decode, from `meet.is_caption_frames_failing`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptionFrames {
    Decoding,
    Failing,
}

pub(crate) struct MeetCaptions {
    port: PortHold,
    pages: PagePresence,
    shown: MeetCaptionsShown,
    frames: CaptionFrames,
    pub(crate) source: CaptionSourceReport,
    now: Timestamp,
}

impl MeetCaptions {
    pub(crate) fn new(opened_at: Timestamp) -> Self {
        Self {
            port: PortHold::Held,
            pages: PagePresence::Present,
            shown: MeetCaptionsShown::Off,
            frames: CaptionFrames::Decoding,
            source: CaptionSourceReport::Unreported,
            now: opened_at,
        }
    }

    // What the old page said about captions no longer holds on a rejoin.
    fn forget_page(&mut self) {
        self.port = PortHold::Held;
        self.pages = PagePresence::Present;
        self.shown = MeetCaptionsShown::Off;
        self.frames = CaptionFrames::Decoding;
        self.source = CaptionSourceReport::Unreported;
    }

    fn take_meet(&mut self, signal: MeetSignal) {
        match signal {
            MeetSignal::Health {
                shown,
                source,
                frames,
            } => {
                self.shown = shown.unwrap_or(self.shown);
                self.source = source.map_or(self.source, CaptionSourceReport::Reported);
                self.frames = frames.unwrap_or(self.frames);
            }
            MeetSignal::Port(hold) => self.port = hold,
            MeetSignal::Pages(pages) => self.pages = pages,
        }
    }

    fn take_moment(&mut self, moment: CallMoment) {
        match moment {
            CallMoment::Resumed => self.forget_page(),
            CallMoment::Started
            | CallMoment::Ended
            | CallMoment::RecordingStopped
            | CallMoment::RecordingResumed => {}
        }
    }

    /// The cause in view once no caption arrived for `CAPTION_STALL`.
    fn stalled_problem(&self, is_silent: bool) -> Option<Problem> {
        // The extension hides captions once a caption arrived on its own channels, which keep
        // streaming. Only then is "off" no cause. It reports the channel source only after a
        // caption on the channels the page has now.
        let is_off_a_cause = self.source != CaptionSourceReport::Reported(CaptionSource::Channel);
        // The DOM reader does not need the frames.
        let is_frames_failing = self.frames == CaptionFrames::Failing
            && self.source != CaptionSourceReport::Reported(CaptionSource::Dom);
        // Meet's button can read "unavailable" while the extension's channels keep streaming
        // captions, so it is a cause only when the channel is not the source.
        match self.shown {
            MeetCaptionsShown::Unavailable if is_off_a_cause => {
                Some(Problem::MeetCaptionsUnavailable)
            }
            MeetCaptionsShown::On | MeetCaptionsShown::Off | MeetCaptionsShown::Unavailable
                if is_frames_failing =>
            {
                Some(Problem::CaptionParseFailures)
            }
            MeetCaptionsShown::Off if is_off_a_cause => Some(Problem::MeetCaptionsOff),
            MeetCaptionsShown::On | MeetCaptionsShown::Off | MeetCaptionsShown::Unavailable => {
                is_silent.then_some(Problem::CaptionsSilent)
            }
        }
    }
}

impl Detector for MeetCaptions {
    fn kind(&self) -> DetectorKind {
        DetectorKind::MeetCaptions
    }

    fn take(&mut self, signal: &CallSignal, at: Timestamp, _context: &CallContext<'_>) {
        self.now = self.now.max(at);
        match signal {
            CallSignal::Meet(meet) => self.take_meet(*meet),
            CallSignal::Moment(moment) => self.take_moment(*moment),
            CallSignal::Captions(_)
            | CallSignal::Huddle(_)
            | CallSignal::Audio(_)
            | CallSignal::Video(_)
            | CallSignal::ClockOnly => {}
        }
    }

    fn advance(&mut self, at: Timestamp) {
        self.now = self.now.max(at);
    }

    fn next_deadline(&self, context: &CallContext<'_>) -> Option<Timestamp> {
        if context.is_stopped_by_user() || self.port == PortHold::Dropped {
            return None;
        }
        context
            .captions
            .next_quiet_deadline(&[CAPTION_STALL, SILENCE_LIMIT], self.now, context)
    }

    fn problem(&self, context: &CallContext<'_>) -> Option<Problem> {
        if context.is_stopped_by_user() {
            return None;
        }
        if self.port == PortHold::Dropped {
            return Some(Problem::ExtensionDisconnected);
        }
        let quiet_for = context.elapsed(context.captions.quiet_since(), self.now);
        if quiet_for < CAPTION_STALL {
            return None;
        }
        match self.pages {
            PagePresence::Away => Some(Problem::MeetPageAway),
            PagePresence::Present => self.stalled_problem(quiet_for >= SILENCE_LIMIT),
        }
    }
}
