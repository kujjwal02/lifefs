//! What the user hears about a call, each notification once.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;

use crate::context::{CallFacts, HostPower, UserRecording};
use crate::detector::DetectorKind;
use crate::problem::Problem;

/// What the user hears about a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// The first caption arrived.
    Recording,
    /// A caption problem lasted 30 s. Once per problem in one outage.
    CaptionTrouble(Problem),
    /// A caption arrived after a `CaptionTrouble`. It ends the outage.
    RecordingAgain,
    /// The call ended with no caption.
    NoTranscript,
    /// A capture problem lasted 30 s.
    CaptureTrouble(Problem),
    /// A capture problem cleared after its `CaptureTrouble`.
    CaptureBack(Problem),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Announcement {
    #[default]
    Unannounced,
    Announced,
}

/// Whether a caption would be news: one after a caption trouble notice is a recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Recovery {
    #[default]
    NotOwed,
    OwedSince(Timestamp),
}

/// What the call announced, so each notification goes out once, even when a state flips back
/// and forth. The host is rebuilt from a call's lines, so the book is too.
#[derive(Debug, Default)]
pub(crate) struct NoticeBook {
    recording: Announcement,
    no_transcript: Announcement,
    /// The problems announced in each detector's current outage. A caption outage ends at a
    /// "Recording again"; a capture outage at its clear.
    outages: BTreeMap<DetectorKind, BTreeSet<Problem>>,
    caption_recovery: Recovery,
}

impl NoticeBook {
    /// `problem` of `kind` lasted long enough to tell the user. `None`: this outage told of
    /// the problem already.
    pub(crate) fn problem_lasted(
        &mut self,
        kind: DetectorKind,
        problem: Problem,
        at: Timestamp,
    ) -> Option<Notice> {
        let is_new_in_outage = self.outages.entry(kind).or_default().insert(problem);
        if problem.layer().is_capture() {
            is_new_in_outage.then_some(Notice::CaptureTrouble(problem))
        } else {
            self.caption_recovery = Recovery::OwedSince(at);
            is_new_in_outage.then_some(Notice::CaptionTrouble(problem))
        }
    }

    /// A capture detector shows no problem, which ends its outage. A sleep hides every capture
    /// problem, so the outage waits for the wake: the problem may still be there, and "back"
    /// would then be false.
    pub(crate) fn capture_clear(&mut self, kind: DetectorKind, facts: CallFacts) -> Option<Notice> {
        if facts.power == HostPower::Asleep {
            return None;
        }
        // A caption outage ends at a "Recording again", not at a clear.
        if !self.is_capture_outage(kind) {
            return None;
        }
        let outage = self.outages.remove(&kind)?;
        // The user's stop is no recovery to announce.
        if facts.recording == UserRecording::StoppedByUser {
            return None;
        }
        // One detector's problems share a medium, which is all the notice names.
        outage
            .into_iter()
            .min_by_key(|problem| problem.code())
            .map(Notice::CaptureBack)
    }

    /// Captions record, and the latest reached the app at `last_caption_at`. The first
    /// "Recording" also tells of a recovery from a problem before it.
    pub(crate) fn captions_recording(
        &mut self,
        last_caption_at: Option<Timestamp>,
    ) -> Option<Notice> {
        let is_recovered = match (self.caption_recovery, last_caption_at) {
            (Recovery::OwedSince(owed_since), Some(caption_at)) => caption_at > owed_since,
            (Recovery::OwedSince(_), None) | (Recovery::NotOwed, Some(_) | None) => false,
        };
        let notice = match self.recording {
            Announcement::Unannounced => {
                self.recording = Announcement::Announced;
                Notice::Recording
            }
            Announcement::Announced if is_recovered => Notice::RecordingAgain,
            Announcement::Announced => return None,
        };
        self.end_caption_outage();
        Some(notice)
    }

    pub(crate) fn call_ended(&mut self, caption_count: u64) -> Option<Notice> {
        if caption_count > 0 || self.no_transcript == Announcement::Announced {
            return None;
        }
        self.no_transcript = Announcement::Announced;
        Some(Notice::NoTranscript)
    }

    pub(crate) fn call_resumed(&mut self) {
        self.outages.clear();
        self.caption_recovery = Recovery::NotOwed;
    }

    fn is_capture_outage(&self, kind: DetectorKind) -> bool {
        self.outages
            .get(&kind)
            .is_some_and(|problems| problems.iter().all(|problem| problem.layer().is_capture()))
    }

    // A later outage, even with the same problem, is announced again. The 30 s notice delay
    // keeps short flaps quiet.
    fn end_caption_outage(&mut self) {
        let capture_kinds: Vec<DetectorKind> = self
            .outages
            .keys()
            .copied()
            .filter(|kind| self.is_capture_outage(*kind))
            .collect();
        self.outages.retain(|kind, _| capture_kinds.contains(kind));
        self.caption_recovery = Recovery::NotOwed;
    }
}
