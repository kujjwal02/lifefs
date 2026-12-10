//! The call routes: the live and recent calls, a call's transitions, the Stops, and whether a
//! capture's call has captions. Their own table keeps [`super::ApiRoute`]'s matches short.

use lifefs_core::TokenScope;

use super::{DEVICE_OR_READER, EVERY_READER};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CallRoute {
    Live,
    Recent,
    Transitions,
    /// Whether the call of a capture has captions, for the Mac's transcribe step (decision 151).
    Captions,
    Stop,
    /// The Mac menu's Stop of a capture session the server may not have listed (decision 118).
    StopSession,
}

impl CallRoute {
    pub(super) const fn method(self) -> &'static str {
        match self {
            Self::Live | Self::Recent | Self::Transitions | Self::Captions => "GET",
            Self::Stop | Self::StopSession => "POST",
        }
    }

    pub(super) const fn template(self) -> &'static str {
        match self {
            Self::Live => "/calls/live",
            Self::Recent => "/calls/recent",
            Self::Transitions => "/calls/{call_id}/transitions",
            Self::Captions => "/calls/captions",
            Self::Stop => "/calls/{call_id}/stop",
            Self::StopSession => "/sessions/{source}/{session_id}/stop",
        }
    }

    pub(super) const fn accepts(self) -> &'static [TokenScope] {
        match self {
            // Today in the main window lists the live calls.
            Self::Live => EVERY_READER,
            Self::Recent | Self::Transitions => DEVICE_OR_READER,
            // A Stop ends what the Mac records, and the caption answer decides what the Mac's
            // job host sends: the owner's device and admin.
            Self::Stop | Self::StopSession | Self::Captions => &[TokenScope::Device],
        }
    }
}
