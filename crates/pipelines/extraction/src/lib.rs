//! Meeting notes from a transcript: a summary, decisions, action items, open questions, the
//! owner's commitments and caption fixes, each item citing the transcript by quote. Ported from
//! meeting-capture F13 (`crates/pipeline/src/extraction/`, mc `9ea7e3a`).
//!
//! [`extract`] is the one entry. It sends the transcript through an [`AgentRunner`], checks
//! every quote against the transcript, and sends the errors back for at most
//! [`MAX_REPAIR_TURNS`] repair turns. It never fails: a reply that never fits, a truncated
//! reply or a runner failure is an [`ExtractionOutcome::Partial`], so the note still gets
//! written with the transcript only (decision 18).

mod notes;
mod prompt;
mod quotes;
mod reply;
mod run;
mod standing;
mod stored;
mod words;

use lifefs_agents::{Failure, RunnerKind};
use lifefs_core::{ClosedSet, FailureKind, UnknownVariant};
use serde::{Deserialize, Serialize};
use strum::{EnumString, IntoStaticStr, VariantArray};

pub use notes::{
    ActionItem, CaptionFix, CheckedCitation, CheckedNotes, Citation, CitationVerdict, Commitment,
    CommitmentStrength, Decision, MeetingNotes, OpenQuestion,
};
pub use prompt::{CallContext, Prompt};
pub use quotes::{QuoteCheck, QuoteVerdict, check_quotes};
pub use reply::judge_saved_reply;
pub use run::extract;
pub use standing::{StandingNotes, standing_notes};
pub use stored::{
    StoredExtraction, StoredExtractionError, StoredOutcome, TranscriptRead, latest,
    latest_complete, save, unhashed_complete,
};

/// The version of the system prompt, the envelope and the reply schema. Stored with each
/// extraction. Raise it when any of the three changes.
pub const PROMPT_VERSION: &str = PromptVersion::Notes1.as_str();

/// The prompt versions this build knows. Each prompt numbers the transcript lines its own way,
/// and a stored citation's segment id means a line only under its run's numbering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, VariantArray)]
pub(crate) enum PromptVersion {
    /// Numbers the transcript's segments from 1, empty ones included.
    Notes1,
}

impl PromptVersion {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Notes1 => "notes-1",
        }
    }

    /// `None` for a version this build does not know, such as one a newer build stored.
    pub(crate) fn parse(stored: &str) -> Option<Self> {
        Self::VARIANTS
            .iter()
            .copied()
            .find(|version| version.as_str() == stored)
    }
}

/// Repair turns after the first reply. Two fixed every bad reply in mc's testing; more only
/// burns plan usage.
pub const MAX_REPAIR_TURNS: u8 = 2;

/// One extraction run: what ran, and what came of it.
#[derive(Debug, Clone)]
pub struct ExtractionRun {
    pub prompt_version: &'static str,
    pub runner: RunnerKind,
    pub model: String,
    /// Repair turns sent, from 0 to [`MAX_REPAIR_TURNS`].
    pub repair_turns: u8,
    pub outcome: ExtractionOutcome,
}

#[derive(Debug, Clone)]
pub enum ExtractionOutcome {
    /// Notes with every kept quote found in the transcript.
    Complete(Extraction),
    /// No notes. The note is written with the transcript only and `status: partial`, and the
    /// job fails with [`ExtractionFailure::failure_kind`] (decision 18).
    Partial(ExtractionFailure),
    /// The transcript has no spoken line, so no model call was made.
    Empty,
}

/// The accepted reply after the quote check.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Extraction {
    pub notes: CheckedNotes,
    /// The verdict on every citation of the accepted reply, failed ones included.
    pub quote_checks: Vec<QuoteCheck>,
    /// Items dropped because none of their quotes was found.
    pub dropped_item_count: usize,
    /// Caption fixes the last turn dropped for breaking a rule.
    pub dropped_caption_fix_count: usize,
}

impl Extraction {
    /// Quotes per verdict, in the order exact, neighbour, fuzzy, moved, failed.
    #[must_use]
    pub fn verdict_counts(&self) -> VerdictCounts {
        let mut counts = VerdictCounts::default();
        for check in &self.quote_checks {
            match check.verdict {
                QuoteVerdict::Exact { .. } => counts.exact += 1,
                QuoteVerdict::Neighbour { .. } => counts.neighbour += 1,
                QuoteVerdict::Fuzzy { .. } => counts.fuzzy += 1,
                QuoteVerdict::Moved { .. } => counts.moved += 1,
                QuoteVerdict::Failed => counts.failed += 1,
            }
        }
        counts
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VerdictCounts {
    pub exact: usize,
    pub neighbour: usize,
    pub fuzzy: usize,
    pub moved: usize,
    pub failed: usize,
}

/// Why an extraction gave no notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ExtractionFailure {
    /// The runner reported that the model stopped at its output limit. Judged from the
    /// runner's finish reason, never from the reply text.
    #[error("the reply stopped at the output limit")]
    Truncated,
    /// The runner failed for another reason.
    #[error(transparent)]
    Runner(Failure),
    /// The last reply still broke the rules, or most of its items cited quotes not in the
    /// transcript.
    #[error("the reply still broke {error_count} rules after the repair turns")]
    ReplyRejected { error_count: usize },
}

impl ExtractionFailure {
    pub(crate) fn from_runner(failure: Failure) -> Self {
        match failure {
            Failure::Truncated => Self::Truncated,
            Failure::NotInstalled
            | Failure::Environment(_)
            | Failure::SignIn
            | Failure::RateLimit
            | Failure::Unavailable
            | Failure::Exited
            | Failure::Timeout
            | Failure::TurnTimeout
            | Failure::InvalidReply
            | Failure::Rejected => Self::Runner(failure),
        }
    }

    /// The value of the `error.kind` log field and the stored failure code.
    #[must_use]
    pub fn code(self) -> &'static str {
        FailureCode::of(self).as_str()
    }

    /// How the extraction job fails. A truncated reply fails the same way on every retry, so it
    /// needs a code change (chunking); the user fixes a missing or signed-out CLI.
    #[must_use]
    pub const fn failure_kind(self) -> FailureKind {
        match self {
            Self::Truncated | Self::Runner(Failure::Truncated) => FailureKind::NeedsCodeFix,
            Self::Runner(
                Failure::NotInstalled
                | Failure::Environment(_)
                | Failure::SignIn
                | Failure::Rejected,
            ) => FailureKind::NeedsUser,
            Self::Runner(
                Failure::RateLimit
                | Failure::Unavailable
                | Failure::Exited
                | Failure::Timeout
                | Failure::TurnTimeout
                | Failure::InvalidReply,
            )
            | Self::ReplyRejected { .. } => FailureKind::Transient,
        }
    }
}

/// Why an extraction gave no notes, as stored. A truncated reply has one code whether the
/// runner or the extraction noticed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, EnumString, IntoStaticStr, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum FailureCode {
    Truncated,
    ReplyRejected,
    NotInstalled,
    Environment,
    SignIn,
    RateLimit,
    Unavailable,
    Exited,
    Timeout,
    TurnTimeout,
    InvalidReply,
    Rejected,
}

impl ClosedSet for FailureCode {
    const FIELD: &'static str = "extractions.failure_code";
}

impl FailureCode {
    #[must_use]
    pub(crate) const fn of(failure: ExtractionFailure) -> Self {
        match failure {
            ExtractionFailure::Truncated | ExtractionFailure::Runner(Failure::Truncated) => {
                Self::Truncated
            }
            ExtractionFailure::ReplyRejected { .. } => Self::ReplyRejected,
            ExtractionFailure::Runner(Failure::NotInstalled) => Self::NotInstalled,
            ExtractionFailure::Runner(Failure::Environment(_)) => Self::Environment,
            ExtractionFailure::Runner(Failure::SignIn) => Self::SignIn,
            ExtractionFailure::Runner(Failure::RateLimit) => Self::RateLimit,
            ExtractionFailure::Runner(Failure::Unavailable) => Self::Unavailable,
            ExtractionFailure::Runner(Failure::Exited) => Self::Exited,
            ExtractionFailure::Runner(Failure::Timeout) => Self::Timeout,
            ExtractionFailure::Runner(Failure::TurnTimeout) => Self::TurnTimeout,
            ExtractionFailure::Runner(Failure::InvalidReply) => Self::InvalidReply,
            ExtractionFailure::Runner(Failure::Rejected) => Self::Rejected,
        }
    }
}
