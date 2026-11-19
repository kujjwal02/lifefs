//! Which sources the user paused (decision 54). The Mac owns a pause made on the Mac: `pause`
//! writes the outbox's switch log first, so the native host and the huddle reader stop at once,
//! with or without the server, and tells the server after. The server owns a resume: `resume`
//! asks the server first and resumes here only when it agreed, so an outage keeps capture paused.
//! A poll every 10 s tells the server the pauses it still lacks and adopts a switch made elsewhere.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{SourceKind, VariantArray as _};
use lifefs_outbox::{Outbox, ServerSync, SwitchLog, SwitchedTo};
use serde::Deserialize;

use crate::outbox_drain::on_outbox;
use crate::server::{ServerClient, ServerError, SourceSwitchOutcome};

const POLL: Duration = Duration::from_secs(10);

/// What this process knows of the switch log.
enum LocalLog {
    /// The outbox could not be read. Every source counts as paused until a read succeeds, so a
    /// broken file never lets the huddle reader send content (fails closed).
    Unread,
    Read(SwitchLog),
}

/// How a pause or resume went, for the tray and the settings pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchReport {
    /// Applied here and on the server.
    Done,
    /// Paused here; the server is told when it can be reached.
    PausedServerOwed,
    /// The server did not agree, so nothing resumed.
    ResumeRefused,
    /// The outbox write failed, so nothing paused here.
    LocalWriteFailed,
}

pub struct SourceSwitches {
    log: Mutex<LocalLog>,
    outbox: Arc<Outbox>,
    /// One server exchange (telling owed pauses, a resume, a poll) at a time. Interleaved, a
    /// poll could tell the server an owed pause after a resume it did not see, and the server
    /// would stay paused while this Mac records.
    switching: tokio::sync::Mutex<()>,
    /// One local decide-and-write at a time, held only around outbox I/O, so a pause never waits
    /// for the server and a poll cannot write a resume over a pause made after it decided.
    writing: tokio::sync::Mutex<()>,
}

impl SourceSwitches {
    #[must_use]
    pub fn new(outbox: Arc<Outbox>) -> Self {
        let log = outbox.switch_log().ok().map_or_else(
            || {
                log_unread();
                LocalLog::Unread
            },
            LocalLog::Read,
        );
        Self {
            log: Mutex::new(log),
            outbox,
            switching: tokio::sync::Mutex::new(()),
            writing: tokio::sync::Mutex::new(()),
        }
    }

    /// Whether `source` is paused now.
    #[must_use]
    pub fn is_paused(&self, source: SourceKind) -> bool {
        match &*self.lock() {
            LocalLog::Unread => true,
            LocalLog::Read(log) => log.is_paused(source),
        }
    }

    /// Whether `source` was paused when a line was captured at `at`.
    #[must_use]
    pub fn was_paused_at(&self, source: SourceKind, at: Timestamp) -> bool {
        match &*self.lock() {
            LocalLog::Unread => true,
            LocalLog::Read(log) => log.is_paused_at(source, at),
        }
    }

    /// Whether every source the user can switch is paused here.
    #[must_use]
    pub fn is_all_paused(&self) -> bool {
        switchable().all(|source| self.is_paused(source))
    }

    /// Whether a pause made here has not reached the server yet.
    #[must_use]
    pub fn is_server_owed(&self) -> bool {
        match &*self.lock() {
            LocalLog::Unread => false,
            LocalLog::Read(log) => log.owed().next().is_some(),
        }
    }

    /// Pauses `sources` here at once, then tells the server.
    pub async fn pause(&self, sources: &[SourceKind], server: &ServerClient) -> SwitchReport {
        let writing = self.writing.lock().await;
        let at = Timestamp::now();
        for source in sources.iter().copied() {
            if self.is_paused(source) {
                continue;
            }
            let wrote = on_outbox(&self.outbox, move |outbox| {
                outbox.record_switch(source, SwitchedTo::Paused, at, ServerSync::Owed)
            })
            .await;
            if wrote.is_none() {
                crate::log::error(
                    "outbox.paused_write_failed",
                    "could not write a pause for the native host",
                );
                self.reload().await;
                return SwitchReport::LocalWriteFailed;
            }
            log_switch(source, SwitchedTo::Paused);
        }
        self.reload().await;
        drop(writing);
        let _switching = self.switching.lock().await;
        self.tell_owed(server).await
    }

    /// Resumes `sources` on the server, then here. A source the server did not resume stays
    /// paused here.
    pub async fn resume(&self, sources: &[SourceKind], server: &ServerClient) -> SwitchReport {
        let _switching = self.switching.lock().await;
        let mut report = SwitchReport::Done;
        for source in sources.iter().copied() {
            if !self.is_paused(source) {
                continue;
            }
            if let Err(error) = server.set_source_paused(source, false, None).await {
                crate::log::warn(error.kind(), "could not resume a source on the server");
                report = SwitchReport::ResumeRefused;
                continue;
            }
            let _writing = self.writing.lock().await;
            if !self
                .write_told(source, SwitchedTo::Recording, Timestamp::now())
                .await
            {
                report = SwitchReport::LocalWriteFailed;
            }
        }
        self.reload().await;
        report
    }

    /// Tells the server every pause it lacks, then adopts a switch made elsewhere.
    pub async fn refresh(&self, server: &ServerClient) {
        let _switching = self.switching.lock().await;
        self.reload().await;
        if self.tell_owed(server).await != SwitchReport::Done {
            return;
        }
        let rows = match source_connections(server).await {
            Ok(rows) => rows,
            Err(error) => {
                crate::log::debug(error.kind(), "could not read which sources are paused");
                return;
            }
        };
        for source in switchable() {
            let _writing = self.writing.lock().await;
            self.reload().await;
            if let Some((switched_to, at)) = self.adopted(source, server_switch(&rows, source)) {
                self.write_told(source, switched_to, at).await;
            }
        }
        self.reload().await;
    }

    /// Refreshes until the app quits.
    pub async fn follow(&self, server: impl Fn() -> ServerClient) {
        loop {
            self.refresh(&server()).await;
            tokio::time::sleep(POLL).await;
        }
    }

    /// The switch to copy from the server, if the server's state is newer than this Mac's. A
    /// reply that predates the newest switch here (a GET answered before a pause's POST) or a
    /// switch the server still owes is never adopted, so a poll cannot undo a pause. A pause
    /// made elsewhere counts from its start, so lines captured since are refused; a resume
    /// counts from now, so no line from before it is let through.
    fn adopted(&self, source: SourceKind, server: ServerSwitch) -> Option<(SwitchedTo, Timestamp)> {
        let log = match &*self.lock() {
            LocalLog::Unread => return None,
            LocalLog::Read(log) => log.clone(),
        };
        let latest = log.latest(source);
        if latest.is_some_and(|switch| switch.server_sync == ServerSync::Owed) {
            return None;
        }
        let is_newer = |since: Timestamp| latest.is_none_or(|switch| since > switch.at);
        match server {
            ServerSwitch::Paused { since } if !log.is_paused(source) && is_newer(since) => {
                Some((SwitchedTo::Paused, since))
            }
            ServerSwitch::Running { since } if log.is_paused(source) && is_newer(since) => {
                Some((SwitchedTo::Recording, Timestamp::now()))
            }
            ServerSwitch::Paused { .. } | ServerSwitch::Running { .. } | ServerSwitch::Unlisted => {
                None
            }
        }
    }

    async fn tell_owed(&self, server: &ServerClient) -> SwitchReport {
        let owed: Vec<_> = match &*self.lock() {
            LocalLog::Unread => return SwitchReport::LocalWriteFailed,
            LocalLog::Read(log) => log.owed().copied().collect(),
        };
        let mut report = SwitchReport::Done;
        for switch in owed {
            let is_paused = match switch.switched_to {
                SwitchedTo::Paused => true,
                SwitchedTo::Recording => false,
            };
            match server
                .set_source_paused(switch.source, is_paused, Some(switch.at))
                .await
            {
                // A source the server has no connection for has nothing there to pause.
                Ok(SourceSwitchOutcome::Switched | SourceSwitchOutcome::NoConnection) => {
                    on_outbox(&self.outbox, move |outbox| {
                        outbox.mark_switch_told(switch.id)
                    })
                    .await;
                }
                Err(error) => {
                    crate::log::debug(error.kind(), "could not tell the server of a pause");
                    report = SwitchReport::PausedServerOwed;
                }
            }
        }
        self.reload().await;
        report
    }

    async fn write_told(&self, source: SourceKind, switched_to: SwitchedTo, at: Timestamp) -> bool {
        let wrote = on_outbox(&self.outbox, move |outbox| {
            outbox.record_switch(source, switched_to, at, ServerSync::Told)
        })
        .await
        .is_some();
        if wrote {
            log_switch(source, switched_to);
        } else {
            crate::log::error(
                "outbox.paused_write_failed",
                "could not write a switch for the native host",
            );
        }
        wrote
    }

    /// Memory follows the file only after a commit, so the huddle reader and the native host
    /// never disagree for longer than one write.
    async fn reload(&self) {
        let read = on_outbox(&self.outbox, Outbox::switch_log).await;
        let next = read.map_or_else(
            || {
                log_unread();
                LocalLog::Unread
            },
            LocalLog::Read,
        );
        *self.lock() = next;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, LocalLog> {
        self.log.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Every source the user can pause. The mc import is a one-off load, not a running source. Call
/// audio has no switch of its own: capture follows the pause of the source that opened the call.
pub fn switchable() -> impl Iterator<Item = SourceKind> {
    SourceKind::VARIANTS
        .iter()
        .copied()
        .filter(|source| match source {
            SourceKind::Meet | SourceKind::SlackHuddle | SourceKind::GoogleCalendar => true,
            SourceKind::McLegacy | SourceKind::CallAudio => false,
        })
}

fn log_unread() {
    crate::log::error(
        "outbox.paused_read_failed",
        "could not read the paused sources from the outbox; every source stays paused",
    );
}

fn log_switch(source: SourceKind, switched_to: SwitchedTo) {
    match switched_to {
        SwitchedTo::Paused => log_paused(source),
        SwitchedTo::Recording => log_resumed(source),
    }
}

fn log_paused(source: SourceKind) {
    tracing::info!(source.kind = source.to_string(), "the user paused a source");
}

fn log_resumed(source: SourceKind) {
    tracing::info!(
        source.kind = source.to_string(),
        "the user resumed a source"
    );
}

/// A source's switch as the server reports it, with when its state began.
#[derive(Clone, Copy)]
enum ServerSwitch {
    /// A connection of the source is paused.
    Paused { since: Timestamp },
    /// No connection is paused; `since` is the newest state change among them.
    Running { since: Timestamp },
    /// The server lists no connection, so it says nothing about the switch.
    Unlisted,
}

fn server_switch(rows: &[ConnectionRow], source: SourceKind) -> ServerSwitch {
    let mut found = ServerSwitch::Unlisted;
    for row in rows.iter().filter(|row| row.source == source) {
        let since = row.status.since();
        found = match (found, row.status) {
            (ServerSwitch::Paused { since: known }, ConnectionState::Paused { .. }) => {
                ServerSwitch::Paused {
                    since: known.max(since),
                }
            }
            (ServerSwitch::Paused { since }, _) | (_, ConnectionState::Paused { since }) => {
                ServerSwitch::Paused { since }
            }
            (ServerSwitch::Running { since: known }, _) => ServerSwitch::Running {
                since: known.max(since),
            },
            (ServerSwitch::Unlisted, _) => ServerSwitch::Running { since },
        };
    }
    found
}

/// One row of `GET /sources`. Only the state's name and its start are read.
#[derive(Deserialize)]
struct ConnectionRow {
    source: SourceKind,
    status: ConnectionState,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum ConnectionState {
    NeedsAuth { since: Timestamp },
    Healthy { since: Timestamp },
    Degraded { since: Timestamp },
    Paused { since: Timestamp },
}

impl ConnectionState {
    const fn since(self) -> Timestamp {
        match self {
            Self::NeedsAuth { since }
            | Self::Healthy { since }
            | Self::Degraded { since }
            | Self::Paused { since } => since,
        }
    }
}

async fn source_connections(server: &ServerClient) -> Result<Vec<ConnectionRow>, ServerError> {
    let response = ServerClient::send(server.request(reqwest::Method::GET, "/sources")?).await?;
    response.json().await.map_err(ServerError::Reply)
}
