//! `lifefs note export <meeting>`: writes the note's newest revision as a markdown file in the
//! `exports` folder under the notes folder, and records the file.

use std::io::Write as _;
use std::process::ExitCode;

use anyhow::Context as _;
use lifefs_core::MeetingId;
use lifefs_meetings::notes_folder;
use lifefs_projector::{export_file_name, write_export};
use lifefs_settings::{Settings, SettingsRepository as _, ShownZone};
use lifefs_store::NewProjectionFile;

use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct NoteExport {
    /// The meeting's id.
    meeting: MeetingId,
}

impl RunCommand for NoteExport {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let store = context.store().await?;
        let detail = store
            .meeting_detail(self.meeting)
            .await?
            .with_context(|| format!("no meeting {}", self.meeting))?;
        let note = if let Some(note) = store.current_note_revision(self.meeting).await? {
            note
        } else {
            let note_path = detail
                .note_path
                .as_deref()
                .context("the meeting has no note")?;
            let rendered = std::fs::read_to_string(note_path)
                .with_context(|| format!("could not read {note_path}"))?;
            store.seed_note_revision(self.meeting, &rendered).await?
        };
        let settings = match store.settings_row().await? {
            Some(row) => Settings::parse(row.document)?,
            None => Settings::default(),
        };
        let zone = ShownZone::parse("time_zone", settings.time_zone_in_effect())?;
        let notes = notes_folder(&settings)
            .context("no home folder is known; set notes.folder in the settings")?;
        let folder = settings.notes.export_folder_or_default(&notes);
        let file_name = export_file_name(
            detail.summary.title.as_deref(),
            detail.summary.started_at,
            zone.zone(),
            self.meeting,
            note.revision,
        );
        let exported = write_export(&folder, &file_name, &note.markdown)?;
        let file_path = exported.path.to_string_lossy().into_owned();
        store
            .record_projection_file(&NewProjectionFile {
                meeting: self.meeting,
                note_revision: note.revision,
                file_path: file_path.clone(),
                file_sha256: exported.sha256_hex,
                file_bytes: exported.bytes,
            })
            .await?;
        writeln!(std::io::stdout().lock(), "{file_path}")?;
        Ok(ExitCode::SUCCESS)
    }
}
