//! Publishes the open Meet calls for the Chrome extension. The native host is another process, so
//! the app writes what the detector feed says into a file in the data folder, and the host reads
//! it and sends `call_status` (protocol 11). The feed owns the call state: this module rebuilds
//! the calls from `DetectorFeed::snapshot` at each feed output, at each change of `MacCalls`, and
//! every `REPUBLISH_EVERY`, and keeps only the calls it last wrote. The feed sends an output when
//! a call opens, so a new call reaches the file within one detector tick of its start. The file
//! is written when the calls differ from those last written, and `REPUBLISH_EVERY` after the last
//! write while a call is published: that heartbeat keeps the extension's tab video running. With
//! no call in the file and none live on this Mac the heartbeat is off, so an idle app wakes only
//! on feed outputs and call changes.
//! Behaviour from meeting-capture `crates/app/src/browser_calls.rs:727-760` at 9ea7e3a.

use std::time::Duration;

use jiff::Timestamp;
use lifefs_detectors::{
    CallPhase, CallPlatform, CallSnapshot, CaptionFlow, CaptionSource, CaptionSourceReport,
    CaptionState, Problem, ProblemSpan,
};
use lifefs_native_host::{
    CaptionSourceWord, ProblemStatus, PublishedCall, PublishedCalls, StatusWord,
    publish_call_status,
};
use lifefs_settings::ServerZone;
use tauri::{AppHandle, Manager as _};
use tokio::sync::broadcast::error::RecvError;

use crate::DesktopState;
use crate::detectors::DetectorFeed;
use crate::mac_calls::{CallPresence, MacCallsFollower};
use crate::notifications::call_notices::problem_sentence;

/// The extension stops tab video after 10 s without a status, and the host repeats the last file
/// every 5 s while a call wants video, so the file must not age past the host's 15 s limit.
const REPUBLISH_EVERY: Duration = Duration::from_secs(5);

/// The caption problems the popup lists per call.
const KEPT_PROBLEMS: usize = 3;

/// What the file holds, as far as this process knows.
enum Written {
    /// Nothing written since the app started: the file may hold a previous run's calls.
    Unknown,
    Calls(PublishedCalls),
}

/// Runs until the app exits.
pub async fn run(app: AppHandle, feed: DetectorFeed, mut mac_calls: MacCallsFollower) {
    let mut outputs = feed.subscribe();
    let mut republish = tokio::time::interval(REPUBLISH_EVERY);
    // A heartbeat that was off for an hour owes no burst of missed ticks.
    republish.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut written = Written::Unknown;
    let mut presence = mac_calls.presence();
    let mut heartbeat = heartbeat_of(&written, presence);
    loop {
        let wake = tokio::select! {
            _ = republish.tick(), if heartbeat == Heartbeat::Armed => Wake::Heartbeat,
            output = outputs.recv() => match output {
                Ok(_) | Err(RecvError::Lagged(_)) => Wake::Change,
                Err(RecvError::Closed) => return,
            },
            now = mac_calls.changed() => {
                presence = now;
                Wake::Change
            }
        };
        let published = published_calls(&app, &feed);
        if is_write_due(&written, &published, wake) {
            written = write(&app, published);
            // The heartbeat counts from the last write, so a write on a change defers it.
            republish.reset();
        }
        let next_heartbeat = heartbeat_of(&written, presence);
        if (heartbeat, next_heartbeat) == (Heartbeat::Off, Heartbeat::Armed) {
            // Counted from now, so the first beat waits a full interval.
            republish.reset();
        }
        heartbeat = next_heartbeat;
    }
}

/// Whether the loop wakes every `REPUBLISH_EVERY`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Heartbeat {
    Armed,
    Off,
}

/// The heartbeat runs while the file holds calls, which age out at the host, while the file is
/// unknown, so a failed write is retried, and while a call is live on this Mac, so a call the
/// feed has not opened yet still reaches the file within `REPUBLISH_EVERY`.
fn heartbeat_of(written: &Written, presence: CallPresence) -> Heartbeat {
    match (written, presence) {
        (Written::Calls(calls), CallPresence::NoCall) if calls.calls.is_empty() => Heartbeat::Off,
        (Written::Unknown | Written::Calls(_), CallPresence::NoCall | CallPresence::CallLive) => {
            Heartbeat::Armed
        }
    }
}

/// What woke the loop.
#[derive(Clone, Copy)]
enum Wake {
    /// `REPUBLISH_EVERY` passed since the last write.
    Heartbeat,
    /// A feed output, or a call that opened or ended on this Mac.
    Change,
}

fn published_calls(app: &AppHandle, feed: &DetectorFeed) -> PublishedCalls {
    let snapshots: Vec<CallSnapshot> = feed
        .calls()
        .iter()
        .filter_map(|key| feed.snapshot(key))
        .collect();
    // The settings read clones every setting; with no call there is no time to show.
    if snapshots.is_empty() {
        return PublishedCalls { calls: Vec::new() };
    }
    let zone = app.state::<DesktopState>().settings().time_zone.shown();
    let calls = snapshots
        .iter()
        .filter_map(|snapshot| published_call(snapshot, &zone))
        .collect();
    PublishedCalls { calls }
}

/// A change is due at once. The same calls are due again at the heartbeat, and only while there
/// are any: the host reads a file older than its limit as no calls, so the extension would stop
/// the tab video and the popup would lose a stopped call. An empty file reads the same at any
/// age.
fn is_write_due(written: &Written, published: &PublishedCalls, wake: Wake) -> bool {
    match (written, wake) {
        (Written::Unknown, Wake::Heartbeat | Wake::Change) => true,
        (Written::Calls(calls), Wake::Heartbeat) => {
            calls != published || !published.calls.is_empty()
        }
        (Written::Calls(calls), Wake::Change) => calls != published,
    }
}

/// A failed write leaves the file unknown, so the next pass writes again.
fn write(app: &AppHandle, published: PublishedCalls) -> Written {
    let state = app.state::<DesktopState>();
    match publish_call_status(state.dirs().data_dir(), &published) {
        Ok(()) => Written::Calls(published),
        Err(error) => {
            crate::log::debug(
                "extension_call_status_write",
                &format!("the extension call status did not write: {}", error.kind()),
            );
            Written::Unknown
        }
    }
}

/// The call as the popup shows it, or `None` for a call the extension has no tab for.
fn published_call(snapshot: &CallSnapshot, zone: &ServerZone) -> Option<PublishedCall> {
    match (snapshot.platform, snapshot.phase) {
        (Some(CallPlatform::Meet), CallPhase::Open) => {}
        (Some(CallPlatform::Meet), CallPhase::Ended { .. })
        | (Some(CallPlatform::SlackHuddle) | None, _) => return None,
    }
    let call_id = snapshot.call_id.as_ref()?.as_str().to_owned();
    let (state, problem, reason_text) = match snapshot.caption_state {
        CaptionState::Waiting => (StatusWord::Waiting, None, "Waiting for captions".to_owned()),
        CaptionState::Recording => (StatusWord::Recording, None, "Recording captions".to_owned()),
        CaptionState::Problem(problem) => (
            StatusWord::Problem,
            Some(problem),
            problem_sentence(problem),
        ),
        CaptionState::Stopped => (StatusWord::Stopped, None, "Stopped".to_owned()),
    };
    let last_caption_at = match snapshot.caption_flow {
        CaptionFlow::Silent => None,
        CaptionFlow::Waiting { last_at } | CaptionFlow::Recording { last_at } => Some(last_at),
    };
    Some(PublishedCall {
        call_id,
        // The detectors read no title; the extension keeps the one its tab reports.
        title: None,
        state,
        reason: problem.map(|problem| problem.code().to_owned()),
        reason_text,
        started_at: snapshot.opened_at.to_string(),
        started_at_label: zone.clock(snapshot.opened_at),
        recording_since_label: Some(zone.clock(snapshot.opened_at)),
        caption_count: snapshot.caption_count,
        last_caption_at: last_caption_at.map(|at: Timestamp| at.to_string()),
        caption_source: match snapshot.caption_source {
            CaptionSourceReport::Unreported => None,
            CaptionSourceReport::Reported(CaptionSource::Channel) => {
                Some(CaptionSourceWord::Channel)
            }
            CaptionSourceReport::Reported(CaptionSource::Dom) => Some(CaptionSourceWord::Dom),
            CaptionSourceReport::Reported(CaptionSource::Neither) => Some(CaptionSourceWord::None),
        },
        problems: recent_problems(&snapshot.history, zone),
        // The app records the open call, and the extension takes its tab only while the user has
        // not stopped it.
        is_video_wanted: state != StatusWord::Stopped,
    })
}

fn recent_problems(history: &[ProblemSpan], zone: &ServerZone) -> Vec<ProblemStatus> {
    let mut caption_spans: Vec<&ProblemSpan> = history
        .iter()
        .filter(|span| !is_capture_problem(span.problem))
        .collect();
    caption_spans.sort_by_key(|span| span.raised_at);
    let skipped = caption_spans.len().saturating_sub(KEPT_PROBLEMS);
    caption_spans
        .into_iter()
        .skip(skipped)
        .map(|span| ProblemStatus {
            reason: span.problem.code().to_owned(),
            reason_text: problem_sentence(span.problem),
            at: span.raised_at.to_string(),
            at_label: zone.clock(span.raised_at),
        })
        .collect()
}

/// Capture problems belong to the app's own alerts. The popup lists only what the user can fix in
/// the browser.
const fn is_capture_problem(problem: Problem) -> bool {
    match problem {
        Problem::MicPermissionRefused
        | Problem::MicLost
        | Problem::MicDigitalSilence
        | Problem::AudioCapturePermissionRefused
        | Problem::RemoteLost
        | Problem::RemoteDigitalSilence
        | Problem::AudioHelperDown
        | Problem::AudioNotResumed
        | Problem::ScreenRecordingRefused
        | Problem::VideoHelperDown
        | Problem::VideoStreamLost => true,
        Problem::MeetCaptionsOff
        | Problem::MeetCaptionsUnavailable
        | Problem::CaptionParseFailures
        | Problem::CaptionsSilent
        | Problem::NoCaptions
        | Problem::ExtensionDisconnected
        | Problem::MeetPageAway
        | Problem::HuddleCaptionsOff
        | Problem::HuddleCaptionsUnreadable => false,
    }
}
