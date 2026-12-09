//! One Meet call as this port logs it: the call moments the detectors open and end it with, and
//! its caption count, port hold, pages-away and health lines.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use lifefs_source_meet::HealthSource;

use crate::last_logged::LastLogged;

/// A call whose captions moved on logs `call.captions` at most this often.
const CAPTION_LINE_INTERVAL: Duration = Duration::from_secs(5);

/// What Meet's captions button says, from the tab's health report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptionsShown {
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
pub(crate) struct MeetHealth {
    pub(crate) captions: CaptionsShown,
    pub(crate) source: HealthSource,
    pub(crate) is_caption_frames_failing: bool,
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

pub(crate) struct Call {
    log_id: String,
    health: LastLogged<MeetHealth>,
    is_port_held: LastLogged<bool>,
    is_pages_away: LastLogged<bool>,
    /// Since when every page of the call has been away, while that holds.
    away_since: Option<Instant>,
    captions: CaptionCount,
}

impl Call {
    pub(crate) fn log_id(&self) -> &str {
        &self.log_id
    }

    /// The call is over: a caption count held back goes out, then `call.ended`.
    pub(crate) fn end(mut self, now: Instant) {
        self.log_captions_if_news(now);
        tracing::info!(
            event.name = "call.ended",
            call.id = self.log_id,
            source.kind = "meet",
            "a call moment"
        );
    }

    /// Counts one utterance. A revised caption does not count again.
    pub(crate) fn count_caption(&mut self, device_id: &str, utterance_id: &str, at: Timestamp) {
        let counted = &mut self.captions;
        counted
            .lines_seen
            .insert((device_id.to_owned(), utterance_id.to_owned()));
        counted.last_at = counted.last_at.max(Some(at));
    }

    pub(crate) fn log_captions_if_news(&mut self, now: Instant) {
        if self.captions.has_news() {
            self.log_captions(now);
        }
    }

    /// Whether every page has been away for `limit`, so the call has no tab left to end it.
    pub(crate) fn is_abandoned(&self, now: Instant, limit: Duration) -> bool {
        self.away_since
            .is_some_and(|since| now.saturating_duration_since(since) >= limit)
    }

    /// A call this host sees start: logs `call.started`, which opens the call in the detectors
    /// whether or not the capture driver runs.
    pub(crate) fn start(log_id: String) -> Self {
        tracing::info!(
            event.name = "call.started",
            call.id = log_id,
            source.kind = "meet",
            "a call moment"
        );
        Self {
            log_id,
            health: LastLogged::Never,
            is_port_held: LastLogged::Never,
            is_pages_away: LastLogged::Never,
            away_since: None,
            captions: CaptionCount::default(),
        }
    }

    pub(crate) fn log_port_held(&mut self, is_held: bool) {
        if self.is_port_held.changes_to(is_held) {
            tracing::info!(
                event.name = "meet.port_held",
                call.id = self.log_id,
                meet.is_port_held = is_held,
                "meet port hold changed"
            );
        }
    }

    pub(crate) fn log_pages_away(&mut self, is_away: bool, now: Instant) {
        match (is_away, self.away_since) {
            (true, None) => self.away_since = Some(now),
            (false, _) => self.away_since = None,
            (true, Some(_)) => {}
        }
        if self.is_pages_away.changes_to(is_away) {
            tracing::info!(
                event.name = "meet.pages_away",
                call.id = self.log_id,
                meet.is_pages_away = is_away,
                "meet pages away changed"
            );
        }
    }

    pub(crate) fn log_health(&mut self, health: MeetHealth) {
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

    pub(crate) fn log_captions_if_due(&mut self, now: Instant) {
        if self.captions.has_news() && self.captions.is_due(now) {
            self.log_captions(now);
        }
    }
}
