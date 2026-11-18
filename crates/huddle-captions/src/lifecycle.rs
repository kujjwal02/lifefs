//! Where a huddle stands as the watcher polls Slack's windows. The watcher reads the windows and
//! the sidebar, turns that into a `DiscoveryEvent` and takes the next phase from `step`.

/// A huddle window that is not found this many polls in a row counts as closed or gone.
const MISSED_POLLS_TO_DECIDE: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HuddlePhase {
    /// The huddle window is on screen and readable.
    WindowShown,
    /// The window was not found. One failed read of Slack's window list or a busy Slack must not
    /// end a huddle, so the huddle waits for `MISSED_POLLS_TO_DECIDE` misses.
    WindowMissed {
        polls: u32,
    },
    /// The user closed the window and Slack still offers "Leave huddle". The huddle goes on.
    WindowClosed,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiscoveryEvent {
    WindowSeen,
    /// The window was not found. `is_still_in_huddle` is only read when the phase asks for it
    /// through `HuddlePhase::needs_sidebar_check`.
    WindowNotFound {
        is_still_in_huddle: bool,
    },
}

impl HuddlePhase {
    /// Whether the next miss needs the sidebar read, which costs one more walk of Slack's windows.
    pub(crate) fn needs_sidebar_check(self) -> bool {
        match self {
            HuddlePhase::WindowShown | HuddlePhase::Ended => false,
            HuddlePhase::WindowMissed { polls } => polls + 1 >= MISSED_POLLS_TO_DECIDE,
            HuddlePhase::WindowClosed => true,
        }
    }

    /// Whether the window was lost at some point since it was last seen, so the huddle's last
    /// sighting is older than now.
    pub(crate) fn has_lost_window(self) -> bool {
        match self {
            HuddlePhase::WindowShown => false,
            HuddlePhase::WindowMissed { .. } | HuddlePhase::WindowClosed | HuddlePhase::Ended => {
                true
            }
        }
    }
}

pub(crate) fn step(phase: HuddlePhase, event: DiscoveryEvent) -> HuddlePhase {
    match (phase, event) {
        (
            HuddlePhase::Ended,
            DiscoveryEvent::WindowSeen | DiscoveryEvent::WindowNotFound { .. },
        ) => HuddlePhase::Ended,
        (
            HuddlePhase::WindowShown | HuddlePhase::WindowMissed { .. } | HuddlePhase::WindowClosed,
            DiscoveryEvent::WindowSeen,
        ) => HuddlePhase::WindowShown,
        (HuddlePhase::WindowShown, DiscoveryEvent::WindowNotFound { .. }) => {
            HuddlePhase::WindowMissed { polls: 1 }
        }
        (
            HuddlePhase::WindowMissed { polls },
            DiscoveryEvent::WindowNotFound { is_still_in_huddle },
        ) => {
            if polls + 1 < MISSED_POLLS_TO_DECIDE {
                HuddlePhase::WindowMissed { polls: polls + 1 }
            } else if is_still_in_huddle {
                HuddlePhase::WindowClosed
            } else {
                HuddlePhase::Ended
            }
        }
        (HuddlePhase::WindowClosed, DiscoveryEvent::WindowNotFound { is_still_in_huddle }) => {
            if is_still_in_huddle {
                HuddlePhase::WindowClosed
            } else {
                HuddlePhase::Ended
            }
        }
    }
}
