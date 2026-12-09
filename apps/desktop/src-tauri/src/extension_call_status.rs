//! Publishes the open Meet calls for the Chrome extension. The native host is another process, so
//! the app writes what the detector feed says into a file in the data folder, and the host reads
//! it and sends `call_status` (protocol 11). The feed owns the call state: this module keeps none
//! and rebuilds the file from `DetectorFeed::snapshot` at each change and every
//! `REPUBLISH_EVERY`, which is the heartbeat that keeps the extension's tab video running.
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

/// The extension stops tab video after 10 s without a status, and the host repeats the last file
/// every 5 s while a call wants video, so the file must not age past the host's 15 s limit.
const REPUBLISH_EVERY: Duration = Duration::from_secs(5);

/// The caption problems the popup lists per call.
const KEPT_PROBLEMS: usize = 3;

/// Runs until the app exits.
pub async fn run(app: AppHandle, feed: DetectorFeed) {
    let mut outputs = feed.subscribe();
    let mut republish = tokio::time::interval(REPUBLISH_EVERY);
    loop {
        tokio::select! {
            _ = republish.tick() => {}
            output = outputs.recv() => match output {
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            },
        }
        publish(&app, &feed);
    }
}

fn publish(app: &AppHandle, feed: &DetectorFeed) {
    let state = app.state::<DesktopState>();
    let zone = state.settings().time_zone.shown();
    let calls = feed
        .calls()
        .iter()
        .filter_map(|key| feed.snapshot(key))
        .filter_map(|snapshot| published_call(&snapshot, &zone))
        .collect();
    if let Err(error) = publish_call_status(state.dirs().data_dir(), &PublishedCalls { calls }) {
        crate::log::debug(
            "extension_call_status_write",
            &format!("the extension call status did not write: {}", error.kind()),
        );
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
    let (state, problem) = match snapshot.caption_state {
        CaptionState::Waiting => (StatusWord::Waiting, None),
        CaptionState::Recording => (StatusWord::Recording, None),
        CaptionState::Problem(problem) => (StatusWord::Problem, Some(problem)),
        CaptionState::Stopped => (StatusWord::Stopped, None),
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
        reason_text: problem.map(|problem| reason_text(problem).to_owned()),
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
            reason_text: reason_text(span.problem).to_owned(),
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

/// What the popup says of a problem. A switch with no default arm: a new problem needs a text.
const fn reason_text(problem: Problem) -> &'static str {
    match problem {
        Problem::MeetCaptionsOff | Problem::HuddleCaptionsOff => "Captions are off in Meet",
        Problem::MeetCaptionsUnavailable => "Meet refuses captions in this call",
        Problem::CaptionParseFailures => "The captions in this call cannot be read",
        Problem::CaptionsSilent => "No captions for a while",
        Problem::NoCaptions => "No captions yet",
        Problem::ExtensionDisconnected => "The extension is not connected to the app",
        Problem::MeetPageAway => "The Meet tab is closed or reloading",
        Problem::HuddleCaptionsUnreadable => "The huddle's captions cannot be read",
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
        | Problem::VideoStreamLost => "The app has a capture problem in this call",
    }
}
