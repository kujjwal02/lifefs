//! The log lines the detectors read about a Meet call's captions and its link to the extension:
//! `extension.connection`, `meet.port_held`, `meet.pages_away`, `meet.health` and
//! `call.captions` (decision 113). The host is the one process that sees the port, so it logs
//! them. A line carries `call.id`, the keyed hash of the meeting code, which is the id the
//! capture lines use, so every process's lines join one trace.
//!
//! A session names its call at its `call_started`. A session this host has not seen start (a
//! call that began under an earlier host) joins through the meeting code the outbox keeps in
//! its session judgement, which `session_join` reads. A session whose call ended is dropped, and a call with no session
//! left goes with it, so a meeting code that comes back starts a call with fresh counts.
//! Behaviour from meeting-capture `crates/app/src/browser_calls.rs:85-150` and
//! `crates/app/src/call_status.rs:255-300,729-775` at 9ea7e3a.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::time::{Duration, Instant};

use lifefs_source_meet::CallEvent;
use telemetry::CallLogKey;

use crate::event::EventReading;
use crate::last_logged::LastLogged;
use crate::meet_call::{Call, CaptionsShown, MeetHealth};

/// Ended and no-meeting sessions kept so a replay of them joins nothing. The oldest go first.
const MAX_SETTLED_SESSIONS: usize = 256;

/// A call whose every page has been away this long has lost its tab with no `call_ended` (a crash
/// or a killed tab), so the host ends it.
const ABANDONED_CALL_LIMIT: Duration = Duration::from_secs(600);

/// What this port knows of a session's call.
enum SessionCall {
    /// The session's start named a meeting; the call's log id.
    Joined(String),
    /// The session's start names no meeting, so it joins no call.
    NoMeetingCode,
    /// The session's call ended.
    Ended(SessionEnd),
}

/// Why a session's call ended on this port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionEnd {
    /// The tab sent `call_ended`. Later lines of it, such as a replay, join nothing.
    TabEnded,
    /// Every page of the call was away for `ABANDONED_CALL_LIMIT`. The tab never ended the call,
    /// so it may come back: its next stored event joins its call again, and the port keeps holding
    /// it, so the desktop's Stop and Resume still reach it.
    Abandoned,
}

/// The detector lines of one port.
pub(crate) struct MeetLines {
    /// `None` when the key file cannot be made: no line then, since an unkeyed id would name
    /// the meeting code.
    log_key: Option<CallLogKey>,
    /// The call of each session this port carries, by call log id.
    session_calls: HashMap<String, SessionCall>,
    /// Sessions in `session_calls` that left or joined no call, oldest first, capped.
    settled_sessions: VecDeque<String>,
    calls: HashMap<String, Call>,
    extension: LastLogged<bool>,
}

impl MeetLines {
    pub(crate) fn new(data_dir: &Path) -> Self {
        let log_key = match CallLogKey::load_or_create(data_dir) {
            Ok(key) => Some(key),
            Err(error) => {
                tracing::warn!(
                    error.kind = "native_host.call_log_key",
                    exception.message = %error,
                    "no call log key, so the host logs no Meet detector lines"
                );
                None
            }
        };
        Self {
            log_key,
            session_calls: HashMap::new(),
            settled_sessions: VecDeque::new(),
            calls: HashMap::new(),
            extension: LastLogged::Never,
        }
    }

    /// The sessions this port saw start for the call `log_id`, sorted.
    pub(crate) fn sessions_of_call(&self, log_id: &str) -> Vec<String> {
        let mut sessions: Vec<String> = self
            .session_calls
            .iter()
            .filter(|(_, call)| matches!(call, SessionCall::Joined(joined) if joined == log_id))
            .map(|(session_id, _)| session_id.clone())
            .collect();
        sessions.sort();
        sessions
    }

    /// The extension said hello.
    pub(crate) fn note_connected(&mut self, held_sessions: &[String]) {
        self.log_extension(true);
        for session_id in held_sessions {
            if let Some(call) = self.call_mut(session_id) {
                call.log_port_held(true);
            }
        }
    }

    /// Whether the session's call ended, so no stop or resume for it has a tab to reach.
    pub(crate) fn has_ended(&self, session_id: &str) -> bool {
        matches!(
            self.session_calls.get(session_id),
            Some(SessionCall::Ended(SessionEnd::TabEnded))
        )
    }

    /// Whether the port knows what call `session_id` belongs to, or that it belongs to none. An
    /// abandoned session reads as unknown, so its next event joins it again.
    pub(crate) fn knows_session(&self, session_id: &str) -> bool {
        match self.session_calls.get(session_id) {
            None | Some(SessionCall::Ended(SessionEnd::Abandoned)) => false,
            Some(
                SessionCall::Joined(_)
                | SessionCall::NoMeetingCode
                | SessionCall::Ended(SessionEnd::TabEnded),
            ) => true,
        }
    }

    /// The session's start names no meeting, so it joins no call.
    pub(crate) fn note_session_without_code(&mut self, session_id: &str) {
        if !self.session_calls.contains_key(session_id) {
            self.settle_session(session_id, SessionCall::NoMeetingCode);
        }
    }

    /// Records that the session joins no live call, and drops the oldest such record past the cap.
    fn settle_session(&mut self, session_id: &str, settled: SessionCall) {
        self.session_calls.insert(session_id.to_owned(), settled);
        self.settled_sessions.retain(|known| known != session_id);
        self.settled_sessions.push_back(session_id.to_owned());
        while self.settled_sessions.len() > MAX_SETTLED_SESSIONS {
            let Some(oldest) = self.settled_sessions.pop_front() else {
                break;
            };
            if matches!(
                self.session_calls.get(&oldest),
                Some(SessionCall::Ended(_) | SessionCall::NoMeetingCode)
            ) {
                self.session_calls.remove(&oldest);
            }
        }
    }

    /// The tab's `call_started` named its meeting, as the tab sent it or as the outbox holds it.
    pub(crate) fn note_call_started(&mut self, session_id: &str, meeting_code: &str) {
        let Some(key) = &self.log_key else { return };
        if matches!(
            self.session_calls.get(session_id),
            Some(SessionCall::Ended(SessionEnd::TabEnded))
        ) {
            return;
        }
        let log_id = key.log_id(meeting_code);
        self.settled_sessions.retain(|known| known != session_id);
        self.session_calls
            .insert(session_id.to_owned(), SessionCall::Joined(log_id.clone()));
        self.calls
            .entry(log_id.clone())
            .or_insert_with(|| Call::start(log_id));
    }

    /// The host stored one event of `session_id`.
    pub(crate) fn note_stored(&mut self, session_id: &str, reading: &EventReading, now: Instant) {
        let Some(call) = self.call_mut(session_id) else {
            return;
        };
        call.log_port_held(true);
        let EventReading::Read(event) = reading else {
            return;
        };
        match event {
            CallEvent::Health {
                source,
                captions_on,
                captions_unavailable,
                caption_frames_failing,
                ..
            } => {
                let captions = match (*captions_unavailable, *captions_on) {
                    (true, _) => CaptionsShown::Unavailable,
                    (false, true) => CaptionsShown::On,
                    (false, false) => CaptionsShown::Off,
                };
                call.log_health(MeetHealth {
                    captions,
                    source: *source,
                    is_caption_frames_failing: *caption_frames_failing,
                });
            }
            CallEvent::Caption {
                at,
                device_id,
                utterance_id,
                ..
            } => {
                call.count_caption(device_id, utterance_id, *at);
                call.log_captions_if_due(now);
            }
            CallEvent::CallEnded { .. } => self.end_session(session_id, SessionEnd::TabEnded, now),
            CallEvent::CallStarted { .. }
            | CallEvent::Titled { .. }
            | CallEvent::Chat { .. }
            | CallEvent::Roster { .. }
            | CallEvent::Heartbeat { .. }
            | CallEvent::RecordingStopped { .. }
            | CallEvent::RecordingResumed { .. }
            | CallEvent::Unknown => {}
        }
    }

    /// The session's call ended: the session leaves, and the call with its last session.
    fn end_session(&mut self, session_id: &str, end: SessionEnd, now: Instant) {
        let log_id = self.log_id_of(session_id).map(str::to_owned);
        self.settle_session(session_id, SessionCall::Ended(end));
        let Some(log_id) = log_id else { return };
        if !self.sessions_of_call(&log_id).is_empty() {
            return;
        }
        if let Some(call) = self.calls.remove(&log_id) {
            call.end(now);
        }
    }

    /// The worker's list of sessions whose tab is away.
    pub(crate) fn note_pages_away(&mut self, away_sessions: &[String], now: Instant) {
        let away_calls: HashSet<&str> = away_sessions
            .iter()
            .filter_map(|session_id| self.log_id_of(session_id))
            .collect();
        // A call whose every session is away has no page to read; a call with a page present is
        // not away.
        let present_calls: HashSet<&str> = self
            .session_calls
            .iter()
            .filter(|(session_id, _)| !away_sessions.contains(session_id))
            .filter_map(|(_, call)| match call {
                SessionCall::Joined(log_id) => Some(log_id.as_str()),
                SessionCall::NoMeetingCode | SessionCall::Ended(_) => None,
            })
            .collect();
        let verdicts: Vec<(String, bool)> = self
            .calls
            .keys()
            .map(|log_id| {
                let is_away = away_calls.contains(log_id.as_str())
                    && !present_calls.contains(log_id.as_str());
                (log_id.clone(), is_away)
            })
            .collect();
        for (log_id, is_away) in verdicts {
            if let Some(call) = self.calls.get_mut(&log_id) {
                call.log_pages_away(is_away, now);
            }
        }
    }

    /// The once-a-second turn: a caption line held back by the interval goes out.
    pub(crate) fn tick(&mut self, now: Instant) {
        for call in self.calls.values_mut() {
            call.log_captions_if_due(now);
        }
        let abandoned: Vec<String> = self
            .calls
            .values()
            .filter(|call| call.is_abandoned(now, ABANDONED_CALL_LIMIT))
            .map(|call| call.log_id().to_owned())
            .collect();
        for log_id in abandoned {
            for session_id in self.sessions_of_call(&log_id) {
                self.end_session(&session_id, SessionEnd::Abandoned, now);
            }
        }
    }

    /// The port closed, so no tab reaches the host any more.
    pub(crate) fn note_closed(&mut self, now: Instant) {
        for call in self.calls.values_mut() {
            call.log_captions_if_news(now);
            call.log_port_held(false);
        }
        self.log_extension(false);
    }

    /// The log id of the call `session_id` belongs to, while the session is live.
    pub(crate) fn log_id_of(&self, session_id: &str) -> Option<&str> {
        match self.session_calls.get(session_id)? {
            SessionCall::Joined(log_id) => Some(log_id),
            SessionCall::NoMeetingCode | SessionCall::Ended(_) => None,
        }
    }

    fn call_mut(&mut self, session_id: &str) -> Option<&mut Call> {
        let log_id = match self.session_calls.get(session_id)? {
            SessionCall::Joined(log_id) => log_id,
            SessionCall::NoMeetingCode | SessionCall::Ended(_) => return None,
        };
        self.calls.get_mut(log_id)
    }

    fn log_extension(&mut self, is_connected: bool) {
        if self.extension.changes_to(is_connected) {
            tracing::info!(
                event.name = "extension.connection",
                browser.extension.is_connected = is_connected,
                "extension connection changed"
            );
        }
    }
}
