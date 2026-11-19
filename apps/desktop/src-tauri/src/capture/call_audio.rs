//! The audio of one call as the app drives it. The call sources say what they wish; `step`
//! turns a wish into at most one order for the capture supervisor.

/// What a call's source wants for the call's audio now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureWish {
    /// The call is live and nothing pauses it.
    Record,
    /// The call is live, and the user stopped it or paused its source. No sample may be written.
    Hold,
    /// The call ended, or the source no longer reports it.
    Ended,
}

/// Where the app has driven one call's audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallAudio {
    /// The supervisor holds nothing for the call.
    Absent,
    Recording,
    /// Paused: the helper is stopped and the next `Record` wish starts a new segment.
    Held,
    /// The supervisor refused a start or a resume, or gave up after its restarts. The call's
    /// audio stays off until the call ends.
    Refused,
}

/// What the app asks of the supervisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureOrder {
    Start,
    Pause,
    Resume,
    Stop,
}

impl CallAudio {
    /// The next state and the order that reaches it. A call that starts held gets no capture
    /// until it is first allowed to record.
    #[must_use]
    pub const fn step(self, wish: CaptureWish) -> (Self, Option<CaptureOrder>) {
        match (self, wish) {
            (Self::Absent, CaptureWish::Record) => (Self::Recording, Some(CaptureOrder::Start)),
            (Self::Recording, CaptureWish::Hold) => (Self::Held, Some(CaptureOrder::Pause)),
            (Self::Held, CaptureWish::Record) => (Self::Recording, Some(CaptureOrder::Resume)),
            (Self::Recording | Self::Held, CaptureWish::Ended) => {
                (Self::Absent, Some(CaptureOrder::Stop))
            }
            (Self::Refused, CaptureWish::Ended) => (Self::Absent, None),
            (Self::Absent, CaptureWish::Hold | CaptureWish::Ended)
            | (Self::Recording, CaptureWish::Record)
            | (Self::Held, CaptureWish::Hold)
            | (Self::Refused, CaptureWish::Record | CaptureWish::Hold) => (self, None),
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::Recording => "recording",
            Self::Held => "held",
            Self::Refused => "refused",
        }
    }
}
