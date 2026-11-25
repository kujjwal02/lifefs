//! The app's own server as the menu shows it. While it starts or after it failed to start, a
//! server read fails for that reason, so the menu says that rather than "Server unreachable".

use crate::server_host::{ServerHost, StartRefusal};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnServerShown {
    /// The app talks to a server named in `LIFEFS_SERVER_URL`.
    NotRun,
    Starting,
    Running,
    /// It exited or stopped answering, and starts again soon.
    Restarting,
    Failed(StartRefusal),
    Stopping,
}

impl OwnServerShown {
    #[must_use]
    pub const fn of(state: ServerHost) -> Self {
        match state {
            ServerHost::Due { failed_starts: 0 }
            | ServerHost::Starting {
                failed_starts: 0, ..
            } => Self::Starting,
            ServerHost::Due { .. }
            | ServerHost::Starting { .. }
            | ServerHost::Unresponsive { .. }
            | ServerHost::Restarting { .. } => Self::Restarting,
            ServerHost::Ready { .. } => Self::Running,
            ServerHost::Failed(refusal) => Self::Failed(refusal),
            ServerHost::Stopping | ServerHost::Stopped => Self::Stopping,
        }
    }
}
