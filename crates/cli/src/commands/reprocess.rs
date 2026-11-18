//! `lifefs reprocess <meeting> [--json]`: extraction and render again on the meeting's current
//! input, in this process. A complete extraction of an equal transcript is reused, so a second
//! run writes 0 bytes (E8). Exits 1 when the extraction failed; the note is then partial.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Context as _;
use lifefs_core::{MeetingId, PipelineVersion};
use lifefs_meetings::{MeetingPipeline, StepSettings, notes_folder};
use lifefs_settings::{Settings, SettingsRepository as _};

use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct Reprocess {
    /// A meeting id (uuid).
    meeting: MeetingId,
    /// Where a note with no stored path goes, as the server's `notes_folder`. Default:
    /// `~/Documents/lifefs/Meetings`. A note written before keeps its path.
    #[arg(long)]
    notes_folder: Option<PathBuf>,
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
        let notes_folder = notes_folder(self.notes_folder.as_deref())
            .context("no home folder is known; pass --notes-folder")?;
        let version = PipelineVersion::parse(env!("CARGO_PKG_VERSION"))?;
        let pipeline = MeetingPipeline::new(store, version);
        let step_settings = StepSettings {
            settings,
            notes_folder,
        };
        let report = pipeline.reprocess(self.meeting, &step_settings).await?;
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
