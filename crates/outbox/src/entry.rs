//! The lifecycle of one outbox row. `step` is pure: the store reads the row, steps it and writes
//! the result.

/// Why the server refused a row for good: the same bytes get the same answer every time. The row
/// stays in the outbox, out of its session's order, until the user sends it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RowFault {
    /// The key or body is invalid.
    Invalid,
    /// Other bytes are stored under the key.
    Conflict,
    /// The body is over the server's limit.
    TooLarge,
}

impl RowFault {
    /// The name stored in the `reject_reason` column.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Invalid => "invalid",
            Self::Conflict => "conflict",
            Self::TooLarge => "too_large",
        }
    }

    /// # Errors
    ///
    /// Names the valid faults when `text` is none of them.
    pub fn parse(text: &str) -> Result<Self, String> {
        [Self::Invalid, Self::Conflict, Self::TooLarge]
            .into_iter()
            .find(|fault| fault.name() == text)
            .ok_or_else(|| {
                format!("{text:?} is not a row fault; valid options: invalid, conflict, too_large")
            })
    }
}

/// One row's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutboxEntry {
    /// Committed and waiting for the drainer.
    Pending,
    /// A drainer holds it and is uploading.
    Sending,
    /// The server stored it.
    Sent,
    /// The server refused it and will refuse it again.
    Rejected { fault: RowFault },
}

/// What happens to a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutboxEvent {
    /// The drainer took the row.
    Claimed,
    /// The server stored the upload.
    Delivered,
    /// The server refused the upload for good.
    Refused { fault: RowFault },
    /// The upload did not finish, so the drainer gives the row back: at once when the server was
    /// down, later when only this row failed.
    TransportFailed,
    /// The app started and no drainer holds the row any more.
    Restarted,
    /// The user asked to send a refused row again, for example after a server fix.
    Requeued,
}

/// An event that the row's state does not accept.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("outbox event {event} is not valid for a {state} row")]
pub struct InvalidTransition {
    pub state: &'static str,
    pub event: &'static str,
}

impl OutboxEntry {
    /// The state's name as stored in the `state` column.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Sending => "sending",
            Self::Sent => "sent",
            Self::Rejected { .. } => "rejected",
        }
    }

    /// The next state, or the pair that has no transition.
    ///
    /// # Errors
    ///
    /// Returns `InvalidTransition` for an event the state does not accept.
    pub fn step(self, event: OutboxEvent) -> Result<Self, InvalidTransition> {
        let invalid = |state: &Self, event: &OutboxEvent| InvalidTransition {
            state: state.name(),
            event: event.name(),
        };
        match (&self, event) {
            (Self::Pending, OutboxEvent::Claimed) => Ok(Self::Sending),
            (Self::Sending, OutboxEvent::Delivered) => Ok(Self::Sent),
            (Self::Sending, OutboxEvent::Refused { fault }) => Ok(Self::Rejected { fault }),
            (Self::Sending, OutboxEvent::TransportFailed | OutboxEvent::Restarted)
            | (Self::Rejected { .. }, OutboxEvent::Requeued) => Ok(Self::Pending),
            (
                Self::Pending,
                event @ (OutboxEvent::Delivered
                | OutboxEvent::Refused { .. }
                | OutboxEvent::TransportFailed
                | OutboxEvent::Restarted
                | OutboxEvent::Requeued),
            )
            | (Self::Sending, event @ (OutboxEvent::Claimed | OutboxEvent::Requeued))
            | (
                Self::Sent,
                event @ (OutboxEvent::Claimed
                | OutboxEvent::Delivered
                | OutboxEvent::Refused { .. }
                | OutboxEvent::TransportFailed
                | OutboxEvent::Restarted
                | OutboxEvent::Requeued),
            )
            | (
                Self::Rejected { .. },
                event @ (OutboxEvent::Claimed
                | OutboxEvent::Delivered
                | OutboxEvent::Refused { .. }
                | OutboxEvent::TransportFailed
                | OutboxEvent::Restarted),
            ) => Err(invalid(&self, &event)),
        }
    }
}

impl OutboxEvent {
    const fn name(&self) -> &'static str {
        match self {
            Self::Claimed => "claimed",
            Self::Delivered => "delivered",
            Self::Refused { .. } => "refused",
            Self::TransportFailed => "transport_failed",
            Self::Restarted => "restarted",
            Self::Requeued => "requeued",
        }
    }
}
