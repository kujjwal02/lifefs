//! The delivery lifecycle of one reminder stage. A claim is stored before the notification is
//! submitted. Only a definite rejection reopens a claim, for a bounded number of retries; an
//! unknown outcome (timeout, crash) never replays a stage.

use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::{ClosedSet, UnknownVariant};

/// A rejected delivery is tried again this long after the rejection.
pub const RETRY_DELAY_MS: i64 = 15_000;
/// Claims per stage, the first one included.
pub const MAX_DELIVERY_ATTEMPTS: u8 = 3;

/// Where the delivery of one stage is. Every change goes through [`step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReminderDelivery {
    /// A desktop holds the claim and is submitting the notification. A desktop that dies here
    /// leaves the row as it is, so the stage is never shown twice.
    Claimed,
    /// The OS accepted the notification.
    Delivered,
    /// The OS rejected the notification. The stage may be claimed again from `retry_at`.
    RetryWaiting { retry_at: Timestamp },
    /// No further attempt: the attempts ran out, the stage's band closed, or the outcome is
    /// unknown.
    GaveUp,
}

impl ReminderDelivery {
    /// The state without its data: the stored `state` column.
    #[must_use]
    pub const fn kind(&self) -> ReminderDeliveryState {
        match self {
            Self::Claimed => ReminderDeliveryState::Claimed,
            Self::Delivered => ReminderDeliveryState::Delivered,
            Self::RetryWaiting { .. } => ReminderDeliveryState::RetryWaiting,
            Self::GaveUp => ReminderDeliveryState::GaveUp,
        }
    }
}

/// The name of a [`ReminderDelivery`] state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum ReminderDeliveryState {
    Claimed,
    Delivered,
    RetryWaiting,
    GaveUp,
}

impl ClosedSet for ReminderDeliveryState {
    const FIELD: &'static str = "reminder_delivery_state";
}

/// A delivery and the number of claims made for it so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeliveryProgress {
    pub delivery: ReminderDelivery,
    pub attempts: u8,
}

impl DeliveryProgress {
    /// The row a first claim inserts.
    pub const FIRST_CLAIM: Self = Self {
        delivery: ReminderDelivery::Claimed,
        attempts: 1,
    };
}

/// Everything that can happen to a delivery. Time comes in with the event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ReminderDeliveryEvent {
    /// The OS accepted the notification.
    Accepted,
    /// The OS refused the notification at `at`. `stage_closes_at` is the end of the stage's
    /// band: a retry that would land after it is not made.
    Rejected {
        at: Timestamp,
        stage_closes_at: Timestamp,
    },
    /// The submission timed out, or the desktop dropped the claim before it submitted.
    OutcomeUnknown,
    /// A desktop claims the stage again at `at`.
    Reclaimed { at: Timestamp },
}

/// Why [`step`] refused an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReminderDeliveryError {
    #[error("a {from} reminder delivery cannot take this event")]
    NotAllowed { from: ReminderDeliveryState },
    #[error("the reminder delivery retries at {retry_at}, not before")]
    RetryNotDue { retry_at: Timestamp },
}

/// What `event` does to a delivery.
///
/// # Errors
/// [`ReminderDeliveryError`] when the state does not take the event. Nothing changes then.
pub fn step(
    current: &DeliveryProgress,
    event: &ReminderDeliveryEvent,
) -> Result<DeliveryProgress, ReminderDeliveryError> {
    use ReminderDelivery as S;
    use ReminderDeliveryEvent as E;
    let attempts = current.attempts;
    let moved = |delivery: ReminderDelivery| -> Result<DeliveryProgress, ReminderDeliveryError> {
        Ok(DeliveryProgress { delivery, attempts })
    };
    match (current.delivery, *event) {
        (S::Claimed, E::Accepted) => moved(S::Delivered),
        (S::Claimed, E::OutcomeUnknown) => moved(S::GaveUp),
        (
            S::Claimed,
            E::Rejected {
                at,
                stage_closes_at,
            },
        ) => moved(after_rejection(attempts, at, stage_closes_at)),
        (S::RetryWaiting { retry_at }, E::Reclaimed { at }) => {
            if at < retry_at {
                return Err(ReminderDeliveryError::RetryNotDue { retry_at });
            }
            Ok(DeliveryProgress {
                delivery: S::Claimed,
                attempts: attempts.saturating_add(1),
            })
        }
        (S::Claimed, E::Reclaimed { .. })
        | (
            S::RetryWaiting { .. },
            E::Accepted | E::Rejected { .. } | E::OutcomeUnknown,
        )
        | (
            S::Delivered | S::GaveUp,
            E::Accepted | E::Rejected { .. } | E::OutcomeUnknown | E::Reclaimed { .. },
        ) => Err(ReminderDeliveryError::NotAllowed {
            from: current.delivery.kind(),
        }),
    }
}

fn after_rejection(attempts: u8, at: Timestamp, stage_closes_at: Timestamp) -> ReminderDelivery {
    let retry_at = Timestamp::from_millisecond(at.as_millisecond().saturating_add(RETRY_DELAY_MS));
    match retry_at {
        Ok(retry_at) if attempts < MAX_DELIVERY_ATTEMPTS && retry_at < stage_closes_at => {
            ReminderDelivery::RetryWaiting { retry_at }
        }
        Ok(_) | Err(_) => ReminderDelivery::GaveUp,
    }
}
