//! Transcripts read from mc's notes (decision 99): one `meeting_transcripts` row per meeting, at
//! the meeting's current input revision, with provenance `mc_note`. An imported meeting has no
//! `meeting_inputs` row, and the provenance tells the store's input check to skip it.

use lifefs_import_mc::records::TranscriptRecord;
use sqlx::PgConnection;

use crate::error::ImportResult;
use crate::mc_rows::check_all_found;
use lifefs_store::Error;

pub(super) async fn write_transcripts(
    connection: &mut PgConnection,
    records: &[&TranscriptRecord],
) -> ImportResult<()> {
    if records.is_empty() {
        return Ok(());
    }
    let legacy_ids: Vec<i64> = records
        .iter()
        .map(|record| record.legacy_id.as_i64())
        .collect();
    let versions: Vec<&str> = records
        .iter()
        .map(|record| record.pipeline_version.as_str())
        .collect();
    let segment_counts: Vec<i32> = records
        .iter()
        .map(|record| i32::try_from(record.segment_count).unwrap_or(i32::MAX))
        .collect();
    let durations: Vec<i64> = records.iter().map(|record| record.duration_ms).collect();
    let digests: Vec<Vec<u8>> = records
        .iter()
        .map(|record| record.transcript_sha256.as_bytes().to_vec())
        .collect();
    let transcripts: Vec<serde_json::Value> = records
        .iter()
        .map(|record| record.transcript.clone())
        .collect();
    // mc wrote a note only for a transcript it kept, so the verdict is `kept`. A meeting the
    // owner deleted gets no transcript: a purge may have left an edited note on disk, and its
    // content must not come back (decision 65).
    // No ON CONFLICT: the ledger lets each key through once, so a stored row here means the
    // meeting already has a transcript from elsewhere, and the batch fails loudly.
    let row = sqlx::query!(
        r#"WITH targets AS (
             SELECT m.id, m.input_revision, o.*,
                    EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id)
                      AS is_deleted
             FROM UNNEST($1::bigint[], $2::text[], $3::int[], $4::bigint[], $5::bytea[],
                         $6::jsonb[])
               AS o(legacy_id, pipeline_version, segment_count, duration_ms, transcript_sha256,
                    transcript)
             JOIN legacy_mc_meetings l ON l.legacy_mc_id = o.legacy_id
             JOIN meetings m ON m.id = l.meeting_id),
           inserted AS (
             INSERT INTO meeting_transcripts (meeting_id, input_revision, pipeline_version,
                                              verdict, segment_count, duration_ms,
                                              transcript_sha256, transcript, provenance)
             SELECT id, input_revision, pipeline_version, 'kept', segment_count, duration_ms,
                    transcript_sha256, transcript, 'mc_note'
             FROM targets WHERE NOT is_deleted
             RETURNING 1)
           SELECT (SELECT count(*) FROM inserted) AS "inserted!",
                  (SELECT count(*) FROM targets WHERE is_deleted) AS "deleted!""#,
        &legacy_ids,
        &versions as &[&str],
        &segment_counts,
        &durations,
        &digests,
        &transcripts,
    )
    .fetch_one(&mut *connection)
    .await?;
    let found = u64::try_from(row.inserted + row.deleted).map_err(|_| Error::Corrupt {
        field: "transcript count",
    })?;
    check_all_found(connection, &legacy_ids, found).await
}
