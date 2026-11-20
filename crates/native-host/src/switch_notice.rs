//! Where the host is in telling one held session the Meet switch.

use crate::message::CallStatusState;

/// Where the host is in telling one session the Meet switch, `Paused` or `Recording`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SwitchNotice {
    /// Sent; the worker has not confirmed it stored the state.
    Sent(CallStatusState),
    /// The worker answered `call_status_applied` with this state.
    Confirmed(CallStatusState),
}

impl SwitchNotice {
    /// The notice after the worker confirmed `state`. A confirmation of an older state than the
    /// one in flight changes nothing.
    pub(crate) fn confirm(self, state: CallStatusState) -> Self {
        match self {
            Self::Sent(sent) if sent == state => Self::Confirmed(state),
            Self::Sent(_) | Self::Confirmed(_) => self,
        }
    }

    pub(crate) const fn state(self) -> CallStatusState {
        match self {
            Self::Sent(state) | Self::Confirmed(state) => state,
        }
    }
}
