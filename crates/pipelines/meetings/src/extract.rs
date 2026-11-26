//! Extract: the notes through the configured `AgentRunner`. A complete extraction of an equal
//! transcript with the same prompt version is reused, so a rerun makes no model call and the
//! note it renders is byte for byte the same (E8).

use std::time::Duration;

use lifefs_agents::{ClaudeCode, ClaudeEffort, ClaudeModel, ClaudeProfile};
use lifefs_core::{InputRevision, MeetingId, TranscriptSha256};
use lifefs_extraction::{
    CallContext, ExtractionOutcome, PROMPT_VERSION, StoredExtractionError, TranscriptRead,
};
use lifefs_settings::{LlmProvider, Settings};
use lifefs_store::{CalendarMatchRecord, Store};

use crate::fault::StepFault;
use crate::{speaker_labels, transcribe};

/// The upper bound for the extraction and the speaker-name call together: inside the 15 min
/// lease cap (`MAX_RUN_TIME`), with room for the store writes after it. The runner ends a hung
/// turn sooner, after its own turn timeout.
const EXTRACTION_DEADLINE: Duration = Duration::from_mins(12);

/// Which notes the next render uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtractionUse {
    /// A model run made new notes.
    Ran,
    /// A stored extraction of an equal transcript and prompt version stands.
    Reused,
    /// The transcript had no spoken line; no model call was made.
    Empty,
    /// Settings name no model (`llm.provider` absent): the note carries the transcript only.
    Off,
}

impl ExtractionUse {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ran => "ran",
            Self::Reused => "reused",
            Self::Empty => "empty",
            Self::Off => "off",
        }
    }
}

pub(crate) async fn run(
    store: &Store,
    meeting: MeetingId,
    revision: InputRevision,
    settings: &Settings,
) -> Result<ExtractionUse, StepFault> {
    let kept = transcribe::kept(store, meeting, revision).await?;
    if is_reusable(store, meeting, &kept.sha256).await? {
        log_extraction(ExtractionUse::Reused);
        return Ok(ExtractionUse::Reused);
    }
    let runner = match settings.llm.provider {
        None => {
            log_extraction(ExtractionUse::Off);
            return Ok(ExtractionUse::Off);
        }
        Some(LlmProvider::ClaudeCode) => claude_code(settings)?,
        Some(provider @ (LlmProvider::Anthropic | LlmProvider::OpenaiCompatible)) => {
            return Err(StepFault::needs_user(format!(
                "llm.provider {} has no runner yet; valid options: claude-code",
                provider.as_str()
            )));
        }
    };
    let invitees = invitees(store, meeting, revision).await?;
    let context = CallContext {
        my_name: settings.my_name.as_deref(),
        invitees: &invitees,
        glossary: &settings.llm.glossary,
    };
    let deadline = tokio::time::Instant::now() + EXTRACTION_DEADLINE;
    let extraction_run =
        lifefs_extraction::extract(&runner, &kept.transcript, context, deadline).await;
    let read = TranscriptRead {
        input_revision: revision,
        transcript_sha256: kept.sha256,
    };
    lifefs_extraction::save(store, meeting, read, &extraction_run)
        .await
        .map_err(|error| extraction_fault("saving the extraction", &error))?;
    match extraction_run.outcome {
        ExtractionOutcome::Complete(_) => {
            speaker_labels::suggest_speaker_names(
                store,
                meeting,
                &runner,
                &kept.transcript,
                &invitees,
                deadline,
            )
            .await;
            log_extraction(ExtractionUse::Ran);
            Ok(ExtractionUse::Ran)
        }
        ExtractionOutcome::Empty => {
            log_extraction(ExtractionUse::Empty);
            Ok(ExtractionUse::Empty)
        }
        ExtractionOutcome::Partial(failure) => Err(StepFault::of_kind(
            failure.failure_kind(),
            format!("{}: {failure}", failure.code()),
        )),
    }
}

/// The names the matched calendar event invited. Empty for a call no event matched.
async fn invitees(
    store: &Store,
    meeting: MeetingId,
    revision: InputRevision,
) -> Result<Vec<String>, StepFault> {
    Ok(
        match store
            .calendar_match(meeting, revision)
            .await
            .map_err(|error| StepFault::store(&error))?
        {
            Some(CalendarMatchRecord::Matched { invited_names, .. }) => invited_names,
            Some(CalendarMatchRecord::Unmatched(_)) | None => Vec::new(),
        },
    )
}

/// Whether the newest complete extraction that read a transcript equal to `transcript_sha256`
/// has this prompt version. The store compares the hash each run recorded, so a run whose
/// revision's transcript a rerun replaced is never reused for the new transcript.
pub(crate) async fn is_reusable(
    store: &Store,
    meeting: MeetingId,
    transcript_sha256: &TranscriptSha256,
) -> Result<bool, StepFault> {
    let Some(stored) = complete_extraction(store, meeting, transcript_sha256).await? else {
        return Ok(false);
    };
    Ok(stored.prompt_version == PROMPT_VERSION)
}

/// The newest complete extraction that read a transcript equal to `transcript_sha256`. A failed
/// re-extraction after it does not hide it, so a complete note never turns partial.
pub(crate) async fn complete_extraction(
    store: &Store,
    meeting: MeetingId,
    transcript_sha256: &TranscriptSha256,
) -> Result<Option<lifefs_extraction::StoredExtraction>, StepFault> {
    lifefs_extraction::latest_complete(store, meeting, transcript_sha256)
        .await
        .map_err(|error| extraction_fault("reading the extraction", &error))
}

/// The notes a render puts in the note: the newest complete extraction of an equal transcript,
/// else one recorded before runs kept their transcript's hash on a revision whose transcript is
/// equal now. The second keeps the note's summary while the sweep's re-extraction is queued;
/// reuse never takes it, so that run makes new notes.
pub(crate) async fn note_extraction(
    store: &Store,
    meeting: MeetingId,
    transcript_sha256: &TranscriptSha256,
) -> Result<Option<lifefs_extraction::StoredExtraction>, StepFault> {
    if let Some(stored) = complete_extraction(store, meeting, transcript_sha256).await? {
        return Ok(Some(stored));
    }
    lifefs_extraction::unhashed_complete(store, meeting, transcript_sha256)
        .await
        .map_err(|error| extraction_fault("reading the extraction", &error))
}

/// A database error retries on the network schedule (decision 39); only a stored shape the code
/// no longer parses needs a code change.
fn extraction_fault(action: &str, error: &StoredExtractionError) -> StepFault {
    match error {
        StoredExtractionError::Store(error) => StepFault::store(error),
        StoredExtractionError::Shape { .. } => {
            StepFault::needs_code_fix(format!("{action}: {error}"))
        }
    }
}

pub(crate) fn claude_code(settings: &Settings) -> Result<ClaudeCode, StepFault> {
    let model = match settings.llm.model.as_deref() {
        None => ClaudeModel::default(),
        Some(name) => name
            .parse()
            .map_err(|error| StepFault::needs_user(format!("llm.model: {error}")))?,
    };
    let profile = ClaudeProfile::from_config_dir(settings.llm.claude_config_dir.as_deref());
    Ok(ClaudeCode::new(model, profile).with_effort(claude_effort(settings)))
}

/// The `--effort` that `llm.effort` names, for every Claude Code runner the settings start.
#[must_use]
pub const fn claude_effort(settings: &Settings) -> ClaudeEffort {
    match settings.llm.effort {
        None => ClaudeEffort::Default,
        Some(Effort::Low) => ClaudeEffort::Low,
        Some(Effort::Medium) => ClaudeEffort::Medium,
        Some(Effort::High) => ClaudeEffort::High,
    }
}

fn log_extraction(extraction_use: ExtractionUse) {
    tracing::info!(
        pipeline.outcome = extraction_use.as_str(),
        extraction.prompt_version = PROMPT_VERSION,
        "extraction step finished"
    );
}
