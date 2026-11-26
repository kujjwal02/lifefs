//! Maps one meeting-capture `meetings` row to the per-step jobs lifefs imports. The importer and
//! the parity oracle both read the row with [`LEGACY_MEETING_COLUMNS`] and call
//! [`job_from_legacy`], so they cannot disagree on the mapping.
//!
//! The row combinations come from mc `crates/jobs/src/state.rs` `Meeting::state`. A combination
//! that neither the live data nor a decision covers is refused with
//! [`LegacyRowError::Unmapped`], so the importer reports it instead of guessing.

use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr};

use crate::{
    ClosedSet, FailureKind, InputRevision, Job, JobKind, JobProgress, PipelineVersion, RetryCounts,
    SourceKind, UnknownVariant, VariantArray, WaitKind,
};

/// The `SELECT` list that fills a [`LegacyMeetingRow`], in field order. Open the database with
/// `file:<path>?mode=ro`.
pub const LEGACY_MEETING_COLUMNS: &str = "id, input_kind, input_revision, finished_step, failure, \
     failure_kind, extraction_error, extraction_attempts, next_extraction_at_ms, \
     extraction_json IS NOT NULL, updated_at";

/// The meeting-capture row id, kept on the lifefs meeting as `legacy_mc_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LegacyMeetingId(i64);

impl LegacyMeetingId {
    #[must_use]
    pub const fn from_i64(raw: i64) -> Self {
        Self(raw)
    }

    #[must_use]
    pub const fn as_i64(self) -> i64 {
        self.0
    }
}

/// The columns of one mc `meetings` row that decide its jobs, as stored. `failure` and
/// `extraction_error` hold error text: they are compared, never logged or copied.
#[derive(Debug, Clone)]
pub struct LegacyMeetingRow {
    pub id: i64,
    pub input_kind: String,
    pub input_revision: i64,
    pub finished_step: String,
    pub failure: Option<String>,
    pub failure_kind: Option<String>,
    pub extraction_error: Option<String>,
    pub extraction_attempts: i64,
    pub next_extraction_at_ms: Option<i64>,
    /// `extraction_json IS NOT NULL`.
    pub has_extraction_json: bool,
    pub updated_at: String,
}

/// One imported job: its pipeline step and the row values to insert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedJob {
    pub kind: JobKind,
    pub progress: JobProgress,
}

/// Everything lifefs imports about one mc row's processing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyMeetingJobs {
    pub legacy_id: LegacyMeetingId,
    pub source_kind: SourceKind,
    pub input_revision: InputRevision,
    /// One job per [`JobKind`], in pipeline order.
    pub jobs: Vec<ImportedJob>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LegacyRowError {
    #[error("mc meeting {id}: {source}")]
    UnknownValue { id: i64, source: UnknownVariant },
    #[error("mc meeting {id}: {field} {reason}")]
    InvalidValue {
        id: i64,
        field: &'static str,
        reason: String,
    },
    /// A column combination that no live row and no decision covers. Names the columns only.
    #[error("mc meeting {id}: no mapping for {combination}")]
    Unmapped { id: i64, combination: &'static str },
}

/// mc's `input_kind` column, limited to the kinds lifefs imports. mc stores one more kind,
/// whose rows lifefs skips (decision 41).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "kebab-case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum LegacyInputKind {
    SlackHuddleLog,
    BrowserCallLog,
}

impl ClosedSet for LegacyInputKind {
    const FIELD: &'static str = "input_kind";
}

impl LegacyInputKind {
    #[must_use]
    pub const fn source_kind(self) -> SourceKind {
        match self {
            LegacyInputKind::SlackHuddleLog => SourceKind::SlackHuddle,
            LegacyInputKind::BrowserCallLog => SourceKind::Meet,
        }
    }
}

/// mc's `finished_step`: the last step a meeting finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "kebab-case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
enum LegacyStep {
    Captured,
    Transcribed,
    Matched,
    Extracted,
    Written,
}

impl ClosedSet for LegacyStep {
    const FIELD: &'static str = "finished_step";
}

/// mc's `failure_kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "kebab-case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
enum LegacyFailureKind {
    Step,
    Extraction,
    NetworkWait,
    Resume,
}

impl ClosedSet for LegacyFailureKind {
    const FIELD: &'static str = "failure_kind";
}

/// The mc step whose finish marks `kind` done.
const fn finished_by(kind: JobKind) -> LegacyStep {
    match kind {
        // mc had no echo pass or caption check job; `MC_STEPS` leaves them out of an import.
        JobKind::Transcribe | JobKind::EchoPass | JobKind::CaptionCheck => LegacyStep::Transcribed,
        JobKind::MatchCalendar => LegacyStep::Matched,
        JobKind::Extract => LegacyStep::Extracted,
        JobKind::RenderNote => LegacyStep::Written,
    }
}

/// The job kinds an mc row maps to: mc's own steps, in its order.
const MC_STEPS: [JobKind; 4] = [
    JobKind::Transcribe,
    JobKind::MatchCalendar,
    JobKind::Extract,
    JobKind::RenderNote,
];

/// Maps one mc row to its per-step jobs. A failed extraction maps to
/// `Failed { kind: Transient, pipeline_version: "mc-0.14.0" }` beside a succeeded render
/// (decisions 24 and 26). A run lease (`run_token`) is ignored: mc is stopped before import.
///
/// # Errors
/// Returns [`LegacyRowError`] for a value outside its closed set, an unreadable time, or a
/// column combination no decision maps.
pub fn job_from_legacy(row: &LegacyMeetingRow) -> Result<LegacyMeetingJobs, LegacyRowError> {
    let id = row.id;
    let unknown = |source| LegacyRowError::UnknownValue { id, source };
    let input_kind: LegacyInputKind = row.input_kind.parse().map_err(unknown)?;
    let finished: LegacyStep = row.finished_step.parse().map_err(unknown)?;
    let failure = match (&row.failure, &row.failure_kind) {
        (None, _) => None,
        (Some(_), Some(stored)) => Some(stored.parse::<LegacyFailureKind>().map_err(unknown)?),
        // Rows from before mc migration 4, read with its backfill rule.
        (Some(message), None) if row.extraction_error.as_ref() == Some(message) => {
            Some(LegacyFailureKind::Extraction)
        }
        (Some(_), None) => Some(LegacyFailureKind::Step),
    };
    let revision = InputRevision::from_i64(row.input_revision);
    let attempts =
        u32::try_from(row.extraction_attempts).map_err(|_| LegacyRowError::InvalidValue {
            id,
            field: "extraction_attempts",
            reason: "is negative".into(),
        })?;
    let facts = RowFacts {
        id,
        finished,
        due_at: due_at(row)?,
        attempts,
        is_pending: row.next_extraction_at_ms.is_some(),
        has_extraction_json: row.has_extraction_json,
    };
    let mut jobs = Vec::with_capacity(MC_STEPS.len());
    for kind in MC_STEPS {
        let (state, retry_counts) = legacy_job_state(&facts, kind, failure)?;
        jobs.push(ImportedJob {
            kind,
            progress: JobProgress {
                state,
                input_revision: revision,
                retry_counts,
            },
        });
    }
    Ok(LegacyMeetingJobs {
        legacy_id: LegacyMeetingId::from_i64(id),
        source_kind: input_kind.source_kind(),
        input_revision: revision,
        jobs,
    })
}

/// `next_extraction_at_ms`, else `updated_at`: when a waiting mc row runs next.
fn due_at(row: &LegacyMeetingRow) -> Result<Timestamp, LegacyRowError> {
    let invalid = |field, reason: String| LegacyRowError::InvalidValue {
        id: row.id,
        field,
        reason,
    };
    match row.next_extraction_at_ms {
        Some(ms) => Timestamp::from_millisecond(ms)
            .map_err(|error| invalid("next_extraction_at_ms", error.to_string())),
        None => row
            .updated_at
            .parse()
            .map_err(|error: jiff::Error| invalid("updated_at", error.to_string())),
    }
}

/// What one mc row says about every step, read once.
struct RowFacts {
    id: i64,
    finished: LegacyStep,
    due_at: Timestamp,
    attempts: u32,
    is_pending: bool,
    has_extraction_json: bool,
}

impl RowFacts {
    fn unmapped(&self, combination: &'static str) -> LegacyRowError {
        LegacyRowError::Unmapped {
            id: self.id,
            combination,
        }
    }

    fn is_done(&self, kind: JobKind) -> bool {
        self.finished >= finished_by(kind)
    }

    /// mc's first unfinished step: the one a failure or a pending run belongs to.
    fn is_next(&self, kind: JobKind) -> bool {
        MC_STEPS.into_iter().find(|step| !self.is_done(*step)) == Some(kind)
    }

    fn waiting(&self, wait: WaitKind, count: u32) -> (Job, RetryCounts) {
        let state = Job::WaitingRetry {
            wait,
            due_at: self.due_at,
        };
        (state, RetryCounts::NONE.with(wait, count))
    }
}

fn failed_transient() -> Job {
    Job::Failed {
        kind: FailureKind::Transient,
        pipeline_version: PipelineVersion::mc_legacy(),
    }
}

fn legacy_job_state(
    facts: &RowFacts,
    kind: JobKind,
    failure: Option<LegacyFailureKind>,
) -> Result<(Job, RetryCounts), LegacyRowError> {
    match failure {
        Some(failure) => failed_row_state(facts, kind, failure),
        None => healthy_row_state(facts, kind),
    }
}

fn failed_row_state(
    facts: &RowFacts,
    kind: JobKind,
    failure: LegacyFailureKind,
) -> Result<(Job, RetryCounts), LegacyRowError> {
    let none = RetryCounts::NONE;
    if failure == LegacyFailureKind::Extraction {
        // Failed for good; the note was written with the transcript only (decision 26).
        return Ok(match kind {
            JobKind::Extract => (
                failed_transient(),
                none.with(WaitKind::Transient, facts.attempts),
            ),
            JobKind::Transcribe
            | JobKind::MatchCalendar
            | JobKind::RenderNote
            | JobKind::EchoPass
            | JobKind::CaptionCheck
                if facts.is_done(kind) =>
            {
                (Job::Succeeded, none)
            }
            JobKind::Transcribe
            | JobKind::MatchCalendar
            | JobKind::RenderNote
            | JobKind::EchoPass
            | JobKind::CaptionCheck => (Job::Queued, none),
        });
    }
    if facts.finished == LegacyStep::Written {
        return Err(
            facts.unmapped("finished_step written with a step, network-wait or resume failure")
        );
    }
    if facts.is_done(kind) {
        return Ok((Job::Succeeded, none));
    }
    if !facts.is_next(kind) {
        return Ok((Job::Queued, none));
    }
    Ok(match failure {
        // No decision covers mc step failures; Transient lets `lifefs retry --failed` take them.
        LegacyFailureKind::Step | LegacyFailureKind::Extraction => (failed_transient(), none),
        LegacyFailureKind::NetworkWait => facts.waiting(WaitKind::Network, facts.attempts),
        // mc counts held-lock tries in `extraction_attempts`; a plain resume leaves it at 0.
        LegacyFailureKind::Resume if facts.attempts > 0 => {
            facts.waiting(WaitKind::ResourceHeld, facts.attempts)
        }
        LegacyFailureKind::Resume => facts.waiting(WaitKind::OutOfRunTime, 0),
    })
}

fn healthy_row_state(
    facts: &RowFacts,
    kind: JobKind,
) -> Result<(Job, RetryCounts), LegacyRowError> {
    let none = RetryCounts::NONE;
    let is_written = facts.finished == LegacyStep::Written;
    if facts.is_pending && !is_written {
        return Err(facts.unmapped("next_extraction_at_ms set before finished_step written"));
    }
    Ok(match kind {
        // Written with the transcript only, extraction scheduled. 0 attempts is a first try.
        JobKind::Extract if facts.is_pending && facts.attempts == 0 => (Job::Queued, none),
        JobKind::Extract if facts.is_pending => facts.waiting(WaitKind::Transient, facts.attempts),
        JobKind::Extract if is_written && !facts.has_extraction_json => {
            return Err(
                facts.unmapped("finished_step written with no extraction_json and none scheduled")
            );
        }
        JobKind::Transcribe
        | JobKind::MatchCalendar
        | JobKind::Extract
        | JobKind::RenderNote
        | JobKind::EchoPass
        | JobKind::CaptionCheck
            if facts.is_done(kind) =>
        {
            (Job::Succeeded, none)
        }
        JobKind::Transcribe
        | JobKind::MatchCalendar
        | JobKind::Extract
        | JobKind::RenderNote
        | JobKind::EchoPass
        | JobKind::CaptionCheck => (Job::Queued, none),
    })
}
