//! How the sessions of one Meet call key decide its audio, when a second tab or a rejoin shares
//! the key.

use super::call_audio::CaptureWish;

/// What the kept sessions of one call key say, folded one session at a time. A live session
/// outvotes a silent one, and among live sessions a hold outvotes a record, so a second tab or a
/// rejoin never resumes audio while another tab of the call is stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CallVote {
    /// Only silent held sessions are kept.
    SilentHold,
    LiveRecord,
    LiveHold,
}

impl CallVote {
    pub(super) const fn first(wish: CaptureWish, is_live: bool) -> Self {
        match (wish, is_live) {
            (CaptureWish::Record, true) => Self::LiveRecord,
            (CaptureWish::Hold | CaptureWish::Ended, true) => Self::LiveHold,
            (CaptureWish::Record | CaptureWish::Hold | CaptureWish::Ended, false) => {
                Self::SilentHold
            }
        }
    }

    pub(super) const fn with(self, wish: CaptureWish, is_live: bool) -> Self {
        match (self, Self::first(wish, is_live)) {
            (Self::LiveHold, _) | (_, Self::LiveHold) => Self::LiveHold,
            (Self::LiveRecord, _) | (_, Self::LiveRecord) => Self::LiveRecord,
            (Self::SilentHold, Self::SilentHold) => Self::SilentHold,
        }
    }

    pub(super) const fn wish(self) -> CaptureWish {
        match self {
            Self::LiveRecord => CaptureWish::Record,
            Self::LiveHold | Self::SilentHold => CaptureWish::Hold,
        }
    }
}
