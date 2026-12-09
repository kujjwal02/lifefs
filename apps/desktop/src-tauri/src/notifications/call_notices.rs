//! The detector feed's call notices as notifications, in meeting-capture's words. The feed sends
//! each notice once per call, so every notice it sends is shown. A capture problem and the
//! audio's return already have the capture supervisor's own notifications (`capture::notices`),
//! so of the feed's capture notices only the video's return is shown: the supervisor reports no
//! return of the video.

use std::collections::VecDeque;
use std::sync::Arc;

use lifefs_detectors::{CallLogId, CallNotice, CallPlatform, HostOutput, Layer, Notice, Problem};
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
                    capitalised(described(problem))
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
    tauri::async_runtime::spawn(follow(app.clone(), notices, reads));
}

async fn follow(
    app: AppHandle,
    mut notices: broadcast::Receiver<Arc<HostOutput>>,
    mut reads: watch::Receiver<Arc<LiveCallsRead>>,
) {
    let mut titles = CallTitles::default();
    loop {
        tokio::select! {
            output = notices.recv() => match output {
                Ok(output) => {
                    for notice in &output.notices {
                        show(&app, &titles, notice);
                    }
                }
                Err(RecvError::Lagged(_)) => crate::log::warn(
                    "notification.call_notices_lagged",
                    "call notices were dropped before they were shown",
                ),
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

fn capitalised(text: &str) -> String {
    let mut characters = text.chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    })
}

/// What the user reads about a problem. The feed raises `CaptionTrouble` for caption problems
/// only; the capture problems keep meeting-capture's words so the match covers the closed list.
const fn described(problem: Problem) -> &'static str {
    match problem {
        Problem::MeetCaptionsOff | Problem::HuddleCaptionsOff => "captions are off",
        Problem::MeetCaptionsUnavailable => "Meet captions unavailable (Google)",
        Problem::CaptionParseFailures => "captions arrive but cannot be read",
        Problem::CaptionsSilent => "no caption for 2 min while captions are on",
        Problem::NoCaptions => "no caption for 2 min",
        Problem::ExtensionDisconnected => "the lifefs extension disconnected",
        Problem::MeetPageAway => "the Meet tab closed or reloaded",
        Problem::HuddleCaptionsUnreadable => "the huddle window cannot be read",
        Problem::MicPermissionRefused => "the Microphone permission is off",
        Problem::MicLost => "your mic is lost",
        Problem::MicDigitalSilence => "your mic records only silence",
        Problem::AudioCapturePermissionRefused => "the System Audio Recording permission is off",
        Problem::RemoteLost => "the call's sound is lost",
        Problem::RemoteDigitalSilence => "the call's sound records only silence",
        Problem::AudioHelperDown => "the audio recorder stopped",
        Problem::AudioNotResumed => "audio did not restart after sleep",
        Problem::ScreenRecordingRefused => "the Screen Recording permission is off",
        Problem::VideoHelperDown => "the video recorder stopped",
        Problem::VideoStreamLost => "the window video stopped",
    }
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
