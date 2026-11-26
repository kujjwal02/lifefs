//! The capture sessions on this Mac, for the menu: a Stop row for each one the server has not
//! listed (decision 118), and a Resume row while a stopped one lasts. They are read from the Mac
//! alone, so a call that started while the server was down still gets its Stop: the huddle the
//! reader records, and each Meet session whose lines the native host wrote to the outbox.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::SourceKind;
use lifefs_outbox::{Outbox, OutboxError, OutboxId, TailFrom, TailRow};
use lifefs_source_meet::{CallEvent, read_lines};
use tauri::{AppHandle, Manager as _};

use crate::huddle::HuddleControl;
use crate::outbox_drain::on_outbox;
use crate::tray::{self, Rebuild};
use crate::uploads::SharedOutbox;

/// A new call gets its Stop row this soon, also with the server down.
const READ_EVERY: Duration = Duration::from_secs(2);
/// The tab sends a heartbeat every 60 s, a stopped tab too. Three missed ones mean the tab died
/// with no end line, the capture driver's rule.
const SILENT_SESSION_AFTER: Duration = Duration::from_secs(180);
const ROWS_PER_READ: usize = 500;

/// One capture session on this Mac.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct MacSession {
    pub source: SourceKind,
    /// The session's id on the server: the Meet tab's session id, or the huddle id.
    pub session_id: String,
    /// The Meet title, or the meeting code when the tab read none. `None` for a huddle: the
    /// reader keeps no channel name.
    pub title: Option<String>,
}

/// Reads the sessions every `READ_EVERY` and shows them in the menu, until the app quits. Call
/// after the outbox and the huddle reader are managed.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut meet = Some(MeetSessions::new());
        loop {
            let mut sessions = Vec::new();
            if let Some(huddle_id) = app
                .try_state::<Arc<HuddleControl>>()
                .and_then(|control| control.recorded_huddle())
            {
                sessions.push(MacSession {
                    source: SourceKind::SlackHuddle,
                    session_id: huddle_id.as_str().to_owned(),
                    title: None,
                });
            }
            if let (Some(shared), Some(reader)) = (app.try_state::<SharedOutbox>(), meet.take()) {
                meet = read_meet(&shared.outbox, reader).await;
                if let Some(reader) = &meet {
                    sessions.extend(reader.sessions());
                }
            }
            if meet.is_none() {
                // The reader is lost with a failed read: the next one starts over.
                meet = Some(MeetSessions::new());
            }
            tray::update(&app, Rebuild::WhenChanged, |state| {
                state.show_mac_sessions(sessions);
            });
            tokio::time::sleep(READ_EVERY).await;
        }
    });
}

/// One read of the new Meet lines. `None` when the outbox did not answer.
async fn read_meet(outbox: &Arc<Outbox>, reader: MeetSessions) -> Option<MeetSessions> {
    let read = on_outbox(outbox, move |outbox| {
        let mut reader = reader;
        reader.read_new_lines(outbox, Timestamp::now())?;
        Ok(reader)
    })
    .await;
    if read.is_none() {
        crate::log::debug(
            "stop.meet_sessions_unread",
            "could not read the Meet lines for the menu's Stop rows",
        );
    }
    read
}

/// Where the next outbox read starts.
#[derive(Debug, Clone, Copy)]
enum ReadFrom {
    FirstRead,
    After(OutboxId),
}

#[derive(Debug, Clone)]
struct MeetSession {
    title: Option<String>,
    last_line_at: Timestamp,
}

/// The Meet sessions with a line in the last `SILENT_SESSION_AFTER` and no end line, by session
/// id, which is the outbox stream key.
struct MeetSessions {
    read_from: ReadFrom,
    sessions: BTreeMap<String, MeetSession>,
    read_at: Timestamp,
}

impl MeetSessions {
    fn new() -> Self {
        Self {
            read_from: ReadFrom::FirstRead,
            sessions: BTreeMap::new(),
            read_at: Timestamp::UNIX_EPOCH,
        }
    }

    fn sessions(&self) -> impl Iterator<Item = MacSession> + '_ {
        self.sessions
            .iter()
            .filter(|(_, session)| {
                self.read_at
                    .duration_since(session.last_line_at)
                    .unsigned_abs()
                    < SILENT_SESSION_AFTER
            })
            .map(|(session_id, session)| MacSession {
                source: SourceKind::Meet,
                session_id: session_id.clone(),
                title: session.title.clone(),
            })
    }

    fn read_new_lines(&mut self, outbox: &Outbox, now: Timestamp) -> Result<(), OutboxError> {
        loop {
            let from = match self.read_from {
                ReadFrom::FirstRead => TailFrom::StreamsActiveSince(now - SILENT_SESSION_AFTER),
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
        self.read_at = now;
        self.sessions.retain(|_, session| {
            now.duration_since(session.last_line_at).unsigned_abs() < SILENT_SESSION_AFTER
        });
        Ok(())
    }

    /// A line that does not read still says its session is there.
    fn take(&mut self, row: TailRow) {
        let line = read_lines(&[row.body.as_bytes()])
            .ok()
            .and_then(|lines| lines.into_iter().next());
        let Some(line) = line else {
            return;
        };
        match line.event {
            CallEvent::CallStarted {
                meeting_code,
                title,
                ..
            } => {
                self.sessions.insert(
                    row.stream_key,
                    MeetSession {
                        title: Some(title.unwrap_or(meeting_code)),
                        last_line_at: line.received_at,
                    },
                );
            }
            CallEvent::CallEnded { .. } => {
                self.sessions.remove(&row.stream_key);
            }
            CallEvent::Titled { title, .. } => {
                if let Some(session) = self.sessions.get_mut(&row.stream_key) {
                    session.title = Some(title);
                    session.last_line_at = line.received_at;
                }
            }
            CallEvent::RecordingStopped { .. }
            | CallEvent::RecordingResumed { .. }
            | CallEvent::Unknown
            | CallEvent::Caption { .. }
            | CallEvent::Chat { .. }
            | CallEvent::Roster { .. }
            | CallEvent::Health { .. }
            | CallEvent::Heartbeat { .. } => {
                if let Some(session) = self.sessions.get_mut(&row.stream_key) {
                    session.last_line_at = line.received_at;
                }
            }
        }
    }
}
