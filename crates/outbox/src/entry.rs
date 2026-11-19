//! The lifecycle of one outbox row. `step` is pure: the store reads the row, steps it and writes
//! the result.

/// Why the server refused an upload for good. Free text from the server, never row content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectReason(pub String);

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
    Rejected { reason: RejectReason },
}

/// What happens to a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutboxEvent {
    /// The drainer took the row.
    Claimed,
    /// The server stored the upload.
    Delivered,
    /// The server refused the upload for good.
    Refused { reason: RejectReason },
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
            (Self::Sending, OutboxEvent::Refused { reason }) => Ok(Self::Rejected { reason }),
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
