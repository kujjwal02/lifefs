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
use lifefs_source_meet::{CallEvent, clean_title, read_lines};

use super::call_audio::CaptureWish;
use super::call_vote::CallVote;
use super::server_view::{
    ServerAudio, ServerEnd, ServerEndCause, ServerView, SessionCapture, log_server_view,
};
use crate::call_stop::mac_sessions::MacRecording;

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

/// A Meet session this Mac follows, for the menu's Stop and Resume rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveMeetSession {
    pub session_id: String,
    /// The Meet title, or the meeting code when the tab read none.
    pub title: String,
    pub recording: MacRecording,
}

#[derive(Debug, Clone)]
struct MeetSession {
    call_key: CallKey,
    title: String,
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

    /// The menu's view of the session. A tab the popup or the menu stopped, or whose server call
    /// another client stopped, is stopped. A tab whose line did not read records here, so the
    /// menu still offers its Stop. A tab silent past `SILENT_SESSION_AFTER` gets no Stop row, and
    /// a Stop of it stays resumable until the session is dropped.
    fn menu_recording(&self, now: Timestamp) -> MacRecording {
        if self.silence(now) >= SILENT_SESSION_AFTER {
            return MacRecording::Stopped;
        }
        match (self.tab, self.server.audio()) {
            (
                TabRecording::Recording | TabRecording::Unread,
                ServerAudio::FollowsSession | ServerAudio::Held,
            ) => MacRecording::Recording,
            (TabRecording::Recording | TabRecording::Unread, ServerAudio::Stopped)
            | (
                TabRecording::StoppedByUser,
                ServerAudio::FollowsSession | ServerAudio::Held | ServerAudio::Stopped,
            ) => MacRecording::Stopped,
        }
    }

    fn silence(&self, now: Timestamp) -> Duration {
        now.duration_since(self.last_line_at).unsigned_abs()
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
    /// The popup Stops read since the last [`take_popup_stops`](Self::take_popup_stops): the
    /// session id, the call key its tab captured and the time the tab gave the Stop.
    popup_stops: Vec<(String, CallKey, Timestamp)>,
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

    /// The popup Stops read since the last call, as the call key each stopped and the Stop's
    /// time. A Stop the tab resumed from in the same read is gone already: with no pause
    /// between them, its cut would end the resumed audio. A Stop replayed at the first read
    /// after a start cuts the folder the previous app left, up to the resume it noted there.
    pub(super) fn take_popup_stops(&mut self) -> Vec<(CallKey, Timestamp)> {
        std::mem::take(&mut self.popup_stops)
            .into_iter()
            .map(|(_, call_key, at)| (call_key, at))
            .collect()
    }

    /// Every session this reader keeps, until its end line or its drop (`wishes` keeps a held
    /// session `HELD_SESSION_KEPT_FOR`), so one silent read never ends a menu Resume.
    pub(super) fn live_sessions(&self, now: Timestamp) -> Vec<LiveMeetSession> {
        self.sessions
            .iter()
            .map(|(session_id, session)| LiveMeetSession {
                session_id: session_id.clone(),
                title: session.title.clone(),
                recording: session.menu_recording(now),
            })
            .collect()
    }

    /// Whether any Meet session is live or still kept.
    pub(super) fn has_sessions(&self) -> bool {
        !self.sessions.is_empty()
    }

    /// The call key the tab of `session_id` captures, while the driver follows it.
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
            CallEvent::CallStarted {
                meeting_code,
                title,
                ..
            } => self.started(
                row.stream_key,
                meeting_code,
                title.as_deref(),
                line.received_at,
            ),
            CallEvent::CallEnded { .. } => {
                self.sessions.remove(&row.stream_key);
            }
            CallEvent::RecordingStopped { at } => {
                if let Some(session) = self.sessions.get(&row.stream_key) {
                    let stop = (row.stream_key.clone(), session.call_key.clone(), at);
                    self.popup_stops.push(stop);
                }
                self.heard(
                    &row.stream_key,
                    line.received_at,
                    Some(TabRecording::StoppedByUser),
                );
            }
            CallEvent::RecordingResumed { .. } => {
                self.popup_stops
                    .retain(|(session_id, _, _)| *session_id != row.stream_key);
                self.heard(
                    &row.stream_key,
                    line.received_at,
                    Some(TabRecording::Recording),
                );
            }
            CallEvent::Unknown => self.heard_unread(&row.stream_key, Some(line.received_at)),
            CallEvent::Titled { title, .. } => {
                if let Some(session) = self.sessions.get_mut(&row.stream_key) {
                    // A blank title, or one holding the call's own code, keeps the title the
                    // session has.
                    if let Some(title) = clean_title(&title, Some(session.call_key.as_str())) {
                        session.title = title;
                    }
                }
                self.heard(&row.stream_key, line.received_at, None);
            }
            CallEvent::Caption { .. }
            | CallEvent::Chat { .. }
            | CallEvent::Roster { .. }
            | CallEvent::Health { .. }
            | CallEvent::Heartbeat { .. } => self.heard(&row.stream_key, line.received_at, None),
        }
    }

    fn started(
        &mut self,
        session_id: String,
        meeting_code: String,
        title: Option<&str>,
        at: Timestamp,
    ) {
        match CallKey::parse(&meeting_code) {
            Ok(call_key) => {
                self.sessions.insert(
                    session_id,
                    MeetSession {
                        call_key,
                        title: title
                            .and_then(|title| clean_title(title, Some(&meeting_code)))
                            .unwrap_or(meeting_code),
                        tab: TabRecording::Recording,
                        started_at: at,
                        last_line_at: at,
                        server: ServerView::Unlisted,
                    },
                );
            }
            Err(_) => crate::log::warn(
                "capture.call_key_invalid",
                "a Meet call's code is not a call key, so its audio is not recorded",
            ),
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
