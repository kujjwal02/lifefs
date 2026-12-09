//! `lifefs reprocess <meeting> [--from-transcript] [--discard-edits] [--json]`: extraction and
//! render again on the meeting's current input, in this process. `--from-transcript` runs
//! transcribe and calendar match first. A note with no stored path goes to the settings'
//! `notes.folder`. A complete extraction of an equal transcript is reused, so a second run writes
//! 0 bytes (E8). An edit inside a section lifefs owns stops the write unless `--discard-edits`
//! is given. Exits 1 when the extraction failed; the note is then partial.

use std::io::Write as _;
use std::process::ExitCode;

use anyhow::Context as _;
use lifefs_core::{MeetingId, PipelineVersion};
use lifefs_meetings::{EditPolicy, MeetingPipeline, ReprocessScope, StepSettings, notes_folder};
use lifefs_settings::{Settings, SettingsRepository as _};

use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct Reprocess {
    /// A meeting id (uuid).
    meeting: MeetingId,
    /// Replace the note file with the new render, also where you edited it by hand. Corrections
    /// made in the lifefs editor are applied again; a file lifefs did not write is never replaced.
    #[arg(long)]
    discard_edits: bool,
    /// Run speech-to-text and the calendar match again first, so a new transcript reaches the
    /// note. Without it the stored transcript is used.
    #[arg(long)]
    from_transcript: bool,
    /// Print `{"bytes_written":N}` only, for scripts.
    #[arg(long)]
    json: bool,
}

impl RunCommand for Reprocess {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let store = context.store().await?;
        let settings = match store.settings_row().await? {
            Some(row) => Settings::parse(row.document)?,
            None => Settings::default(),
        };
        let notes_folder = notes_folder(&settings)
            .context("no home folder is known; set notes.folder in the settings")?;
        let version = PipelineVersion::parse(env!("CARGO_PKG_VERSION"))?;
        let pipeline = MeetingPipeline::new(store, version);
        let step_settings = StepSettings {
            settings,
            notes_folder,
        };
        let edit_policy = if self.discard_edits {
            EditPolicy::Overwrite
        } else {
            EditPolicy::Keep
        };
        let scope = if self.from_transcript {
            ReprocessScope::FromTranscribe
        } else {
            ReprocessScope::FromExtract
        };
        let report = pipeline
            .reprocess(self.meeting, &step_settings, edit_policy, scope)
            .await?;
        let mut out = std::io::stdout().lock();
        if self.json {
            let bytes = serde_json::json!({ "bytes_written": report.bytes_written });
            writeln!(out, "{bytes}")?;
        } else {
            let extraction = match &report.extraction {
                Ok(extraction_use) => extraction_use.as_str().to_owned(),
                Err(fault) => format!("failed ({fault})"),
            };
            writeln!(
                out,
                "meeting {} revision {}: extraction {extraction}; note {} ({}), {} bytes written",
                self.meeting,
                report.revision.as_i64(),
                report.outcome.as_str(),
                report.status.as_str(),
                report.bytes_written,
            )?;
        }
        Ok(match report.extraction {
            Ok(_) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        })
    }
}
