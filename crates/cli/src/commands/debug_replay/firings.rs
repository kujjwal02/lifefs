//! What a replay says each call raised, and what the saved lines say the app logged live.

use jiff::{SignedDuration, Timestamp};
use lifefs_detectors::{CallNotice, Change, Edge, Layer, Notice, Problem, TraceKey};
use serde_json::Value;
use telemetry::parsed::{Entry, Line};

const CALL_PROBLEM: &str = "call.problem";
const CALL_PROBLEM_NOTICED: &str = "call.problem_noticed";
const CALL_RECOVERED: &str = "call.recovered";
const PROBLEM_CODE_KEY: &str = "error.type";

/// A logged line and a replayed firing are the same firing when this close.
const SAME_FIRING_WITHIN: SignedDuration = SignedDuration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FiringKind {
    Raised,
    Noticed,
    Cleared,
}

impl FiringKind {
    pub(super) fn word(self) -> &'static str {
        match self {
            Self::Raised => "raised",
            Self::Noticed => "notice",
            Self::Cleared => "cleared",
        }
    }

    fn of_event(event: &str) -> Option<Self> {
        match event {
            CALL_PROBLEM => Some(Self::Raised),
            CALL_PROBLEM_NOTICED => Some(Self::Noticed),
            CALL_RECOVERED => Some(Self::Cleared),
            _other => None,
        }
    }
}

/// One firing the app logged in the bundle.
#[derive(Debug)]
pub(super) struct LoggedFiring {
    pub kind: FiringKind,
    /// `None` when the line names no problem code.
    pub problem_code: Option<String>,
    pub at: Timestamp,
    pub is_matched: bool,
}

/// The firing a bundle line logs, with its call.
pub(super) fn logged_firing_of(line: &Line) -> Option<(TraceKey, LoggedFiring)> {
    let Entry::Log(entry) = &line.entry else {
        return None;
    };
    let kind = entry.event_name().and_then(FiringKind::of_event)?;
    let trace = entry.trace_id.as_deref()?;
    Some((
        TraceKey::new(trace),
        LoggedFiring {
            kind,
            problem_code: entry
                .attributes
                .get(PROBLEM_CODE_KEY)
                .and_then(Value::as_str)
                .map(str::to_owned),
            at: line.at,
            is_matched: false,
        },
    ))
}

/// One firing of the replayed detectors.
pub(super) struct Firing {
    pub at: Timestamp,
    pub kind: FiringKind,
    pub problem: Problem,
    /// The line or deadline that changed the verdict, and when. A notice has none.
    pub evidence: Option<(&'static str, Timestamp)>,
    pub is_logged: bool,
}

/// `call`'s firings in time order, each marked when the bundle holds a matching logged line.
pub(super) fn firings_of(
    call: &TraceKey,
    edges: &[Edge],
    notices: &[CallNotice],
    logged: &mut [LoggedFiring],
) -> Vec<Firing> {
    let mut firings = Vec::new();
    for edge in edges.iter().filter(|edge| edge.call == *call) {
        let evidence = Some((edge.evidence.line, edge.evidence.at));
        let mut push = |kind, problem| {
            firings.push(Firing {
                at: edge.at,
                kind,
                problem,
                evidence,
                is_logged: false,
            });
        };
        match edge.change {
            Change::Raised(problem) => push(FiringKind::Raised, problem),
            Change::Changed { from, to } => {
                push(FiringKind::Cleared, from);
                push(FiringKind::Raised, to);
            }
            Change::Cleared(problem) => push(FiringKind::Cleared, problem),
        }
    }
    for notice in notices.iter().filter(|notice| notice.call == *call) {
        let problem = match notice.notice {
            Notice::CaptionTrouble(problem) | Notice::CaptureTrouble(problem) => problem,
            Notice::Recording
            | Notice::RecordingAgain
            | Notice::NoTranscript
            | Notice::CaptureBack(_) => continue,
        };
        firings.push(Firing {
            at: notice.at,
            kind: FiringKind::Noticed,
            problem,
            evidence: None,
            is_logged: false,
        });
    }
    firings.sort_by_key(|firing| firing.at);
    for firing in &mut firings {
        let twin = logged.iter_mut().find(|line| {
            !line.is_matched
                && line.kind == firing.kind
                && line
                    .problem_code
                    .as_deref()
                    .is_none_or(|code| code == firing.problem.code())
                && line.at.duration_since(firing.at).abs() <= SAME_FIRING_WITHIN
        });
        if let Some(twin) = twin {
            twin.is_matched = true;
            firing.is_logged = true;
        }
    }
    firings
}

/// The layer's code, as the verdict names it.
pub(super) fn layer_code(layer: Layer) -> &'static str {
    match layer {
        Layer::AudioHelper => "audio_helper",
        Layer::Video => "video",
        Layer::AudioRemote => "audio_remote",
        Layer::AudioMic => "audio_mic",
        Layer::Extension => "extension",
        Layer::MeetPage => "meet_page",
        Layer::MeetCaptions => "meet_captions",
        Layer::CaptionDecoder => "caption_decoder",
        Layer::HuddleReader => "huddle_reader",
        Layer::Captions => "captions",
    }
}
