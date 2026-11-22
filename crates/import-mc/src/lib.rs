//! `lifefs import mc`: reads a meeting-capture backup read-only and hands every record to an
//! [`ImportSink`]. A second run adds nothing: each record has a natural key and a content
//! digest, and the sink reports inserted, unchanged, conflict or skipped.
//!
//! What it reads (cutover section 3): Meet and huddle logs as raw lines, the job store copy
//! (meetings, jobs, calendar matches, extractions, note ownership), call folders (media index,
//! STT cache) and `settings.toml` with its secrets. It skips `logs/`, `debug/` and `.rejoin`
//! files. mc's `payloads/` files and their job rows are skipped legacy input (decision 41): a
//! full import counts them and imports nothing. It writes nothing under the backup.

mod backup;
mod calendar;
mod call_logs;
mod calls;
mod digest;
mod drive;
mod error;
mod files;
mod front_matter;
mod jobs_db;
mod meetings;
mod note_transcript;
mod notes;
mod payloads;
pub mod records;
mod report;
mod selection;
mod settings;
mod sink;
mod stt;
mod writer;

use std::path::Path;

pub use digest::{InvalidDigest, Sha256Digest};
pub use error::ImportError;
pub use report::{
    BaselineCheck, BaselineSource, ImportProblem, ImportReport, ProblemKind, Verdict, WriteCounts,
};
pub use selection::MeetingSelection;
pub use sink::{ImportSink, SettingsMerge, SkipReason, WriteOutcome};

use crate::call_logs::CallLog;
use crate::report::Baseline;
use crate::selection::StreamFilter;
use crate::writer::Writer;

/// Imports the meetings `selection` names from the S0 backup in `dir`: `mc/` (the data folder
/// clone), one `mc-jobs-<date>.sqlite`, and `counts.json`. A full import checks the found counts
/// against `counts.json`; a selection checks what was stored against the selection's counts.
///
/// # Errors
/// Returns [`ImportError`] when the backup layout, a file, the job store copy or the sink fails.
/// A single bad line, row or file is a problem in the report instead, and fails its verdict.
pub async fn import_mc<S: ImportSink>(
    dir: &Path,
    selection: MeetingSelection,
    sink: &mut S,
) -> Result<ImportReport, ImportError> {
    let dir = std::path::absolute(dir).map_err(|source| ImportError::Read {
        path: dir.to_owned(),
        source,
    })?;
    let backup = backup::McBackup::locate(&dir).await?;
    let baseline = match selection {
        MeetingSelection::All => {
            Baseline::CountsFile(backup::read_baseline(&backup.counts_file).await?)
        }
        MeetingSelection::Recent(_) => Baseline::Selection,
    };
    let streams = StreamFilter::new(selection, &backup.jobs_db).await?;
    let mut writer = Writer::new(sink);
    let vault_dir = settings::import_settings(&mut writer, &backup.data_dir).await?;
    for log in [CallLog::Meet, CallLog::Huddle] {
        call_logs::import_call_logs(&mut writer, &backup.data_dir, log, &streams).await?;
    }
    if let StreamFilter::All = streams {
        payloads::count_payloads(&mut writer, &backup.data_dir).await?;
    }
    meetings::import_meetings(&mut writer, &backup.jobs_db, &vault_dir, &streams).await?;
    calls::import_calls(&mut writer, &backup.data_dir, &streams).await?;
    Ok(writer.report.finish(baseline))
}
