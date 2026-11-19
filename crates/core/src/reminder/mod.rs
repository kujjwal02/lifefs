//! Calendar reminders (mrec spec 7.3): which occurrences are due a reminder now, and the words
//! of each. Lifted from mrec `engine/src/modules/speakers/reminders.rs`. Pure: the caller reads
//! the clock, the calendar, the live call and the stored deliveries, and passes them in.

mod delivery;
mod wording;

use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::{ClosedSet, UnknownVariant};

pub use delivery::{
    DeliveryProgress, MAX_DELIVERY_ATTEMPTS, RETRY_DELAY_MS, ReminderDelivery,
    ReminderDeliveryError, ReminderDeliveryEvent, ReminderDeliveryState, step,
};
pub use wording::{ReminderWording, wording};

/// How often the desktop asks for due reminders.
pub const POLL_INTERVAL_S: u64 = 15;
/// How long after its start time a stage stays due. It covers scheduler jitter, not a backlog
/// after sleep or app launch.
pub const STAGE_GRACE_MS: i64 = 60_000;
/// The second stage starts this long after the event does.
pub const FOLLOW_UP_AFTER_MS: i64 = 5 * 60_000;
/// One poll hands out at most this many reminders, so a calendar full of events that start
/// together cannot flood the notification center.
pub const MAX_REMINDERS_PER_POLL: usize = 8;
/// Longer event ids are refused: no calendar writes one, so a longer id is a corrupt row.
const MAX_EVENT_ID_BYTES: usize = 8192;
const OCCURRENCE_KEY_HEX_CHARS: usize = 64;

/// Which of an occurrence's two reminders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum ReminderStage {
    /// 0 to 60 s after the start.
    AtStart,
    /// 5 to 6 min after the start.
    FiveMinutesIn,
}

impl ClosedSet for ReminderStage {
    const FIELD: &'static str = "reminder_stage";
}

impl ReminderStage {
    /// The stage whose band holds `now`, if any. An event outside both bands is never reminded,
    /// and so is an event that has ended or whose times are not a real span.
    #[must_use]
    pub fn at(now: Timestamp, starts_at: Timestamp, ends_at: Timestamp) -> Option<Self> {
        if ends_at <= starts_at || ends_at <= now {
            return None;
        }
        let elapsed_ms = now
            .as_millisecond()
            .saturating_sub(starts_at.as_millisecond());
        if (0..STAGE_GRACE_MS).contains(&elapsed_ms) {
            Some(Self::AtStart)
        } else if (FOLLOW_UP_AFTER_MS..FOLLOW_UP_AFTER_MS + STAGE_GRACE_MS).contains(&elapsed_ms) {
            Some(Self::FiveMinutesIn)
        } else {
            None
        }
    }
}

/// One occurrence of a calendar event: SHA-256 of the event id and the start time, as 64 hex
/// characters. It is what the delivery table stores, so no title, invitee or link is kept there.
/// A rescheduled occurrence has a new start and so a new key.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct OccurrenceKey(String);

/// The text is not 64 lowercase hex characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("occurrence_key must be 64 lowercase hex characters")]
pub struct InvalidOccurrenceKey;

impl OccurrenceKey {
    #[must_use]
    pub fn of(event_id: &str, starts_at: Timestamp) -> Self {
        let mut hash = Sha256::new();
        hash.update(event_id.as_bytes());
        hash.update(starts_at.as_millisecond().to_le_bytes());
        let digest: [u8; 32] = hash.finalize().into();
        let mut hex = String::with_capacity(OCCURRENCE_KEY_HEX_CHARS);
        for byte in digest {
            // A nibble is below 16, so each call yields one lowercase digit.
            hex.extend(char::from_digit(u32::from(byte >> 4), 16));
            hex.extend(char::from_digit(u32::from(byte & 0x0f), 16));
        }
        Self(hex)
    }

    /// # Errors
    /// [`InvalidOccurrenceKey`] for text [`OccurrenceKey::of`] cannot have written.
    pub fn parse(text: &str) -> Result<Self, InvalidOccurrenceKey> {
        let is_hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
        if text.len() == OCCURRENCE_KEY_HEX_CHARS && text.bytes().all(is_hex) {
            Ok(Self(text.to_owned()))
        } else {
            Err(InvalidOccurrenceKey)
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A timed calendar event the owner has not declined or cancelled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarOccurrence {
    pub event_id: String,
    /// Empty when the event has no title. Content: never logged.
    pub title: String,
    pub starts_at: Timestamp,
    pub ends_at: Timestamp,
}

/// Which calendar event the live call records, as far as the caller can tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordedEvent {
    Confirmed { event_id: String },
    Unconfirmed,
}

/// One call being recorded now. `Idle` is no call: an empty list means the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveRecording {
    Idle,
    Recording(RecordedEvent),
    Paused(RecordedEvent),
}

/// What the live recording means for one occurrence. Only `Matching` suppresses its reminder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum RecordingState {
    Idle,
    Matching,
    PausedMatching,
    ActiveUnconfirmed,
    PausedUnconfirmed,
}

impl ClosedSet for RecordingState {
    const FIELD: &'static str = "recording_state";
}

impl RecordingState {
    /// What one live call means for the event `event_id`.
    #[must_use]
    pub fn for_event(event_id: &str, recording: &LiveRecording) -> Self {
        let is_this_event = |recorded: &RecordedEvent| match recorded {
            RecordedEvent::Confirmed { event_id: recorded } => recorded == event_id,
            RecordedEvent::Unconfirmed => false,
        };
        match recording {
            LiveRecording::Idle => Self::Idle,
            LiveRecording::Recording(recorded) if is_this_event(recorded) => Self::Matching,
            LiveRecording::Recording(_) => Self::ActiveUnconfirmed,
            LiveRecording::Paused(recorded) if is_this_event(recorded) => Self::PausedMatching,
            LiveRecording::Paused(_) => Self::PausedUnconfirmed,
        }
    }

    /// What every live call together means for the event: the state that says most about it.
    /// Two Meet tabs can be live at once, and one recording of the event is enough.
    #[must_use]
    pub fn across(event_id: &str, recordings: &[LiveRecording]) -> Self {
        recordings
            .iter()
            .map(|recording| Self::for_event(event_id, recording))
            .max_by_key(|state| state.certainty())
            .unwrap_or(Self::Idle)
    }

    const fn certainty(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::PausedUnconfirmed => 1,
            Self::ActiveUnconfirmed => 2,
            Self::PausedMatching => 3,
            Self::Matching => 4,
        }
    }
}

/// The stored delivery of one stage of one occurrence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredDelivery {
    pub occurrence_key: OccurrenceKey,
    pub stage: ReminderStage,
    pub delivery: ReminderDelivery,
}

/// A reminder to claim and then show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DueReminder {
    pub occurrence_key: OccurrenceKey,
    pub stage: ReminderStage,
    /// For the log: never the title.
    pub recording_state: RecordingState,
    pub wording: ReminderWording,
    /// When this stage's band ends. A rejected delivery is retried only before it.
    pub stage_closes_at: Timestamp,
}

/// The reminders to hand out at `now`, at most [`MAX_REMINDERS_PER_POLL`], in event order.
///
/// An occurrence is skipped when a recording of it runs unpaused, when its stage already has a
/// delivery that is not waiting for a due retry, or when another row of the same occurrence is
/// already in the list (a calendar shared by two accounts stores the event twice).
#[must_use]
pub fn due(
    now: Timestamp,
    events: &[CalendarOccurrence],
    recordings: &[LiveRecording],
    deliveries: &[StoredDelivery],
) -> Vec<DueReminder> {
    let mut reminders: Vec<DueReminder> = Vec::new();
    for event in events {
        if reminders.len() >= MAX_REMINDERS_PER_POLL {
            break;
        }
        if !is_usable_event_id(&event.event_id) {
            continue;
        }
        let Some(stage) = ReminderStage::at(now, event.starts_at, event.ends_at) else {
            continue;
        };
        let occurrence_key = OccurrenceKey::of(&event.event_id, event.starts_at);
        let is_listed = reminders
            .iter()
            .any(|reminder| reminder.occurrence_key == occurrence_key);
        if is_listed || !is_claimable(now, &occurrence_key, stage, deliveries) {
            continue;
        }
        let recording_state = RecordingState::across(&event.event_id, recordings);
        let Some(wording) = wording(&event.title, stage, recording_state) else {
            continue;
        };
        reminders.push(DueReminder {
            occurrence_key,
            stage,
            recording_state,
            wording,
            stage_closes_at: stage_closes_at(stage, event.starts_at, event.ends_at),
        });
    }
    reminders
}

fn is_usable_event_id(event_id: &str) -> bool {
    !event_id.is_empty()
        && event_id.len() <= MAX_EVENT_ID_BYTES
        && !event_id.chars().any(char::is_control)
}

fn is_claimable(
    now: Timestamp,
    occurrence_key: &OccurrenceKey,
    stage: ReminderStage,
    deliveries: &[StoredDelivery],
) -> bool {
    deliveries
        .iter()
        .filter(|stored| stored.stage == stage && &stored.occurrence_key == occurrence_key)
        .all(|stored| match stored.delivery {
            ReminderDelivery::RetryWaiting { retry_at } => retry_at <= now,
            ReminderDelivery::Claimed | ReminderDelivery::Delivered | ReminderDelivery::GaveUp => {
                false
            }
        })
}

/// The end of a stage's band: the grace after the stage's start, or the event's end if sooner.
#[must_use]
pub fn stage_closes_at(
    stage: ReminderStage,
    starts_at: Timestamp,
    ends_at: Timestamp,
) -> Timestamp {
    let opens_after_ms = match stage {
        ReminderStage::AtStart => 0,
        ReminderStage::FiveMinutesIn => FOLLOW_UP_AFTER_MS,
    };
    let closes_at_ms = starts_at
        .as_millisecond()
        .saturating_add(opens_after_ms + STAGE_GRACE_MS);
    // A start so far in the future that the band overflows cannot be due; the event's end is
    // then the only bound left.
    Timestamp::from_millisecond(closes_at_ms).map_or(ends_at, |closes_at| closes_at.min(ends_at))
}
