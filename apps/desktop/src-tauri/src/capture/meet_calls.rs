//! The Meet calls that are live now, read from the lines the native host writes to the outbox.
//! The host is another process, so the outbox is where the app learns that a Meet call started,
//! that the user stopped or resumed it in the popup, and that it ended. The server's list of
//! live calls also ends a session: a call the server listed and then ended (a sibling's end, a
//! split, a Stop from another client) stops recording at the next read, not 180 s later.
//! A session whose tab still captures at that end is handed back, so the caller can ask the
//! tab to stop when the end was a Stop.

use std::collections::BTreeMap;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{CallKey, SourceKind};
use lifefs_outbox::{Outbox, OutboxError, OutboxId, TailFrom, TailRow};
use lifefs_source_meet::{CallEvent, read_lines};

use super::call_audio::CaptureWish;

/// The tab sends a heartbeat every 60 s. Three missed ones mean the tab died with no end line.
const SILENT_SESSION_AFTER: Duration = Duration::from_secs(180);
/// A held session (stopped or unread) is kept this long past its last line, so a
/// resume after the host or the tab went quiet still finds it. A held call records nothing, so
/// keeping it costs only the delay of its job.
const HELD_SESSION_KEPT_FOR: Duration = Duration::from_hours(4);
/// The first read takes every stream with a line this recent, from the stream's first line, so
/// a call that started any time before an app restart is found.
const FIRST_READ_REACH: Duration = HELD_SESSION_KEPT_FOR;
const ROWS_PER_READ: usize = 500;

/// Whether the tab records, as its own lines say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabRecording {
    Recording,
    StoppedByUser,
    /// A line of the session did not read: it may have been a stop. Held until the tab says it
    /// records again (fails closed).
    Unread,
}

/// What the server's live call list said about a session.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ServerView {
    /// No read since the session started listed it. Its lines may not have reached the server
    /// yet, so an absence says nothing.
    Unlisted,
    /// The live call `call_id` of the server holds the session.
    Listed { call_id: String },
    /// A read omitted the session after one listed it: the server ended its call. The session
    /// gives no wish, so its capture ends. It stays known, since the server attaches a session
    /// again at its next line; a read that lists it again brings it back.
    Ended,
}

/// A session whose call the server ended while its tab did not say it stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ServerEnd {
    pub(super) session_id: String,
    /// The call the last read listed the session under.
    pub(super) call_id: String,
}

#[derive(Debug, Clone)]
struct MeetSession {
    call_key: CallKey,
    tab: TabRecording,
    started_at: Timestamp,
    last_line_at: Timestamp,
    server: ServerView,
}

impl MeetSession {
    /// A Meet call declined at its start has no lines here, since the host refused them all,
    /// so only the tab's own state decides.
    const fn wish(&self) -> CaptureWish {
        match self.tab {
            TabRecording::Recording => CaptureWish::Record,
            TabRecording::StoppedByUser | TabRecording::Unread => CaptureWish::Hold,
        }
    }

    fn silence(&self, now: Timestamp) -> Duration {
        now.duration_since(self.last_line_at).unsigned_abs()
    }
}

/// What the kept sessions of one call key say, folded one session at a time. A live session
/// outvotes a silent one, and among live sessions a hold outvotes a record, so a second tab or a
/// rejoin never resumes audio while another tab of the call is stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CallVote {
    /// Only silent held sessions are kept.
    SilentHold,
    LiveRecord,
    LiveHold,
}

impl CallVote {
    const fn first(wish: CaptureWish, is_live: bool) -> Self {
        match (wish, is_live) {
            (CaptureWish::Record, true) => Self::LiveRecord,
            (CaptureWish::Hold | CaptureWish::Ended, true) => Self::LiveHold,
            (CaptureWish::Record | CaptureWish::Hold | CaptureWish::Ended, false) => {
                Self::SilentHold
            }
        }
    }

    const fn with(self, wish: CaptureWish, is_live: bool) -> Self {
        match (self, Self::first(wish, is_live)) {
            (Self::LiveHold, _) | (_, Self::LiveHold) => Self::LiveHold,
            (Self::LiveRecord, _) | (_, Self::LiveRecord) => Self::LiveRecord,
            (Self::SilentHold, Self::SilentHold) => Self::SilentHold,
        }
    }

    const fn wish(self) -> CaptureWish {
        match self {
            Self::LiveRecord => CaptureWish::Record,
            Self::LiveHold | Self::SilentHold => CaptureWish::Hold,
        }
    }
}

/// Where the next outbox read starts.
#[derive(Debug, Clone, Copy)]
enum ReadFrom {
    FirstRead,
    After(OutboxId),
}

pub(super) struct MeetCalls {
    read_from: ReadFrom,
    /// By the tab's session id, which is the outbox stream key.
    sessions: BTreeMap<String, MeetSession>,
}

impl MeetCalls {
    #[must_use]
    pub(super) const fn new() -> Self {
        Self {
            read_from: ReadFrom::FirstRead,
            sessions: BTreeMap::new(),
        }
    }

    /// Takes one read of the server's live Meet calls, made at `read_at`, as the call id of
    /// each session they hold. A session the server listed before and now omits moves to
    /// `Ended`, which ends its capture as a `call_ended` line would. A session that started after
    /// the read began is left alone. Returns the sessions that moved to `Ended` while their tab
    /// had not said it stopped: their tab still captures video and captions.
    pub(super) fn take_server_read(
        &mut self,
        listed: &BTreeMap<String, String>,
        read_at: Timestamp,
    ) -> Vec<ServerEnd> {
        let mut ends = Vec::new();
        for (session_id, session) in &mut self.sessions {
            if session.started_at >= read_at {
                continue;
            }
            let next = match (&session.server, listed.get(session_id)) {
                (
                    ServerView::Unlisted | ServerView::Listed { .. } | ServerView::Ended,
                    Some(call_id),
                ) => ServerView::Listed {
                    call_id: call_id.clone(),
                },
                (ServerView::Unlisted, None) => ServerView::Unlisted,
                (ServerView::Ended, None) => ServerView::Ended,
                (ServerView::Listed { call_id }, None) => {
                    match session.tab {
                        TabRecording::Recording | TabRecording::Unread => ends.push(ServerEnd {
                            session_id: session_id.clone(),
                            call_id: call_id.clone(),
                        }),
                        TabRecording::StoppedByUser => {}
                    }
                    ServerView::Ended
                }
            };
            if std::mem::discriminant(&next) != std::mem::discriminant(&session.server) {
                log_server_view(&session.server, &next);
            }
            session.server = next;
        }
        ends
    }

    /// Reads the new Meet lines and returns one wish per live Meet call. Two sessions of one
    /// meeting (a second tab, a rejoin) share a call key; `CallVote` decides between them.
    ///
    /// # Errors
    ///
    /// Returns the outbox's error. The caller then holds every Meet call.
    pub(super) fn wishes(
        &mut self,
        outbox: &Outbox,
        now: Timestamp,
    ) -> Result<BTreeMap<CallKey, CaptureWish>, OutboxError> {
        self.read_new_lines(outbox, now)?;
        let mut votes: BTreeMap<CallKey, CallVote> = BTreeMap::new();
        self.sessions.retain(|session_id, session| {
            let wish = match outbox.stop_requested_at(session_id) {
                // The tray's Stop. The host forgets the request once the tab confirms it, and
                // the tab's own stop line can land after that, so the stop is kept here until
                // the tab says it resumed.
                Ok(Some(_)) => {
                    session.tab = TabRecording::StoppedByUser;
                    session.wish()
                }
                Ok(None) => session.wish(),
                // An unreadable stop request holds the call for this pass: the safe side.
                Err(_) => CaptureWish::Hold,
            };
            let silence = session.silence(now);
            let is_live = silence < SILENT_SESSION_AFTER;
            let is_kept = is_live || (wish == CaptureWish::Hold && silence < HELD_SESSION_KEPT_FOR);
            let is_server_ended = session.server == ServerView::Ended;
            if is_kept && !is_server_ended {
                votes
                    .entry(session.call_key.clone())
                    .and_modify(|vote| *vote = vote.with(wish, is_live))
                    .or_insert_with(|| CallVote::first(wish, is_live));
            }
            // A server-ended session is kept like a held one, so a later listing finds it.
            is_kept || (is_server_ended && silence < HELD_SESSION_KEPT_FOR)
        });
        Ok(votes
            .into_iter()
            .map(|(call_key, vote)| (call_key, vote.wish()))
            .collect())
    }

    fn read_new_lines(&mut self, outbox: &Outbox, now: Timestamp) -> Result<(), OutboxError> {
        loop {
            let from = match self.read_from {
                ReadFrom::FirstRead => TailFrom::StreamsActiveSince(now - FIRST_READ_REACH),
                ReadFrom::After(id) => TailFrom::After(id),
            };
            let rows = outbox.tail(SourceKind::Meet, from, ROWS_PER_READ)?;
            let is_last_read = rows.len() < ROWS_PER_READ;
            for row in rows {
                self.read_from = ReadFrom::After(row.id);
                self.take(row);
            }
            if is_last_read {
                return Ok(());
            }
        }
    }

    fn take(&mut self, row: TailRow) {
        // A line this build cannot read may have been the tab's stop, so it holds its session.
        // The server classifies the line itself.
        let Some(line) = read_lines(&[row.body.as_bytes()])
            .ok()
            .and_then(|lines| lines.into_iter().next())
        else {
            self.heard_unread(&row.stream_key, None);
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
                            started_at: line.received_at,
                            last_line_at: line.received_at,
                            server: ServerView::Unlisted,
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
            CallEvent::Unknown => self.heard_unread(&row.stream_key, Some(line.received_at)),
            CallEvent::Titled { .. }
            | CallEvent::Caption { .. }
            | CallEvent::Chat { .. }
            | CallEvent::Roster { .. }
            | CallEvent::Health { .. }
            | CallEvent::Heartbeat { .. } => self.heard(&row.stream_key, line.received_at, None),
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

    /// A line of the session that this build cannot read. `at` is `None` when not even its
    /// time read, so the session's silence goes on.
    fn heard_unread(&mut self, session_id: &str, at: Option<Timestamp>) {
        let Some(session) = self.sessions.get_mut(session_id) else {
            return;
        };
        if let Some(at) = at {
            session.last_line_at = at;
        }
        if session.tab != TabRecording::Unread {
            session.tab = TabRecording::Unread;
            crate::log::warn(
                "capture.meet_line_unread",
                "a Meet line did not read, so its call's audio is held until the tab resumes",
            );
        }
    }
}

impl ServerView {
    const fn name(&self) -> &'static str {
        match self {
            Self::Unlisted => "unlisted",
            Self::Listed { .. } => "listed",
            Self::Ended => "ended",
        }
    }
}

fn log_server_view(from: &ServerView, to: &ServerView) {
    tracing::info!(
        lifecycle.name = "meet_session_server_view",
        lifecycle.from = from.name(),
        lifecycle.to = to.name(),
        "the server's view of a Meet session changed"
    );
}
