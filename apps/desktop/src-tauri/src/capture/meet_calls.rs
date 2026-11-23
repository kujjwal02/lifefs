//! The Meet calls that are live now, read from the lines the native host writes to the outbox.
//! The host is another process, so the outbox is where the app learns that a Meet call started,
//! that the user stopped or resumed it in the popup, and that it ended. The server's list of
//! live calls also ends a session: each session whose call the server listed and then ended is
//! handed back, and the caller reads why. The audio holds until the cause reads. A Stop from
//! any client stops the session's capture at once, not 180 s later, and the caller asks a tab
//! that still captures to stop. Any other end (a sibling's end, a split, the idle sweep) leaves
//! the session's own lines in charge.

use std::collections::BTreeMap;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{CallKey, SourceKind};
use lifefs_outbox::{Outbox, OutboxError, OutboxId, TailFrom, TailRow};
use lifefs_source_meet::{CallEvent, read_lines};

use super::call_audio::CaptureWish;
use super::server_view::{
    ServerAudio, ServerEnd, ServerEndCause, ServerView, SessionCapture, log_server_view,
};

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

/// Whether a line was read live, or replayed at the first read after the app started.
#[derive(Debug, Clone, Copy)]
enum LineOrigin {
    Replayed,
    Live,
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
    /// The popup Stops read since the last [`take_popup_stops`](Self::take_popup_stops), by
    /// session id, at the tab's line time.
    popup_stops: Vec<(String, Timestamp)>,
}

impl MeetCalls {
    #[must_use]
    pub(super) const fn new() -> Self {
        Self {
            read_from: ReadFrom::FirstRead,
            sessions: BTreeMap::new(),
            popup_stops: Vec::new(),
        }
    }

    /// Takes one read of the server's live Meet calls, made at `read_at`, as the call id of
    /// each session they hold. A session the server listed before and now omits moves to
    /// `Ended` with its cause unread, which holds its audio. A session that started after the
    /// read began is left alone. Returns every session that moved to `Ended`, and whether its
    /// tab still captures video and captions.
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
            let (next, ended_call) = session.server.after_read(listed.get(session_id));
            if let Some(call_id) = ended_call {
                let capture = match session.tab {
                    TabRecording::Recording | TabRecording::Unread => SessionCapture::Capturing,
                    TabRecording::StoppedByUser => SessionCapture::StoppedOnMac,
                };
                ends.push(ServerEnd {
                    source: SourceKind::Meet,
                    session_id: session_id.clone(),
                    call_id,
                    capture,
                });
            }
            log_server_view(SourceKind::Meet, &session.server, &next);
            session.server = next;
        }
        ends
    }

    /// The call key the tab of `session_id` captures, while the driver follows it.
    /// The popup Stops read since the last call, as the call key each stopped and the Stop's
    /// time. A Stop the tab resumed from since is dropped: a cut held open would end the
    /// resumed audio too.
    pub(super) fn take_popup_stops(&mut self) -> Vec<(CallKey, Timestamp)> {
        let stops = std::mem::take(&mut self.popup_stops);
        stops
            .into_iter()
            .filter_map(|(session_id, at)| {
                let session = self.sessions.get(&session_id)?;
                match session.tab {
                    // A line after the Stop did not read: the Stop may still hold.
                    TabRecording::StoppedByUser | TabRecording::Unread => {
                        Some((session.call_key.clone(), at))
                    }
                    TabRecording::Recording => None,
                }
            })
            .collect()
    }

    pub(super) fn call_key_of(&self, session_id: &str) -> Option<&CallKey> {
        self.sessions
            .get(session_id)
            .map(|session| &session.call_key)
    }

    /// Takes why the server ended `call_id`, which held `session_id`.
    pub(super) fn take_end_cause(
        &mut self,
        session_id: &str,
        call_id: &str,
        cause: ServerEndCause,
    ) {
        if let Some(session) = self.sessions.get_mut(session_id) {
            let next = session.server.with_end_cause(call_id, cause);
            log_server_view(SourceKind::Meet, &session.server, &next);
            session.server = next;
        }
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
            let tab_wish = match outbox.stop_requested_at(session_id) {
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
            let server_audio = session.server.audio();
            let wish = match server_audio {
                ServerAudio::FollowsSession => tab_wish,
                ServerAudio::Held | ServerAudio::Stopped => CaptureWish::Hold,
            };
            let silence = session.silence(now);
            let is_live = silence < SILENT_SESSION_AFTER;
            let is_kept = is_live || (wish == CaptureWish::Hold && silence < HELD_SESSION_KEPT_FOR);
            match server_audio {
                ServerAudio::FollowsSession | ServerAudio::Held if is_kept => {
                    votes
                        .entry(session.call_key.clone())
                        .and_modify(|vote| *vote = vote.with(wish, is_live))
                        .or_insert_with(|| CallVote::first(wish, is_live));
                }
                // A Stop casts no vote, so the call's capture stops when no other session holds it.
                ServerAudio::FollowsSession | ServerAudio::Held | ServerAudio::Stopped => {}
            }
            // A server-ended session is kept like a held one, so a later listing finds it.
            let is_server_ended = matches!(session.server, ServerView::Ended { .. });
            is_kept || (is_server_ended && silence < HELD_SESSION_KEPT_FOR)
        });
        Ok(votes
            .into_iter()
            .map(|(call_key, vote)| (call_key, vote.wish()))
            .collect())
    }

    fn read_new_lines(&mut self, outbox: &Outbox, now: Timestamp) -> Result<(), OutboxError> {
        loop {
            let (from, origin) = match self.read_from {
                ReadFrom::FirstRead => (
                    TailFrom::StreamsActiveSince(now - FIRST_READ_REACH),
                    LineOrigin::Replayed,
                ),
                ReadFrom::After(id) => (TailFrom::After(id), LineOrigin::Live),
            };
            let rows = outbox.tail(SourceKind::Meet, from, ROWS_PER_READ)?;
            let is_last_read = rows.len() < ROWS_PER_READ;
            for row in rows {
                self.read_from = ReadFrom::After(row.id);
                self.take(row, origin);
            }
            if is_last_read {
                return Ok(());
            }
        }
    }

    fn take(&mut self, row: TailRow, origin: LineOrigin) {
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
                match origin {
                    LineOrigin::Live => self
                        .popup_stops
                        .push((row.stream_key.clone(), line.received_at)),
                    // A Stop from before this app's start: its capture ended with that app.
                    LineOrigin::Replayed => {}
                }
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
