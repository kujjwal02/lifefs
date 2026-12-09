//! The log lines the detectors read about a Meet call's captions and its link to the extension:
//! `extension.connection`, `meet.port_held`, `meet.pages_away`, `meet.health` and
//! `call.captions` (decision 113). The host is the one process that sees the port, so it logs
//! them. A line carries `call.id`, the keyed hash of the meeting code, which is the id the
//! capture lines use, so every process's lines join one trace.
//!
//! A session names its call at its `call_started`, so a session this host has not seen start
//! (a call that began under an earlier host) logs nothing until the tab sends another start.
//! Behaviour from meeting-capture `crates/app/src/browser_calls.rs:85-150` and
//! `crates/app/src/call_status.rs:255-300,729-775` at 9ea7e3a.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use lifefs_source_meet::{CallEvent, HealthSource};
use telemetry::CallLogKey;

use crate::event::EventReading;

/// A call whose captions moved on logs `call.captions` at most this often.
const CAPTION_LINE_INTERVAL: Duration = Duration::from_secs(5);

/// What the last line of one kind said, so a line goes out only when the value changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LastLogged<T> {
    Never,
    Said(T),
}

impl<T: Copy + PartialEq> LastLogged<T> {
    /// Whether `value` differs from the last line, and then remembers it.
    fn changes_to(&mut self, value: T) -> bool {
        if *self == Self::Said(value) {
            return false;
        }
        *self = Self::Said(value);
        true
    }
}

/// What Meet's captions button says, from the tab's health report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptionsShown {
    On,
    Off,
    /// Meet refuses captions: the button is disabled or says they are unavailable.
    Unavailable,
}

impl CaptionsShown {
    const fn code(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MeetHealth {
    captions: CaptionsShown,
    source: HealthSource,
    is_caption_frames_failing: bool,
}

/// What a call's `call.captions` lines said, and what has come since.
#[derive(Default)]
struct CaptionCount {
    /// One entry per utterance: a revised caption does not count again.
    lines_seen: HashSet<(String, String)>,
    last_at: Option<Timestamp>,
    logged_count: u64,
    logged_last_at: Option<Timestamp>,
    logged_when: Option<Instant>,
}

impl CaptionCount {
    fn has_news(&self) -> bool {
        self.lines_seen.len() as u64 > self.logged_count || self.last_at > self.logged_last_at
    }

    fn is_due(&self, now: Instant) -> bool {
        self.logged_when
            .is_none_or(|when| now.saturating_duration_since(when) >= CAPTION_LINE_INTERVAL)
    }
}

struct Call {
    log_id: String,
    health: LastLogged<MeetHealth>,
    is_port_held: LastLogged<bool>,
    is_pages_away: LastLogged<bool>,
    captions: CaptionCount,
}

impl Call {
    fn new(log_id: String) -> Self {
        Self {
            log_id,
            health: LastLogged::Never,
            is_port_held: LastLogged::Never,
            is_pages_away: LastLogged::Never,
            captions: CaptionCount::default(),
        }
    }

    fn log_port_held(&mut self, is_held: bool) {
        if self.is_port_held.changes_to(is_held) {
            tracing::info!(
                event.name = "meet.port_held",
                call.id = self.log_id,
                meet.is_port_held = is_held,
                "meet port hold changed"
            );
        }
    }

    fn log_pages_away(&mut self, is_away: bool) {
        if self.is_pages_away.changes_to(is_away) {
            tracing::info!(
                event.name = "meet.pages_away",
                call.id = self.log_id,
                meet.is_pages_away = is_away,
                "meet pages away changed"
            );
        }
    }

    fn log_health(&mut self, health: MeetHealth) {
        if self.health.changes_to(health) {
            tracing::info!(
                event.name = "meet.health",
                call.id = self.log_id,
                meet.captions = health.captions.code(),
                meet.caption_source = health.source.as_str(),
                meet.is_caption_frames_failing = health.is_caption_frames_failing,
                "meet health changed"
            );
        }
    }

    fn log_captions(&mut self, now: Instant) {
        let captions = &mut self.captions;
        let count = captions.lines_seen.len() as u64;
        tracing::info!(
            event.name = "call.captions",
            call.id = self.log_id,
            call.caption_count = count,
            caption.last_at = captions.last_at.map(|at| at.to_string()),
            caption.is_backlog = false,
            "call captions counted"
        );
        captions.logged_count = count;
        captions.logged_last_at = captions.last_at;
        captions.logged_when = Some(now);
    }

    fn log_captions_if_due(&mut self, now: Instant) {
        if self.captions.has_news() && self.captions.is_due(now) {
            self.log_captions(now);
        }
    }
}

/// The detector lines of one port.
pub(crate) struct MeetLines {
    /// `None` when the key file cannot be made: no line then, since an unkeyed id would name
    /// the meeting code.
    log_key: Option<CallLogKey>,
    /// The call of each session this port saw start, by call log id.
    session_calls: HashMap<String, String>,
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
            calls: HashMap::new(),
            extension: LastLogged::Never,
        }
    }

    /// The sessions this port saw start for the call `log_id`, sorted.
    pub(crate) fn sessions_of_call(&self, log_id: &str) -> Vec<String> {
        let mut sessions: Vec<String> = self
            .session_calls
            .iter()
            .filter(|(_, call)| call.as_str() == log_id)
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

    /// The tab's `call_started` named its meeting.
    pub(crate) fn note_call_started(&mut self, session_id: &str, meeting_code: &str) {
        let Some(key) = &self.log_key else { return };
        let log_id = key.log_id(meeting_code);
        self.session_calls
            .insert(session_id.to_owned(), log_id.clone());
        self.calls
            .entry(log_id.clone())
            .or_insert_with(|| Call::new(log_id));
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
                let counted = &mut call.captions;
                counted
                    .lines_seen
                    .insert((device_id.clone(), utterance_id.clone()));
                counted.last_at = counted.last_at.max(Some(*at));
                call.log_captions_if_due(now);
            }
            CallEvent::CallStarted { .. }
            | CallEvent::Titled { .. }
            | CallEvent::Chat { .. }
            | CallEvent::Roster { .. }
            | CallEvent::Heartbeat { .. }
            | CallEvent::RecordingStopped { .. }
            | CallEvent::RecordingResumed { .. }
            | CallEvent::CallEnded { .. }
            | CallEvent::Unknown => {}
        }
    }

    /// The worker's list of sessions whose tab is away.
    pub(crate) fn note_pages_away(&mut self, away_sessions: &[String]) {
        let away_calls: HashSet<&str> = away_sessions
            .iter()
            .filter_map(|session_id| self.session_calls.get(session_id))
            .map(String::as_str)
            .collect();
        // A call whose every session is away has no page to read; a call with a page present is
        // not away.
        let present_calls: HashSet<&str> = self
            .session_calls
            .iter()
            .filter(|(session_id, _)| !away_sessions.contains(session_id))
            .map(|(_, log_id)| log_id.as_str())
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
                call.log_pages_away(is_away);
            }
        }
    }

    /// The once-a-second turn: a caption line held back by the interval goes out.
    pub(crate) fn tick(&mut self, now: Instant) {
        for call in self.calls.values_mut() {
            call.log_captions_if_due(now);
        }
    }

    /// The port closed, so no tab reaches the host any more.
    pub(crate) fn note_closed(&mut self, now: Instant) {
        for call in self.calls.values_mut() {
            if call.captions.has_news() {
                call.log_captions(now);
            }
            call.log_port_held(false);
        }
        self.log_extension(false);
    }

    /// The log id of the call whose `call_started` this port saw for `session_id`.
    pub(crate) fn log_id_of(&self, session_id: &str) -> Option<&str> {
        self.session_calls.get(session_id).map(String::as_str)
    }

    fn call_mut(&mut self, session_id: &str) -> Option<&mut Call> {
        let log_id = self.session_calls.get(session_id)?;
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
