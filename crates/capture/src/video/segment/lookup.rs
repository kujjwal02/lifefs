//! Window lookups: finding the window, and telling a hidden window from a hung stream.

use std::time::{Duration, Instant};

use capture_protocol::{VideoGapCause, VideoRebuildCause, WindowHint};
use video_capture::mac::window::{LOOKUP_LIMIT, WindowLookup, look_up_window};

use super::encoding::FRAME_INTERVAL_NS;
use super::{FrameStatus, STALL_LIMIT, Segment, SegmentError, SegmentStop};

pub(super) const LOOKUP_INTERVAL: Duration = Duration::from_secs(1);

/// What a running lookup is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LookupPurpose {
    /// No window is recorded: the segment's first, or one that closed.
    Find,
    /// The stream stopped or failed to start, so a new one needs a fresh window.
    Rebuild,
    /// The stream went quiet after a complete frame; the lookup tells a hidden window from a
    /// hung stream.
    StallCheck,
    /// The stream went quiet after a hidden status. The lookup tells a hidden window from a
    /// closed one and never rebuilds: a locked screen lists its windows on screen.
    PresenceCheck,
}

pub(super) struct LookupState {
    /// The id, purpose and start of the lookup in flight.
    pub(super) in_flight: Option<(u64, LookupPurpose, Instant)>,
    pub(super) next_id: u64,
    /// When the next lookup may start, for the purpose waiting on it.
    pub(super) due: Option<(Instant, LookupPurpose)>,
    pub(super) count: u64,
}

impl LookupState {
    /// The segment's first lookup is due at once.
    pub(super) fn new(now: Instant) -> Self {
        Self {
            in_flight: None,
            next_id: 1,
            due: Some((now, LookupPurpose::Find)),
            count: 0,
        }
    }
}

impl Segment<'_> {
    /// Asks for a lookup when the stream has been quiet too long, to learn why.
    pub(super) fn watch_stall(&mut self, now: Instant) {
        let has_stream = self
            .window
            .as_ref()
            .is_some_and(|window| window.stream.is_some());
        if has_stream
            && now.duration_since(self.last_callback) >= STALL_LIMIT
            && self.lookup.in_flight.is_none()
            && self.lookup.due.is_none()
        {
            let purpose = match self.last_status {
                // ScreenCaptureKit answers a start at once with a frame or a hidden status, so
                // silence from the start is a hang too.
                FrameStatus::NotYet | FrameStatus::Complete => Some(LookupPurpose::StallCheck),
                FrameStatus::Hidden => Some(LookupPurpose::PresenceCheck),
                // A still window, or a huddle with every camera off, says idle once. A stream
                // that hangs after its idle status looks the same, so it goes unnoticed until
                // the window changes: rebuilding every still window would cut the recording.
                FrameStatus::Idle => None,
            };
            if let Some(purpose) = purpose {
                tracing::info!(
                    video.quiet_ms = now.duration_since(self.last_callback).as_millis(),
                    video.lookup_purpose = ?purpose,
                    "video.stream_quiet"
                );
                self.lookup.due = Some((now, purpose));
            }
        }
    }

    /// The app saw the huddle window reopen. A lookup in flight asks for the old id, so its
    /// answer is dropped and a new one starts.
    pub(super) fn follow_hint(&mut self, hint: WindowHint) {
        let is_recorded = self
            .window
            .as_ref()
            .is_some_and(|window| window.listed.window_id == hint.window_id);
        tracing::info!(
            video.window_id = hint.window_id,
            video.is_recorded = is_recorded,
            "video.window_hint_changed"
        );
        self.hint = hint;
        if is_recorded {
            return;
        }
        self.lookup.in_flight = None;
        self.lookup.due = Some((Instant::now(), LookupPurpose::Find));
    }

    pub(super) fn run_due_lookup(&mut self, now: Instant) {
        if let Some((id, purpose, since)) = self.lookup.in_flight {
            if now.duration_since(since) < LOOKUP_LIMIT {
                return;
            }
            tracing::warn!(video.lookup_id = id, "video.window_lookup_timed_out");
            self.lookup.in_flight = None;
            self.lookup.due = Some((now, purpose));
        }
        let Some((at, purpose)) = self.lookup.due else {
            return;
        };
        if now < at {
            return;
        }
        self.lookup.due = None;
        let id = self.lookup.next_id;
        self.lookup.next_id += 1;
        self.lookup.count += 1;
        self.lookup.in_flight = Some((id, purpose, now));
        let channel = self.channels.lookups.clone();
        look_up_window(self.hint.clone(), move |lookup| {
            let _unheard = channel.send((id, lookup));
        });
    }

    pub(super) fn lookup_done(
        &mut self,
        id: u64,
        lookup: WindowLookup,
    ) -> Result<Option<SegmentStop>, SegmentError> {
        let Some((in_flight, purpose, _)) = self.lookup.in_flight else {
            return Ok(None);
        };
        if in_flight != id {
            return Ok(None);
        }
        self.lookup.in_flight = None;
        match (purpose, lookup) {
            (_, WindowLookup::Failed { message }) => {
                tracing::warn!(exception.message = message, "video.window_lookup_failed");
                self.lookup.due = Some((Instant::now() + LOOKUP_INTERVAL, purpose));
            }
            (LookupPurpose::Find, WindowLookup::NotFound) => {
                self.lookup.due = Some((Instant::now() + LOOKUP_INTERVAL, LookupPurpose::Find));
            }
            (
                LookupPurpose::Rebuild | LookupPurpose::StallCheck | LookupPurpose::PresenceCheck,
                WindowLookup::NotFound,
            ) => {
                self.window_closed()?;
            }
            (LookupPurpose::StallCheck, WindowLookup::Found { listed, .. })
                if !listed.is_on_screen =>
            {
                // A minimised window or one on another Space sends nothing; that is no hang.
                self.open_gap(VideoGapCause::WindowHidden);
                self.last_callback = Instant::now();
            }
            (LookupPurpose::StallCheck, WindowLookup::Found { .. }) => {
                let gap_start_ns = self.last_captured_ns.map(|last| last + FRAME_INTERVAL_NS);
                self.rebuild(VideoRebuildCause::Stalled, gap_start_ns)?;
            }
            // Still there; the next check comes after another quiet spell.
            (LookupPurpose::PresenceCheck, WindowLookup::Found { .. }) => {
                self.last_callback = Instant::now();
            }
            (
                LookupPurpose::Find | LookupPurpose::Rebuild,
                WindowLookup::Found { window, listed },
            ) => {
                return self.start_stream(&window, listed);
            }
        }
        Ok(None)
    }
}
