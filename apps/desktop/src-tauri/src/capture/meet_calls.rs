//! The Meet calls that are live now, read from the lines the native host writes to the outbox.
//! The host is another process, so the outbox is where the app learns that a Meet call started,
//! that the user stopped or resumed it in the popup, and that it ended.

use std::collections::BTreeMap;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{CallKey, SourceKind};
use lifefs_outbox::{Outbox, OutboxError, OutboxId, TailFrom, TailRow};
use lifefs_source_meet::{CallEvent, read_lines};

use super::call_audio::CaptureWish;
use crate::source_switches::SourceSwitches;

/// The tab sends a heartbeat every 60 s. Three missed ones mean the tab died with no end line.
const SILENT_SESSION_AFTER: Duration = Duration::from_secs(180);
/// How far back the first read goes, so a call that was live before an app restart is found.
const FIRST_READ_REACH: Duration = Duration::from_secs(4 * 60 * 60);
const ROWS_PER_READ: usize = 500;

/// Whether the tab records, as its own Stop and Resume lines say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabRecording {
    Recording,
    StoppedByUser,
}

#[derive(Debug, Clone)]
struct MeetSession {
    call_key: CallKey,
    tab: TabRecording,
    started_row: OutboxId,
    last_line_at: Timestamp,
}

/// Where the next outbox read starts.
#[derive(Debug, Clone, Copy)]
enum ReadFrom {
    FirstRead,
    After(OutboxId),
}

pub struct MeetCalls {
    read_from: ReadFrom,
    /// By the tab's session id, which is the outbox stream key.
    sessions: BTreeMap<String, MeetSession>,
}

impl MeetCalls {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            read_from: ReadFrom::FirstRead,
            sessions: BTreeMap::new(),
        }
    }

    /// Reads the new Meet lines and returns one wish per live Meet call. Two sessions of one
    /// meeting (a rejoin) share a call key; the session that started last decides.
    ///
    /// # Errors
    ///
    /// Returns the outbox's error. The caller then holds every Meet call.
    pub fn wishes(
        &mut self,
        outbox: &Outbox,
        switches: &SourceSwitches,
        now: Timestamp,
    ) -> Result<BTreeMap<CallKey, CaptureWish>, OutboxError> {
        loop {
            let from = match self.read_from {
                ReadFrom::FirstRead => TailFrom::EnqueuedSince(now - FIRST_READ_REACH),
                ReadFrom::After(id) => TailFrom::After(id),
            };
            let rows = outbox.tail(SourceKind::Meet, from, ROWS_PER_READ)?;
            let is_last_read = rows.len() < ROWS_PER_READ;
            for row in rows {
                self.read_from = ReadFrom::After(row.id);
                self.take(row);
            }
            if is_last_read {
                break;
            }
        }
        self.sessions.retain(|_, session| {
            now.duration_since(session.last_line_at).unsigned_abs() < SILENT_SESSION_AFTER
        });
        let is_meet_paused = switches.is_paused(SourceKind::Meet);
        let mut newest: BTreeMap<CallKey, (OutboxId, CaptureWish)> = BTreeMap::new();
        for (session_id, session) in &mut self.sessions {
            match outbox.stop_requested_at(session_id) {
                // The tray's Stop. The host forgets the request once the tab confirms it, and
                // the tab's own stop line can land after that, so the stop is kept here until
                // the tab says it resumed.
                Ok(Some(_)) => session.tab = TabRecording::StoppedByUser,
                Ok(None) => {}
                // An unreadable stop request holds the call for this pass: the safe side.
                Err(_) => {
                    newest.insert(
                        session.call_key.clone(),
                        (session.started_row, CaptureWish::Hold),
                    );
                    continue;
                }
            }
            let wish = match session.tab {
                TabRecording::Recording if !is_meet_paused => CaptureWish::Record,
                TabRecording::Recording | TabRecording::StoppedByUser => CaptureWish::Hold,
            };
            match newest.get(&session.call_key) {
                Some((started_row, _)) if *started_row > session.started_row => {}
                Some(_) | None => {
                    newest.insert(session.call_key.clone(), (session.started_row, wish));
                }
            }
        }
        Ok(newest
            .into_iter()
            .map(|(call_key, (_, wish))| (call_key, wish))
            .collect())
    }

    fn take(&mut self, row: TailRow) {
        // A line this build cannot read moves no call here; the server classifies it.
        let Ok(lines) = read_lines(&[row.body.as_bytes()]) else {
            return;
        };
        let Some(line) = lines.into_iter().next() else {
            return;
        };
        match line.event {
            CallEvent::CallStarted { meeting_code, .. } => match CallKey::parse(&meeting_code) {
                Ok(call_key) => {
                    self.sessions.insert(
                        row.stream_key,
                        MeetSession {
                            call_key,
                            tab: TabRecording::Recording,
                            started_row: row.id,
                            last_line_at: line.received_at,
                        },
                    );
                }
                Err(_) => crate::log::warn(
                    "capture.call_key_invalid",
                    "a Meet call's code is not a call key, so its audio is not recorded",
                ),
            },
            CallEvent::CallEnded { .. } => {
                self.sessions.remove(&row.stream_key);
            }
            CallEvent::RecordingStopped { .. } => {
                self.heard(
                    &row.stream_key,
                    line.received_at,
                    Some(TabRecording::StoppedByUser),
                );
            }
            CallEvent::RecordingResumed { .. } => {
                self.heard(
                    &row.stream_key,
                    line.received_at,
                    Some(TabRecording::Recording),
                );
            }
            CallEvent::Titled { .. }
            | CallEvent::Caption { .. }
            | CallEvent::Chat { .. }
            | CallEvent::Roster { .. }
            | CallEvent::Health { .. }
            | CallEvent::Heartbeat { .. }
            | CallEvent::Unknown => self.heard(&row.stream_key, line.received_at, None),
        }
    }

    fn heard(&mut self, session_id: &str, at: Timestamp, tab: Option<TabRecording>) {
        if let Some(session) = self.sessions.get_mut(session_id) {
            session.last_line_at = at;
            if let Some(tab) = tab {
                session.tab = tab;
            }
        }
    }
}
