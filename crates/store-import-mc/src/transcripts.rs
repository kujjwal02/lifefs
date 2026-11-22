//! Transcripts read from mc's notes (decision 99): one `meeting_transcripts` row per meeting, at
//! the meeting's current input revision, with provenance `mc_note`, and how mc transcribed it in
//! `legacy_mc_transcriptions`. An imported meeting has no `meeting_inputs` row, and the
//! provenance tells the store's input check to skip it.
//!
//! Each record gets its own outcome. A meeting the owner deleted gets nothing: a purge may have
//! left an edited note on disk, and its content must not come back (decision 65). A meeting that
//! already has a transcript, such as a call lifefs captured too that mc's row joined, keeps it.

use lifefs_import_mc::records::{NoteTranscriptionRecord, TranscriptRecord};
use lifefs_import_mc::{SkipReason, WriteOutcome};
use sqlx::PgConnection;

use crate::error::ImportResult;
use crate::mc_rows::check_all_found;
use lifefs_store::Error;

/// One outcome per record, in order: inserted, or skipped by a store rule.
pub(super) async fn write_transcripts(
    connection: &mut PgConnection,
    records: &[&TranscriptRecord],
) -> ImportResult<Vec<WriteOutcome>> {
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let columns = TranscriptColumns::of(records)?;
    // mc wrote a note only for a transcript it kept, so the verdict is `kept`.
    let rows = sqlx::query!(
        r#"WITH targets AS (
             SELECT m.id, m.input_revision, o.*,
                    EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id)
                      AS is_deleted
             FROM UNNEST($1::bigint[], $2::text[], $3::int[], $4::bigint[], $5::bytea[],
                         $6::jsonb[])
               WITH ORDINALITY
               AS o(legacy_id, pipeline_version, segment_count, duration_ms, transcript_sha256,
                    transcript, position)
             JOIN legacy_mc_meetings l ON l.legacy_mc_id = o.legacy_id
             JOIN meetings m ON m.id = l.meeting_id),
           inserted AS (
             INSERT INTO meeting_transcripts (meeting_id, input_revision, pipeline_version,
                                              verdict, segment_count, duration_ms,
                                              transcript_sha256, transcript, provenance)
             SELECT id, input_revision, pipeline_version, 'kept', segment_count, duration_ms,
                    transcript_sha256, transcript, 'mc_note'
             FROM targets WHERE NOT is_deleted
             ON CONFLICT (meeting_id, input_revision) DO NOTHING
             RETURNING meeting_id)
           SELECT t.is_deleted AS "is_deleted!",
                  i.meeting_id IS NOT NULL AS "is_inserted!"
           FROM targets t LEFT JOIN inserted i ON i.meeting_id = t.id
           ORDER BY t.position"#,
        &columns.legacy_ids,
        &columns.versions as &[&str],
        &columns.segment_counts,
        &columns.durations,
        &columns.digests,
        &columns.transcripts,
    )
    .fetch_all(&mut *connection)
    .await?;
    let outcomes: Vec<WriteOutcome> = rows
        .iter()
        .map(|row| outcome(row.is_deleted, row.is_inserted))
        .collect();
    check_all_found(connection, &columns.legacy_ids, outcomes.len() as u64).await?;
    Ok(outcomes)
}

/// The transcript records as one array per column.
struct TranscriptColumns<'a> {
    legacy_ids: Vec<i64>,
    versions: Vec<&'a str>,
    segment_counts: Vec<i32>,
    durations: Vec<i64>,
    digests: Vec<Vec<u8>>,
    transcripts: Vec<serde_json::Value>,
}

impl<'a> TranscriptColumns<'a> {
    fn of(records: &[&'a TranscriptRecord]) -> Result<Self, Error> {
        let legacy_ids: Vec<i64> = records
            .iter()
            .map(|record| record.legacy_id.as_i64())
            .collect();
        let versions: Vec<&str> = records
            .iter()
            .map(|record| record.pipeline_version.as_str())
            .collect();
        let segment_counts = records
            .iter()
            .map(|record| {
                i32::try_from(record.segment_count).map_err(|_| Error::Invalid {
                    field: "segment_count",
                    reason: "larger than an int",
                })
            })
            .collect::<Result<Vec<i32>, Error>>()?;
        let durations: Vec<i64> = records.iter().map(|record| record.duration_ms).collect();
        let digests: Vec<Vec<u8>> = records
            .iter()
            .map(|record| record.transcript_sha256.as_bytes().to_vec())
            .collect();
        let transcripts: Vec<serde_json::Value> = records
            .iter()
            .map(|record| record.transcript.clone())
            .collect();
        Ok(Self {
            legacy_ids,
            versions,
            segment_counts,
            durations,
            digests,
            transcripts,
        })
    }
}

/// One outcome per record, in order, by the rules of [`write_transcripts`]. A transcription
/// describes only the transcript mc's note gave, so a meeting with another transcript gets none.
pub(super) async fn write_transcriptions(
    connection: &mut PgConnection,
    records: &[&NoteTranscriptionRecord],
) -> ImportResult<Vec<WriteOutcome>> {
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let legacy_ids: Vec<i64> = records
        .iter()
        .map(|record| record.legacy_id.as_i64())
        .collect();
    let transcriptions = records
        .iter()
        .map(|record| serde_json::to_value(&record.transcription))
        .collect::<Result<Vec<_>, _>>()
        .map_err(Error::from)?;
    let rows = sqlx::query!(
        r#"WITH targets AS (
             SELECT l.meeting_id, o.*,
                    EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = l.meeting_id)
                      AS is_deleted,
                    EXISTS (SELECT 1 FROM meeting_transcripts t
                            WHERE t.meeting_id = m.id AND t.input_revision = m.input_revision
                              AND t.provenance <> 'mc_note') AS has_other_transcript,
                    EXISTS (SELECT 1 FROM legacy_mc_transcriptions x
                            WHERE x.meeting_id = l.meeting_id) AS is_stored
             FROM UNNEST($1::bigint[], $2::jsonb[]) WITH ORDINALITY
               AS o(legacy_id, transcription, position)
             JOIN legacy_mc_meetings l ON l.legacy_mc_id = o.legacy_id
             JOIN meetings m ON m.id = l.meeting_id),
           inserted AS (
             INSERT INTO legacy_mc_transcriptions (meeting_id, transcription)
             SELECT meeting_id, transcription FROM targets
             WHERE NOT is_deleted AND NOT has_other_transcript AND NOT is_stored
             RETURNING meeting_id)
           SELECT t.is_deleted AS "is_deleted!", t.is_stored AS "is_stored!",
                  i.meeting_id IS NOT NULL AS "is_inserted!"
           FROM targets t LEFT JOIN inserted i ON i.meeting_id = t.meeting_id
           ORDER BY t.position"#,
        &legacy_ids,
        &transcriptions,
    )
    .fetch_all(&mut *connection)
    .await?;
    // The row exists only under a claimed ledger key, which never reaches this insert, so a
    // stored row means the ledger and the table disagree.
    if rows.iter().any(|row| row.is_stored) {
        return Err(Error::Corrupt {
            field: "legacy_mc_transcriptions",
        }
        .into());
    }
    let outcomes: Vec<WriteOutcome> = rows
        .iter()
        .map(|row| outcome(row.is_deleted, row.is_inserted))
        .collect();
    check_all_found(connection, &legacy_ids, outcomes.len() as u64).await?;
    Ok(outcomes)
}

const fn outcome(is_deleted: bool, is_inserted: bool) -> WriteOutcome {
    match (is_deleted, is_inserted) {
        (true, _) => WriteOutcome::Skipped(SkipReason::MeetingDeleted),
        (false, true) => WriteOutcome::Inserted,
        (false, false) => WriteOutcome::Skipped(SkipReason::MeetingHasTranscript),
    }
}
