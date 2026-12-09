//! `lifefs extract <meeting> [--model <name>] [--print-prompt]`: runs only the extraction on the
//! meeting's current transcript and prints the checked notes as JSON. Writes nothing: no stored
//! extraction, no note. `--print-prompt` prints the system prompt and the envelope and calls no
//! model. `--reply <file>` judges a saved reply (a `MeetingNotes` JSON file) against the
//! transcript and calls no model. `--model` replaces `llm.model` for this run. The only runner is claude-code, so there
//! is no `--provider` yet (decision 113).

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Context as _;
use lifefs_agents::{ClaudeCode, ClaudeEffort, ClaudeModel, ClaudeProfile};
use lifefs_core::{MeetingId, Transcript};
use lifefs_extraction::{
    CallContext, Extraction, ExtractionOutcome, MeetingNotes, Prompt, judge_saved_reply,
};
use lifefs_settings::{Settings, SettingsRepository as _};
use lifefs_store::{CalendarMatchRecord, StepTarget, Store, TranscriptVerdict};

use crate::registry::{Context, RunCommand};

/// A hand-run check waits for the model as long as the pipeline's step does.
const EXTRACTION_DEADLINE: Duration = Duration::from_mins(12);

#[derive(clap::Args)]
pub(crate) struct Extract {
    /// A meeting id (uuid).
    meeting: MeetingId,
    /// Use this Claude model instead of `llm.model`.
    #[arg(long)]
    model: Option<String>,
    /// Print the prompt instead of calling the model.
    #[arg(long)]
    print_prompt: bool,
    /// Judge the reply in this JSON file instead of calling the model.
    #[arg(long, conflicts_with_all = ["print_prompt", "model"])]
    reply: Option<PathBuf>,
}

impl RunCommand for Extract {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let store = context.store().await?;
        let settings = match store.settings_row().await? {
            Some(row) => Settings::parse(row.document)?,
            None => Settings::default(),
        };
        let transcript = stored_transcript(&store, self.meeting).await?;
        let invitees = invitee_names(&store, self.meeting).await?;
        let call_context = CallContext {
            my_name: settings.my_name.as_deref(),
            invitees: &invitees,
            glossary: &settings.llm.glossary,
        };
        let mut out = std::io::stdout().lock();
        if self.print_prompt {
            let prompt = Prompt::new(&transcript, call_context);
            writeln!(out, "{}", prompt.system())?;
            writeln!(out, "{}", serde_json::to_string_pretty(&prompt.envelope())?)?;
            return Ok(ExitCode::SUCCESS);
        }
        if let Some(reply_file) = &self.reply {
            let prompt = Prompt::new(&transcript, call_context);
            let extraction = judge_reply_file(reply_file, &prompt)?;
            writeln!(out, "{}", serde_json::to_string_pretty(&extraction.notes)?)?;
            return Ok(ExitCode::SUCCESS);
        }
        let runner = claude_code(&settings, self.model.as_deref())?;
        let deadline = tokio::time::Instant::now() + EXTRACTION_DEADLINE;
        let run = lifefs_extraction::extract(&runner, &transcript, call_context, deadline).await;
        match run.outcome {
            ExtractionOutcome::Complete(extraction) => {
                writeln!(out, "{}", serde_json::to_string_pretty(&extraction.notes)?)?;
                Ok(ExitCode::SUCCESS)
            }
            ExtractionOutcome::Partial(failure) => {
                anyhow::bail!(
                    "the extraction gave no notes: {}: {failure}",
                    failure.code()
                )
            }
            ExtractionOutcome::Empty => {
                anyhow::bail!(
                    "meeting {} has no spoken line to extract from",
                    self.meeting
                )
            }
        }
    }
}

/// The meeting's kept transcript at its current input revision.
async fn stored_transcript(store: &Store, meeting: MeetingId) -> anyhow::Result<Transcript> {
    let revision = match store.step_target(meeting).await? {
        StepTarget::Current(revision) => revision,
        StepTarget::Deleted => anyhow::bail!("meeting {meeting} is deleted"),
    };
    let stored = store
        .transcript(meeting, revision)
        .await?
        .with_context(|| {
            format!(
                "meeting {meeting} has no stored transcript at input revision {}",
                revision.as_i64()
            )
        })?;
    match stored.verdict {
        TranscriptVerdict::Kept => {}
        TranscriptVerdict::TooShort => {
            anyhow::bail!("meeting {meeting} is too short for a note")
        }
    }
    serde_json::from_value(stored.transcript)
        .context("the stored transcript is not readable by this build")
}

/// The invitees of the calendar event the meeting matched, or none.
async fn invitee_names(store: &Store, meeting: MeetingId) -> anyhow::Result<Vec<String>> {
    let StepTarget::Current(revision) = store.step_target(meeting).await? else {
        return Ok(Vec::new());
    };
    Ok(match store.calendar_match(meeting, revision).await? {
        Some(CalendarMatchRecord::Matched { invited_names, .. }) => invited_names,
        Some(CalendarMatchRecord::Unmatched(_)) | None => Vec::new(),
    })
}

/// Judges the reply saved in `reply_file`, as the last turn of a run: no repair follows.
fn judge_reply_file(reply_file: &Path, prompt: &Prompt) -> anyhow::Result<Extraction> {
    let text = std::fs::read_to_string(reply_file)
        .with_context(|| format!("could not read {}", reply_file.display()))?;
    let notes: MeetingNotes = serde_json::from_str(&text)
        .with_context(|| format!("{} is not a meeting notes reply", reply_file.display()))?;
    judge_saved_reply(notes, prompt).map_err(|errors| {
        anyhow::anyhow!("the reply does not fit this meeting: {}", errors.join("; "))
    })
}

/// The claude-code runner as the pipeline builds it, with `model` in place of `llm.model`.
fn claude_code(settings: &Settings, model: Option<&str>) -> anyhow::Result<ClaudeCode> {
    let model = match model.or(settings.llm.model.as_deref()) {
        None => ClaudeModel::default(),
        Some(name) => name
            .parse()
            .map_err(|error| anyhow::anyhow!("model {name:?}: {error}"))?,
    };
    let profile = ClaudeProfile::from_config_dir(settings.llm.claude_config_dir.as_deref());
    Ok(ClaudeCode::new(model, profile).with_effort(ClaudeEffort::from(settings.llm.effort)))
}
