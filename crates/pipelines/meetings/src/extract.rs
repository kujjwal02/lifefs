//! Extract: the notes through the configured `AgentRunner`. A complete extraction of an equal
//! transcript with the same prompt version is reused, so a rerun makes no model call and the
//! note it renders is byte for byte the same (E8).

use std::time::Duration;

use lifefs_agents::{ClaudeCode, ClaudeModel};
use lifefs_core::{InputRevision, MeetingId};
use lifefs_extraction::{CallContext, ExtractionOutcome, PROMPT_VERSION, StoredOutcome};
use lifefs_settings::{LlmProvider, Settings};
use lifefs_store::{CalendarMatchRecord, Store};

use crate::fault::StepFault;
use crate::transcribe;

/// Inside the 15 min lease cap (`MAX_RUN_TIME`), with room for the store writes after it.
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
    let invitees = match store
        .calendar_match(meeting, revision)
        .await
        .map_err(|error| StepFault::store(&error))?
    {
        Some(CalendarMatchRecord::Matched { invited_names, .. }) => invited_names,
        Some(CalendarMatchRecord::Unmatched(_)) | None => Vec::new(),
    };
    let context = CallContext {
        my_name: settings.my_name.as_deref(),
        invitees: &invitees,
        glossary: &settings.llm.glossary,
    };
    let deadline = tokio::time::Instant::now() + EXTRACTION_DEADLINE;
    let extraction_run =
        lifefs_extraction::extract(&runner, &kept.transcript, context, deadline).await;
    lifefs_extraction::save(store, meeting, revision, &extraction_run)
        .await
        .map_err(|error| StepFault::needs_code_fix(format!("saving the extraction: {error}")))?;
    match extraction_run.outcome {
        ExtractionOutcome::Complete(_) => {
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

/// Whether the newest stored extraction is complete, has this prompt version, and came from a
/// transcript equal to `transcript_sha256`.
pub(crate) async fn is_reusable(
    store: &Store,
    meeting: MeetingId,
    transcript_sha256: &[u8],
) -> Result<bool, StepFault> {
    let Some(latest) = complete_extraction(store, meeting, transcript_sha256).await? else {
        return Ok(false);
    };
    Ok(latest.prompt_version == PROMPT_VERSION)
}

/// The newest stored extraction when it is complete and came from a transcript equal to
/// `transcript_sha256`. A failed or empty run after it means the notes no longer stand.
pub(crate) async fn complete_extraction(
    store: &Store,
    meeting: MeetingId,
    transcript_sha256: &[u8],
) -> Result<Option<lifefs_extraction::StoredExtraction>, StepFault> {
    let latest = lifefs_extraction::latest(store, meeting)
        .await
        .map_err(|error| StepFault::needs_code_fix(format!("reading the extraction: {error}")))?;
    let Some(latest) = latest else {
        return Ok(None);
    };
    match latest.outcome {
        StoredOutcome::Complete(_) => {}
        StoredOutcome::Partial { .. } | StoredOutcome::Empty => return Ok(None),
    }
    let made_from = store
        .transcript_sha256(meeting, latest.input_revision)
        .await
        .map_err(|error| StepFault::store(&error))?;
    Ok((made_from.as_deref() == Some(transcript_sha256)).then_some(latest))
}

fn claude_code(settings: &Settings) -> Result<ClaudeCode, StepFault> {
    let model = match settings.llm.model.as_deref() {
        None => ClaudeModel::default(),
        Some(name) => name
            .parse()
            .map_err(|error| StepFault::needs_user(format!("llm.model: {error}")))?,
    };
    Ok(ClaudeCode::new(model))
}

fn log_extraction(extraction_use: ExtractionUse) {
    tracing::info!(
        pipeline.outcome = extraction_use.as_str(),
        extraction.prompt_version = PROMPT_VERSION,
        "extraction step finished"
    );
}
