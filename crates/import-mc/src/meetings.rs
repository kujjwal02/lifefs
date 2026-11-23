//! mc job rows to records: the legacy meeting with its jobs, the frozen calendar match, the
//! extraction, and the note projection or its tombstone.

use std::path::Path;

use jiff::Timestamp;
use lifefs_core::PipelineVersion;
use lifefs_core::legacy::{LegacyInputKind, LegacyMeetingId, job_from_legacy};

use crate::calendar::calendar_records;
use crate::error::ImportError;
use crate::jobs_db::{McRow, read_rows};
use crate::note_transcript::{self, NoteMeeting, NoteTranscript};
use crate::notes::{NoteOwnership, note_records};
use crate::records::{ExtractionRecord, ImportRecord, LegacyMeetingRecord};
use crate::report::{NoteTranscriptOutcome, ProblemKind, ReportBuilder};
use crate::selection::{StreamFilter, imported_stream};
use crate::sink::ImportSink;
use crate::writer::Writer;

/// Records of one kind across all rows, written as one batch per kind.
#[derive(Default)]
pub(crate) struct RowBatches {
    pub meetings: Vec<ImportRecord>,
    pub calendar_observations: Vec<ImportRecord>,
    pub calendar_matches: Vec<ImportRecord>,
    pub extractions: Vec<ImportRecord>,
    pub transcripts: Vec<ImportRecord>,
    pub transcriptions: Vec<ImportRecord>,
    pub projections: Vec<ImportRecord>,
    pub tombstones: Vec<ImportRecord>,
}

impl RowBatches {
    /// Adds what the note gave, and returns its outcome with the problem of an unreadable note.
    fn add_transcript(
        &mut self,
        transcript: NoteTranscript,
    ) -> (NoteTranscriptOutcome, Option<ProblemKind>) {
        let outcome = transcript.outcome();
        match transcript {
            NoteTranscript::Read(record, transcription) => {
                self.transcripts.push(ImportRecord::Transcript(record));
                self.transcriptions
                    .push(ImportRecord::NoteTranscription(transcription));
            }
            NoteTranscript::Unreadable(problem) => return (outcome, Some(problem)),
            NoteTranscript::NoNote
            | NoteTranscript::NoteDeleted
            | NoteTranscript::NoSection
            | NoteTranscript::ForOtherMeeting => {}
        }
        (outcome, None)
    }
}

/// A row column that failed its check. The caller turns it into a problem for the row.
pub(crate) struct ColumnFault {
    pub field: &'static str,
    pub reason: &'static str,
}

pub(crate) async fn import_meetings<S: ImportSink>(
    writer: &mut Writer<'_, S>,
    jobs_db: &Path,
    vault_dir: &Path,
    streams: &StreamFilter,
) -> Result<(), ImportError> {
    let rows = read_rows(jobs_db).await?;
    let mut batches = RowBatches::default();
    for row in &rows {
        let stream_key = imported_stream(row);
        let is_selected = match (streams, &stream_key) {
            (StreamFilter::All, _) => true,
            (StreamFilter::Only(_), Some(stream_key)) => streams.includes(stream_key),
            (StreamFilter::Only(_), None) => false,
        };
        if !is_selected {
            continue;
        }
        count_row(&mut writer.report, row);
        // mc's reader refuses any input kind outside its three, so a row that does not parse here
        // holds the one lifefs skips (decision 41). It counts toward `counts.json` and imports
        // nothing.
        let Ok(input_kind) = row.legacy.input_kind.parse::<LegacyInputKind>() else {
            continue;
        };
        let location = format!("jobs row {}", row.legacy.id);
        match row_records(row, input_kind, vault_dir, &mut batches).await {
            Ok((outcome, problem)) => {
                writer.report.note_transcript(outcome);
                if let Some(problem) = problem {
                    writer.report.problem(location, problem);
                }
            }
            Err(RowFault::Column(fault)) => writer.report.problem(
                location,
                ProblemKind::InvalidColumn {
                    field: fault.field,
                    reason: fault.reason,
                },
            ),
            Err(RowFault::Problem(kind)) => writer.report.problem(location, kind),
            Err(RowFault::Fatal(error)) => return Err(error),
        }
    }
    let RowBatches {
        meetings,
        calendar_observations,
        calendar_matches,
        extractions,
        transcripts,
        transcriptions,
        projections,
        tombstones,
    } = batches;
    for batch in [
        meetings,
        calendar_observations,
        calendar_matches,
        extractions,
        transcripts,
        transcriptions,
        projections,
        tombstones,
    ] {
        writer.write(batch).await?;
    }
    Ok(())
}

/// The `counts.json` tallies of one selected row.
fn count_row(report: &mut ReportBuilder, row: &McRow) {
    report.count("jobs.rows", 1);
    report.count(format!("jobs.by_state.{}", row.state_label()), 1);
    report.count(format!("jobs.by_input_kind.{}", row.legacy.input_kind), 1);
}

pub(crate) enum RowFault {
    Column(ColumnFault),
    Problem(ProblemKind),
    Fatal(ImportError),
}

impl From<ColumnFault> for RowFault {
    fn from(fault: ColumnFault) -> Self {
        Self::Column(fault)
    }
}

/// Every record of one row, or none: a row with a bad column adds nothing. Returns what the
/// row's note gave its transcript, with the problem when the note could not be read.
async fn row_records(
    row: &McRow,
    input_kind: LegacyInputKind,
    vault_dir: &Path,
    batches: &mut RowBatches,
) -> Result<(NoteTranscriptOutcome, Option<ProblemKind>), RowFault> {
    let jobs =
        job_from_legacy(&row.legacy).map_err(|error| RowFault::Problem(ProblemKind::Row(error)))?;
    let (input_file, stream_key) = input_file(input_kind, &row.input_path)?;
    let created_at = timestamp("created_at", &row.created_at)?;
    let meeting = LegacyMeetingRecord {
        legacy_id: jobs.legacy_id,
        source_kind: jobs.source_kind,
        input_kind,
        stream_key: stream_key.clone(),
        input_file,
        title: row.title.clone(),
        started_at: timestamp("started_at", &row.started_at)?,
        input_revision: jobs.input_revision,
        jobs: jobs.jobs,
        mc_created_at: created_at,
        mc_updated_at: timestamp("updated_at", &row.legacy.updated_at)?,
    };
    let calendar = calendar_records(row, jobs.legacy_id, &stream_key, created_at)?;
    let extraction = extraction_record(row, jobs.legacy_id)?;
    let note = note_records(row, jobs.legacy_id, vault_dir).await?;
    let note_meeting = NoteMeeting {
        legacy_id: jobs.legacy_id,
        input_kind,
        started_at: meeting.started_at,
        title: row.title.as_deref(),
    };
    let transcript = note_transcript::for_row(note.as_ref(), vault_dir, &note_meeting)
        .await
        .map_err(RowFault::Fatal)?;
    batches.meetings.push(ImportRecord::LegacyMeeting(meeting));
    if let Some((observation, found)) = calendar {
        batches.calendar_observations.push(observation);
        batches.calendar_matches.push(found);
    }
    batches.extractions.extend(extraction);
    match note {
        Some(NoteOwnership::Owned(projection)) => {
            batches
                .projections
                .push(ImportRecord::Projection(projection));
        }
        Some(NoteOwnership::Deleted(tombstone)) => {
            batches.tombstones.push(ImportRecord::Tombstone(tombstone));
        }
        None => {}
    }
    Ok(batches.add_transcript(transcript))
}

pub(crate) const fn column(field: &'static str, reason: &'static str) -> ColumnFault {
    ColumnFault { field, reason }
}

pub(crate) fn timestamp(field: &'static str, text: &str) -> Result<Timestamp, ColumnFault> {
    text.parse()
        .map_err(|_| column(field, "is not an RFC 3339 UTC time"))
}

/// `input_path` is absolute under the live data folder. Keeps `<folder>/<file>` and the file
/// stem, which is the call id.
pub(crate) fn input_file(
    kind: LegacyInputKind,
    input_path: &str,
) -> Result<(String, String), ColumnFault> {
    let (folder, extension) = match kind {
        LegacyInputKind::BrowserCallLog => ("browser-calls", ".jsonl"),
        LegacyInputKind::SlackHuddleLog => ("huddles", ".jsonl"),
    };
    let mismatch = || column("input_path", "is not in the folder its input_kind names");
    let mut parts = input_path.rsplit('/');
    let file = parts.next().ok_or_else(mismatch)?;
    if parts.next() != Some(folder) {
        return Err(mismatch());
    }
    let stem = file.strip_suffix(extension).ok_or_else(mismatch)?;
    Ok((format!("{folder}/{file}"), stem.to_owned()))
}

fn extraction_record(
    row: &McRow,
    legacy_id: LegacyMeetingId,
) -> Result<Option<ImportRecord>, ColumnFault> {
    let Some(extraction_json) = &row.extraction_json else {
        return Ok(None);
    };
    if serde_json::from_str::<serde_json::Value>(extraction_json).is_err() {
        return Err(column("extraction_json", "is not JSON"));
    }
    let provider = row
        .extraction_provider
        .as_deref()
        .ok_or_else(|| column("extraction_provider", "is empty beside an extraction"))?
        .parse()
        .map_err(|_| column("extraction_provider", "is not claude-code/sonnet"))?;
    Ok(Some(ImportRecord::Extraction(ExtractionRecord {
        legacy_id,
        provider,
        pipeline_version: PipelineVersion::mc_legacy(),
        extraction_json: extraction_json.clone(),
    })))
}
