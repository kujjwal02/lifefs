//! The huddle's lines the detectors read: `call.captions`, with the caption count and when the
//! last caption arrived, and `huddle.health`. Each carries the huddle's `call.id`, the keyed hash
//! of its call key (the huddle id), as the capture's lines of the huddle do, so the detectors
//! join them into one call.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::SourceKind;
use lifefs_huddle_captions::{HuddleHealth, HuddleId};
use telemetry::CallLogKey;

/// A huddle whose captions moved logs `call.captions` at most this often, as meeting-capture
/// did. The first caption of a huddle logs at once.
const CAPTION_LINE_INTERVAL: SignedDuration = SignedDuration::from_secs(5);

/// One `call.captions` line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CaptionsLine {
    pub(super) caption_count: u64,
    pub(super) last_at: Timestamp,
}

/// What the huddle's `call.captions` lines said so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CaptionLog {
    NoHuddle,
    /// The last line of `huddle_id` went out at `logged_at` and holds every caption read.
    UpToDate {
        huddle_id: HuddleId,
        logged_at: Timestamp,
    },
    /// Captions arrived within `CAPTION_LINE_INTERVAL` of the last line. The line they owe goes
    /// out with the next read past the interval, or at the huddle's end.
    Owed {
        huddle_id: HuddleId,
        logged_at: Timestamp,
        owed: CaptionsLine,
    },
}

/// What the reader told about the huddle's captions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CaptionEvent {
    /// Captions of `huddle_id` were read or changed at `at`; `caption_count` were read so far.
    Read {
        huddle_id: HuddleId,
        caption_count: u64,
        at: Timestamp,
    },
    Ended {
        huddle_id: HuddleId,
    },
}

impl CaptionLog {
    /// The log after `event`, and the line to write now. Pure.
    #[must_use]
    pub(super) fn step(self, event: CaptionEvent) -> (Self, Option<CaptionsLine>) {
        match event {
            CaptionEvent::Read {
                huddle_id,
                caption_count,
                at,
            } => {
                let line = CaptionsLine {
                    caption_count,
                    last_at: at,
                };
                match self.logged_at_of(&huddle_id) {
                    Some(logged_at) if !is_interval_over(logged_at, at) => (
                        Self::Owed {
                            huddle_id,
                            logged_at,
                            owed: line,
                        },
                        None,
                    ),
                    Some(_) | None => (
                        Self::UpToDate {
                            huddle_id,
                            logged_at: at,
                        },
                        Some(line),
                    ),
                }
            }
            CaptionEvent::Ended { huddle_id } => {
                // Another huddle's end leaves this one's log as it is.
                if self.huddle_id() != Some(&huddle_id) {
                    return (self, None);
                }
                match self {
                    Self::Owed { owed, .. } => (Self::NoHuddle, Some(owed)),
                    Self::NoHuddle | Self::UpToDate { .. } => (Self::NoHuddle, None),
                }
            }
        }
    }

    const fn huddle_id(&self) -> Option<&HuddleId> {
        match self {
            Self::NoHuddle => None,
            Self::UpToDate { huddle_id, .. } | Self::Owed { huddle_id, .. } => Some(huddle_id),
        }
    }

    /// When the last line of `huddle_id` went out. `None` before its first line.
    fn logged_at_of(&self, huddle_id: &HuddleId) -> Option<Timestamp> {
        match self {
            Self::UpToDate {
                huddle_id: logged,
                logged_at,
            }
            | Self::Owed {
                huddle_id: logged,
                logged_at,
                ..
            } if logged == huddle_id => Some(*logged_at),
            Self::NoHuddle | Self::UpToDate { .. } | Self::Owed { .. } => None,
        }
    }
}

fn is_interval_over(logged_at: Timestamp, at: Timestamp) -> bool {
    at.duration_since(logged_at) >= CAPTION_LINE_INTERVAL
}

/// Writes the huddle's detector lines under its `call.id`.
pub(super) struct HuddleCallLines {
    call_log_key: CallLogKey,
}

impl HuddleCallLines {
    pub(super) const fn new(call_log_key: CallLogKey) -> Self {
        Self { call_log_key }
    }

    pub(super) fn log_captions(&self, huddle_id: &HuddleId, line: CaptionsLine) {
        let log_id = self.call_log_key.log_id(huddle_id.as_str());
        tracing::info!(
            event.name = "call.captions",
            call.id = log_id.as_str(),
            source.kind = <&'static str>::from(SourceKind::SlackHuddle),
            call.caption_count = line.caption_count,
            caption.last_at = %line.last_at,
            "huddle captions counted"
        );
    }

    pub(super) fn log_health(&self, huddle_id: &HuddleId, health: HuddleHealth) {
        let log_id = self.call_log_key.log_id(huddle_id.as_str());
        tracing::info!(
            event.name = "huddle.health",
            call.id = log_id.as_str(),
            source.kind = <&'static str>::from(SourceKind::SlackHuddle),
            huddle.health = health.as_str(),
            "huddle health changed"
        );
    }
}
