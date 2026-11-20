//! The pause of each source whose calls start on this Mac (decision 72). A pause stops lifefs
//! from starting a new call from the source; a call that started before it records to its end.
//! The state lives in the outbox, so the native host judges a Meet call start by the same pause
//! the huddle reader reads here. The server is never told: the Mac owns these pauses.

use std::sync::{Arc, Mutex, PoisonError};

use jiff::Timestamp;
use lifefs_core::{SourceKind, SourcePause};
use lifefs_outbox::{Outbox, PauseChange};

use crate::outbox_drain::on_outbox;

/// A source whose calls start on this Mac, which the user pauses here. The webviews name it by
/// its source kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "kebab-case")]
pub enum DeviceSource {
    Meet,
    SlackHuddle,
}

impl DeviceSource {
    pub const ALL: [Self; 2] = [Self::Meet, Self::SlackHuddle];

    #[must_use]
    pub const fn kind(self) -> SourceKind {
        match self {
            Self::Meet => SourceKind::Meet,
            Self::SlackHuddle => SourceKind::SlackHuddle,
        }
    }

    /// The device source of `source`, or `None` for a source the server owns or none can pause.
    #[must_use]
    pub const fn of(source: SourceKind) -> Option<Self> {
        match source {
            SourceKind::Meet => Some(Self::Meet),
            SourceKind::SlackHuddle => Some(Self::SlackHuddle),
            SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => None,
        }
    }
}

/// What this process knows of the stored pauses.
#[derive(Debug, Clone)]
enum Known {
    /// The outbox could not be read. Every device source counts as paused until a read works,
    /// so a broken file never starts a call the user may have paused (fails closed).
    Unread,
    Read {
        meet: SourcePause,
        slack_huddle: SourcePause,
    },
}

/// The pause or resume the outbox could not store, so nothing changed on this Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PauseWriteFailed;

pub struct DevicePauses {
    known: Mutex<Known>,
    outbox: Arc<Outbox>,
    /// One write at a time, so two clicks cannot both step from the same state.
    writing: tokio::sync::Mutex<()>,
}

impl DevicePauses {
    #[must_use]
    pub fn new(outbox: Arc<Outbox>) -> Self {
        let known = read_known(&outbox);
        Self {
            known: Mutex::new(known),
            outbox,
            writing: tokio::sync::Mutex::new(()),
        }
    }

    /// The pause that judges a new call from `source`. An unread outbox reads as paused since
    /// the start of time, so every new call is declined until a read works.
    #[must_use]
    pub fn pause_of(&self, source: DeviceSource) -> SourcePause {
        match (&*self.lock(), source) {
            (Known::Unread, DeviceSource::Meet | DeviceSource::SlackHuddle) => {
                SourcePause::Paused {
                    since: Timestamp::MIN,
                    earlier: Vec::new(),
                }
            }
            (Known::Read { meet, .. }, DeviceSource::Meet) => meet.clone(),
            (Known::Read { slack_huddle, .. }, DeviceSource::SlackHuddle) => slack_huddle.clone(),
        }
    }

    /// The pause of `source` for a call start being judged now. An unread outbox is read again
    /// first, blocking, so a passing read fault does not decline a call for its whole life. For
    /// threads that may block, such as the huddle reader's.
    #[must_use]
    pub fn pause_of_now(&self, source: DeviceSource) -> SourcePause {
        let is_unread = matches!(*self.lock(), Known::Unread);
        // The first failed read logged; a read on each reader poll would repeat it.
        if is_unread && let Some(known) = read_quietly(&self.outbox) {
            // A reload after a pause or resume may have landed meanwhile; it is newer.
            let mut held = self.lock();
            if matches!(*held, Known::Unread) {
                *held = known;
            }
        }
        self.pause_of(source)
    }

    #[must_use]
    pub fn is_paused(&self, source: DeviceSource) -> bool {
        self.pause_of(source).is_paused()
    }

    /// Whether every device source is paused.
    #[must_use]
    pub fn is_all_paused(&self) -> bool {
        DeviceSource::ALL
            .into_iter()
            .all(|source| self.is_paused(source))
    }

    /// Pauses (`is_paused`) or resumes each of `sources` that is not already so.
    ///
    /// # Errors
    ///
    /// `PauseWriteFailed` when the outbox did not store a change. The changes before it stay.
    pub async fn set(
        &self,
        sources: &[DeviceSource],
        is_paused: bool,
    ) -> Result<(), PauseWriteFailed> {
        let _writing = self.writing.lock().await;
        // A step judges the stored state, so an unread one is read first.
        self.reread_if_unread().await;
        // The outbox stamps the time under its write lock, so the span starts when it becomes
        // visible to the native host, not before a wait for the lock.
        let change = if is_paused {
            PauseChange::Pause
        } else {
            PauseChange::Resume
        };
        let mut outcome = Ok(());
        for source in sources.iter().copied() {
            if self.is_paused(source) == is_paused {
                continue;
            }
            let kind = source.kind();
            let stepped = on_outbox(&self.outbox, move |outbox| {
                outbox.step_source_pause(kind, change)
            })
            .await;
            if stepped.is_none() {
                crate::log::error(
                    "outbox.pause_write_failed",
                    "could not store a pause or resume of new calls",
                );
                outcome = Err(PauseWriteFailed);
                break;
            }
            log_step(kind, change);
        }
        self.reload().await;
        outcome
    }

    /// Reads the outbox again when the last read failed, so a fixed file clears the
    /// fail-closed state without a restart.
    pub async fn reread_if_unread(&self) {
        let is_unread = match &*self.lock() {
            Known::Unread => true,
            Known::Read { .. } => false,
        };
        if is_unread {
            self.reload().await;
        }
    }

    async fn reload(&self) {
        let outbox = Arc::clone(&self.outbox);
        let known = tokio::task::spawn_blocking(move || read_known(&outbox))
            .await
            .unwrap_or(Known::Unread);
        *self.lock() = known;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn read_known(outbox: &Outbox) -> Known {
    read_quietly(outbox).unwrap_or_else(|| {
        crate::log::error(
            "outbox.pause_read_failed",
            "could not read the paused sources from the outbox; new calls are not recorded",
        );
        Known::Unread
    })
}

/// The stored pauses, or `None` when the outbox cannot be read. The caller logs.
fn read_quietly(outbox: &Outbox) -> Option<Known> {
    let meet = outbox.source_pause(SourceKind::Meet).ok()?;
    let slack_huddle = outbox.source_pause(SourceKind::SlackHuddle).ok()?;
    Some(Known::Read { meet, slack_huddle })
}

fn log_step(source: SourceKind, change: PauseChange) {
    match change {
        PauseChange::Pause => log_paused(source),
        PauseChange::Resume => log_resumed(source),
    }
}

fn log_paused(source: SourceKind) {
    tracing::info!(
        source.kind = source.to_string(),
        "the user paused new calls from a source"
    );
}

fn log_resumed(source: SourceKind) {
    tracing::info!(
        source.kind = source.to_string(),
        "the user resumed new calls from a source"
    );
}
