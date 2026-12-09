//! The detector feed's call notices as notifications, in meeting-capture's words. The feed sends
//! each notice once per call, so every notice it sends is shown. A capture problem and the
//! audio's return already have the capture supervisor's own notifications (`capture::notices`),
//! so of the feed's capture notices only the video's return is shown: the supervisor reports no
//! return of the video. A reader that falls behind the feed loses notices; it then reads the
//! feed's snapshots and shows each caption problem the feed noticed that it has not shown.

use std::collections::VecDeque;
use std::sync::Arc;

use lifefs_detectors::{
    CallLogId, CallNotice, CallPhase, CallPlatform, CaptionState, HostOutput, Layer, Notice,
    Problem, SpanEnd, TraceKey,
};
use tauri::{AppHandle, Manager as _};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::watch;
use unicode_segmentation::UnicodeSegmentation as _;

use super::{CAPTURE_ALERT_ID, NoteAlert};
use crate::capture::CaptureDriver;
use crate::detectors::DetectorFeed;
use crate::live_calls::{LiveCalls, LiveCallsRead};

/// meeting-capture's cut, so a long Meet title still leaves the heading's end in view.
const TITLE_GRAPHEMES: usize = 40;
/// Titles of calls that left the live list stay this many calls, so the "no captions" notice
/// at a call's end still names it.
const KEPT_TITLES: usize = 64;
/// Calls up to this many keep their shown caption problems, so the list stays small for the
/// app's whole run.
const KEPT_TOLD_TROUBLES: usize = 64;

/// Who tells the user about one notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CallAlert {
    Captions(CaptionAlert),
    /// The capture's notices own the video's words.
    VideoBack,
    /// The capture supervisor's own notification covers it.
    ToldBySupervisor,
}

impl CallAlert {
    fn of(notice: Notice) -> Self {
        match notice {
            Notice::Recording => Self::Captions(CaptionAlert::Recording),
            Notice::CaptionTrouble(problem) => Self::Captions(CaptionAlert::Trouble(problem)),
            Notice::RecordingAgain => Self::Captions(CaptionAlert::RecordingAgain),
            Notice::NoTranscript => Self::Captions(CaptionAlert::NoCaptions),
            Notice::CaptureBack(problem) if problem.layer() == Layer::Video => Self::VideoBack,
            Notice::CaptureTrouble(_) | Notice::CaptureBack(_) => Self::ToldBySupervisor,
        }
    }
}

/// What a call's captions tell the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptionAlert {
    Recording,
    Trouble(Problem),
    RecordingAgain,
    NoCaptions,
}

impl CaptionAlert {
    /// The `notice.kind` of the line that says the user was told.
    const fn kind(self) -> &'static str {
        match self {
            Self::Recording => "call.recording",
            Self::Trouble(_) => "call.caption_trouble",
            Self::RecordingAgain => "call.recording_again",
            Self::NoCaptions => "call.no_captions",
        }
    }

    fn note(self, platform: Option<CallPlatform>, call_title: Option<&str>) -> NoteAlert {
        let name = call_name(platform, call_title);
        let source = match platform {
            Some(CallPlatform::Meet) => "the Meet call",
            Some(CallPlatform::SlackHuddle) => "the Slack huddle",
            None => "the call",
        };
        let (title, body) = match self {
            Self::Recording => (
                format!("Recording {name}"),
                format!("Captions arrive from {source}."),
            ),
            Self::Trouble(problem) => (
                format!("No captions from {name}"),
                format!(
                    "{}. Audio and video have their own notices.",
                    problem_sentence(problem)
                ),
            ),
            Self::RecordingAgain => (
                format!("Recording again {name}"),
                format!("Captions arrive from {source} again."),
            ),
            Self::NoCaptions => (
                format!("No captions captured for {name}"),
                format!(
                    "{} ended with no caption. Any audio this Mac recorded of it is still \
                     transcribed.",
                    capitalised(source)
                ),
            ),
        };
        NoteAlert {
            title,
            body,
            click_target: CAPTURE_ALERT_ID.to_owned(),
        }
    }
}

/// Starts showing the feed's call notices. Call once, after the feed is in Tauri state.
pub fn start(app: &AppHandle, feed: &DetectorFeed) {
    let notices = feed.subscribe();
    let reads = app.state::<LiveCalls>().subscribe();
    tauri::async_runtime::spawn(follow(app.clone(), feed.clone(), notices, reads));
}

async fn follow(
    app: AppHandle,
    feed: DetectorFeed,
    mut notices: broadcast::Receiver<Arc<HostOutput>>,
    mut reads: watch::Receiver<Arc<LiveCallsRead>>,
) {
    let mut titles = CallTitles::default();
    let mut told = ToldTroubles::default();
    loop {
        tokio::select! {
            output = notices.recv() => match output {
                Ok(output) => {
                    for notice in &output.notices {
                        told.follow(notice);
                        show(&app, &titles, notice);
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    crate::log::warn(
                        "notification.call_notices_lagged",
                        "call notices were dropped before they were shown",
                    );
                    show_missed_troubles(&app, &feed, &titles, &mut told);
                }
                Err(RecvError::Closed) => return,
            },
            changed = reads.changed() => {
                if changed.is_err() {
                    return;
                }
                let read = Arc::clone(&reads.borrow_and_update());
                titles.learn(&app, &read);
            }
        }
    }
}

fn show(app: &AppHandle, titles: &CallTitles, notice: &CallNotice) {
    let log_id = notice.call_id.as_ref().map(CallLogId::as_str);
    match CallAlert::of(notice.notice) {
        CallAlert::ToldBySupervisor => {}
        CallAlert::VideoBack => {
            // Video records only with a driver, and every capture line carries the call's id.
            if let (Some(driver), Some(log_id)) = (app.try_state::<Arc<CaptureDriver>>(), log_id) {
                driver.notify_video_back(log_id);
            }
        }
        CallAlert::Captions(alert) => {
            let call_title = log_id.and_then(|log_id| titles.title_of(log_id));
            let note = alert.note(notice.platform, call_title);
            log_told(alert, log_id.unwrap_or_default());
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                // `send` logs its own failure.
                super::send(&app, note).await.ok();
            });
        }
    }
}

/// "Meet <title>" or "Slack huddle <title>", the title cut to `TITLE_GRAPHEMES`.
fn call_name(platform: Option<CallPlatform>, call_title: Option<&str>) -> String {
    let call_title = shortened(call_title.unwrap_or("call"));
    match platform {
        Some(CallPlatform::Meet) => format!("Meet {call_title}"),
        Some(CallPlatform::SlackHuddle) => format!("Slack huddle {call_title}"),
        None => call_title,
    }
}

fn shortened(text: &str) -> String {
    if text.graphemes(true).count() <= TITLE_GRAPHEMES {
        return text.to_owned();
    }
    let kept: String = text
        .graphemes(true)
        .take(TITLE_GRAPHEMES.saturating_sub(1))
        .collect();
    format!("{}…", kept.trim_end())
}

/// What the user reads about `problem`, as the start of a sentence. The detectors give one text
/// per problem; the notifications and the extension popup show it this way.
pub fn problem_sentence(problem: Problem) -> String {
    capitalised(problem.describe())
}

fn capitalised(text: &str) -> String {
    let mut characters = text.chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    })
}

// Never the title: titles are meeting names.
fn log_told(alert: CaptionAlert, log_id: &str) {
    tracing::info!(
        notice.kind = alert.kind(),
        call.id = log_id,
        "a call notice reached the user"
    );
}

/// The title of each call by its `call.id`, from the server's live list. A call keeps its title
/// after it leaves the list, so its end can name it.
#[derive(Default)]
struct CallTitles {
    /// `(call.id, title)`, newest last.
    known: VecDeque<(String, String)>,
}

impl CallTitles {
    fn learn(&mut self, app: &AppHandle, read: &LiveCallsRead) {
        let LiveCallsRead::Read {
            calls: Ok(calls), ..
        } = read
        else {
            return;
        };
        // With call audio off there is no driver, and no `call.id` to join a call on.
        let Some(driver) = app.try_state::<Arc<CaptureDriver>>() else {
            return;
        };
        for call in calls {
            let Some(call_title) = &call.title else {
                continue;
            };
            for log_id in driver.call_log_ids(call.source, &call.session_ids) {
                self.keep(log_id, call_title.clone());
            }
        }
    }

    fn keep(&mut self, log_id: String, call_title: String) {
        self.known.retain(|(known_id, _)| *known_id != log_id);
        self.known.push_back((log_id, call_title));
        while self.known.len() > KEPT_TITLES {
            self.known.pop_front();
        }
    }

    fn title_of(&self, log_id: &str) -> Option<&str> {
        self.known
            .iter()
            .rev()
            .find(|(known_id, _)| known_id == log_id)
            .map(|(_, call_title)| call_title.as_str())
    }
}

/// Shows the caption problem of each open call that the feed noticed and this reader has not
/// shown. A call whose captions record again has no outage left to tell.
fn show_missed_troubles(
    app: &AppHandle,
    feed: &DetectorFeed,
    titles: &CallTitles,
    told: &mut ToldTroubles,
) {
    for call in feed.calls() {
        let Some(snapshot) = feed.snapshot(&call) else {
            continue;
        };
        let problem = match (snapshot.phase, snapshot.caption_state) {
            (CallPhase::Open, CaptionState::Problem(problem)) => problem,
            (CallPhase::Open, CaptionState::Recording) => {
                told.forget(&call);
                continue;
            }
            (CallPhase::Open, CaptionState::Waiting | CaptionState::Stopped)
            | (CallPhase::Ended { .. }, _) => continue,
        };
        // The feed tells a problem only once it has lasted; an unnoticed one still may be told.
        let is_noticed = snapshot
            .history
            .iter()
            .any(|span| span.problem == problem && span.end == SpanEnd::Open && span.is_noticed());
        if !is_noticed || told.has_told(&call, problem) {
            continue;
        }
        let notice = CallNotice {
            call,
            call_id: snapshot.call_id,
            platform: snapshot.platform,
            at: jiff::Timestamp::now(),
            notice: Notice::CaptionTrouble(problem),
        };
        told.follow(&notice);
        show(app, titles, &notice);
    }
}

/// The caption problems shown for each call's current outage, newest call last. The feed tells
/// a problem once per outage, and a caption after it ends the outage.
#[derive(Default)]
struct ToldTroubles {
    known: VecDeque<(TraceKey, Vec<Problem>)>,
}

impl ToldTroubles {
    fn follow(&mut self, notice: &CallNotice) {
        match notice.notice {
            Notice::CaptionTrouble(problem) => self.tell(&notice.call, problem),
            Notice::RecordingAgain | Notice::NoTranscript => self.forget(&notice.call),
            Notice::Recording | Notice::CaptureTrouble(_) | Notice::CaptureBack(_) => {}
        }
    }

    fn tell(&mut self, call: &TraceKey, problem: Problem) {
        let mut problems = self
            .known
            .iter()
            .position(|(known, _)| known == call)
            .and_then(|index| self.known.remove(index))
            .map_or_else(Vec::new, |(_, problems)| problems);
        if !problems.contains(&problem) {
            problems.push(problem);
        }
        self.known.push_back((call.clone(), problems));
        while self.known.len() > KEPT_TOLD_TROUBLES {
            self.known.pop_front();
        }
    }

    fn forget(&mut self, call: &TraceKey) {
        self.known.retain(|(known, _)| known != call);
    }

    fn has_told(&self, call: &TraceKey, problem: Problem) -> bool {
        self.known
            .iter()
            .any(|(known, problems)| known == call && problems.contains(&problem))
    }
}
