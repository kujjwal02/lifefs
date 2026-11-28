//! `GET /meetings/{meeting_id}/notes`: the meeting's extracted notes, each citation pointing at a
//! transcript line by `seq`. The rendered vault note is [`super::notes`].

use axum::Json;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use jiff::Timestamp;
use lifefs_core::MeetingId;
use lifefs_extraction::{
    CheckedCitation, CheckedNotes, CitationVerdict, CommitmentStrength, Extraction, FailureCode,
    StandingNotes,
};
use serde::Serialize;
use utoipa::ToSchema;

use super::meetings::{MeetingKey, library_failure, meeting_id, no_such_meeting};
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct NotesView {
    #[schema(value_type = String, format = Uuid)]
    pub meeting_id: MeetingId,
    pub state: NotesState,
}

/// `made_at` is when the extraction run was recorded.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NotesState {
    /// No extraction run yet. One is due, so a client polls.
    Pending,
    /// No extraction run will come until the reason changes, so a client stops polling.
    WillNotExtract { reason: NoExtractionReason },
    Ready {
        made_at: Timestamp,
        notes: NotesBody,
        quotes: QuoteTally,
    },
    /// Its citations are left out: their segment ids index an older transcript.
    Outdated {
        made_at: Timestamp,
        notes: NotesBody,
    },
    /// The transcript has no spoken line, so no notes were made.
    Empty { made_at: Timestamp },
    /// The run gave no notes.
    Partial {
        made_at: Timestamp,
        failure: NotesFailure,
    },
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct NotesBody {
    pub summary: String,
    pub my_commitments: Vec<CommitmentView>,
    pub action_items: Vec<ActionItemView>,
    pub decisions: Vec<DecisionView>,
    pub open_questions: Vec<OpenQuestionView>,
    pub caption_fixes: Vec<CaptionFixView>,
}

/// What the owner said they would do.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CommitmentView {
    pub task: String,
    #[schema(required = true)]
    pub recipient: Option<String>,
    /// The deadline as spoken.
    #[schema(required = true)]
    pub due: Option<String>,
    pub strength: CommitmentStrengthView,
    pub cites: Vec<CiteView>,
}

// `CommitmentStrengthView`, `CiteVerdict` and `NotesFailure` copy enums of lifefs-extraction.
// That crate has no utoipa, and these names are the API's contract, apart from the stored ones.
// The mappings below match every variant with no wildcard, so a new variant there fails to
// compile here until the API names it.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CommitmentStrengthView {
    Committed,
    Hedged,
    Aspirational,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ActionItemView {
    pub task: String,
    #[schema(required = true)]
    pub owner: Option<String>,
    /// The deadline as spoken.
    #[schema(required = true)]
    pub due: Option<String>,
    pub cites: Vec<CiteView>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DecisionView {
    pub decision: String,
    pub cites: Vec<CiteView>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct OpenQuestionView {
    pub question: String,
    pub cites: Vec<CiteView>,
}

/// Captioned words that look misheard, with what the speaker most likely said.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CaptionFixView {
    pub heard: String,
    pub likely: String,
    /// A guess from little evidence.
    pub is_unsure: bool,
    pub cites: Vec<CiteView>,
}

/// One checked quote and the transcript line that holds it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CiteView {
    /// The line's `seq` in `GET /meetings/{meeting_id}/transcript`.
    pub seq: u32,
    /// The line's start from the start of the call.
    pub start_ms: u64,
    pub quote: String,
    pub verdict: CiteVerdict,
}

/// Where the quote was found: the cited line, the line beside it, mostly in either, or
/// elsewhere in the call.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CiteVerdict {
    Exact,
    Neighbour,
    Fuzzy,
    Moved,
}

/// Quotes per verdict over the accepted reply, failed ones included, and the items dropped
/// because none of their quotes was found.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
pub struct QuoteTally {
    pub exact: u32,
    pub neighbour: u32,
    pub fuzzy: u32,
    pub moved: u32,
    pub failed: u32,
    pub dropped_item_count: u32,
}

/// Why no extraction run will come.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NoExtractionReason {
    /// The transcript is too short for a note.
    CallTooShort,
    /// Settings name no model (`llm.provider`).
    ExtractionOff,
}

/// Why the run gave no notes.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotesFailure {
    Truncated,
    ReplyRejected,
    NotInstalled,
    Environment,
    SignIn,
    RateLimit,
    Unavailable,
    Exited,
    Timeout,
    InvalidReply,
    Rejected,
}

/// The meeting's extracted notes. Citations point at lines of the current transcript; notes
/// made from an older transcript come without them.
#[utoipa::path(
    get,
    path = "/meetings/{meeting_id}/notes",
    tag = "meetings",
    security(("bearer" = [])),
    params(MeetingKey),
    responses(
        (status = 200, description = "The meeting's notes", body = NotesView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token lacks the scope", body = ApiError),
        (status = 404, description = "No such meeting", body = ApiError),
        (status = 422, description = "A parameter is invalid", body = ApiError),
        (status = 500, description = "The settings could not be read", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn get_meeting_notes(
    State(app): State<AppState>,
    path: Result<Path<MeetingKey>, PathRejection>,
) -> Result<Json<NotesView>, ApiError> {
    let meeting = meeting_id(path)?;
    app.library
        .meeting_detail(meeting)
        .await
        .map_err(library_failure)?
        .ok_or_else(no_such_meeting)?;
    let standing = app
        .library
        .standing_notes(meeting)
        .await
        .map_err(library_failure)?;
    Ok(Json(NotesView {
        meeting_id: meeting,
        state: notes_state(&app, standing).await?,
    }))
}

/// A meeting with no run yet gets one only when settings name a model.
async fn pending_state(app: &AppState) -> Result<NotesState, ApiError> {
    let settings =
        app.settings.settings().await.map_err(|_error| {
            ApiError::new(ErrorCode::Internal, "The settings could not be read.")
        })?;
    Ok(match settings.llm.provider {
        Some(_) => NotesState::Pending,
        None => NotesState::WillNotExtract {
            reason: NoExtractionReason::ExtractionOff,
        },
    })
}

async fn notes_state(app: &AppState, standing: StandingNotes) -> Result<NotesState, ApiError> {
    Ok(match standing {
        StandingNotes::None => pending_state(app).await?,
        StandingNotes::CallTooShort => NotesState::WillNotExtract {
            reason: NoExtractionReason::CallTooShort,
        },
        StandingNotes::Current {
            made_at,
            extraction,
        } => NotesState::Ready {
            made_at,
            quotes: quote_tally(&extraction),
            notes: notes_body(extraction.notes, &cite_views),
        },
        // Their segment ids index another transcript, so no line could be named.
        StandingNotes::Outdated { made_at, notes } => NotesState::Outdated {
            made_at,
            notes: notes_body(notes, &|_| Vec::new()),
        },
        StandingNotes::Empty { made_at } => NotesState::Empty { made_at },
        StandingNotes::Partial { made_at, failure } => NotesState::Partial {
            made_at,
            failure: notes_failure(failure),
        },
    })
}

fn notes_body(
    notes: CheckedNotes,
    cites: &dyn Fn(Vec<CheckedCitation>) -> Vec<CiteView>,
) -> NotesBody {
    NotesBody {
        summary: notes.summary,
        my_commitments: notes
            .my_commitments
            .into_iter()
            .map(|commitment| CommitmentView {
                task: commitment.task,
                recipient: commitment.recipient,
                due: commitment.due,
                strength: strength_view(commitment.strength),
                cites: cites(commitment.citations),
            })
            .collect(),
        action_items: notes
            .action_items
            .into_iter()
            .map(|action| ActionItemView {
                task: action.task,
                owner: action.owner,
                due: action.due,
                cites: cites(action.citations),
            })
            .collect(),
        decisions: notes
            .decisions
            .into_iter()
            .map(|decision| DecisionView {
                decision: decision.decision,
                cites: cites(decision.citations),
            })
            .collect(),
        open_questions: notes
            .open_questions
            .into_iter()
            .map(|question| OpenQuestionView {
                question: question.question,
                cites: cites(question.citations),
            })
            .collect(),
        caption_fixes: notes
            .caption_fixes
            .into_iter()
            .map(|fix| CaptionFixView {
                heard: fix.heard,
                likely: fix.likely,
                is_unsure: fix.is_unsure,
                cites: cites(fix.citations),
            })
            .collect(),
    }
}

/// Only for notes made from the current transcript: the citation's segment id indexes it.
fn cite_views(citations: Vec<CheckedCitation>) -> Vec<CiteView> {
    citations.into_iter().filter_map(cite_view).collect()
}

fn cite_view(citation: CheckedCitation) -> Option<CiteView> {
    Some(CiteView {
        seq: citation.transcript_seq()?,
        start_ms: citation.start_ms(),
        verdict: match citation.verdict {
            CitationVerdict::Exact => CiteVerdict::Exact,
            CitationVerdict::Neighbour => CiteVerdict::Neighbour,
            CitationVerdict::Fuzzy => CiteVerdict::Fuzzy,
            CitationVerdict::Moved => CiteVerdict::Moved,
        },
        quote: citation.quote,
    })
}

const fn strength_view(strength: CommitmentStrength) -> CommitmentStrengthView {
    match strength {
        CommitmentStrength::Committed => CommitmentStrengthView::Committed,
        CommitmentStrength::Hedged => CommitmentStrengthView::Hedged,
        CommitmentStrength::Aspirational => CommitmentStrengthView::Aspirational,
    }
}

fn quote_tally(extraction: &Extraction) -> QuoteTally {
    let counts = extraction.verdict_counts();
    QuoteTally {
        exact: saturating_u32(counts.exact),
        neighbour: saturating_u32(counts.neighbour),
        fuzzy: saturating_u32(counts.fuzzy),
        moved: saturating_u32(counts.moved),
        failed: saturating_u32(counts.failed),
        dropped_item_count: saturating_u32(extraction.dropped_item_count),
    }
}

fn saturating_u32(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

const fn notes_failure(failure: FailureCode) -> NotesFailure {
    match failure {
        FailureCode::Truncated => NotesFailure::Truncated,
        FailureCode::ReplyRejected => NotesFailure::ReplyRejected,
        FailureCode::NotInstalled => NotesFailure::NotInstalled,
        FailureCode::Environment => NotesFailure::Environment,
        FailureCode::SignIn => NotesFailure::SignIn,
        FailureCode::RateLimit => NotesFailure::RateLimit,
        FailureCode::Unavailable => NotesFailure::Unavailable,
        FailureCode::Exited => NotesFailure::Exited,
        FailureCode::Timeout | FailureCode::TurnTimeout => NotesFailure::Timeout,
        FailureCode::InvalidReply => NotesFailure::InvalidReply,
        FailureCode::Rejected => NotesFailure::Rejected,
    }
}
