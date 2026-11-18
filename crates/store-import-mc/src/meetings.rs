//! Imported mc meetings with their jobs: three statements per batch, whatever its size.

use lifefs_core::{ClosedSet, MeetingId, PipelineVersion};
use lifefs_import_mc::records::LegacyMeetingRecord;
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use lifefs_store::import::{ImportedJob, check_key, insert_imported_jobs, to_db};
use lifefs_store::{Error, Result};

/// Writes mc's meetings, their legacy rows, then all their jobs. A meeting whose source and
/// stream already exist is reused.
pub(super) async fn write_meetings(
    connection: &mut PgConnection,
    records: &[&LegacyMeetingRecord],
) -> Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    let meetings = insert_meetings(&mut *connection, records).await?;
    insert_legacy_rows(&mut *connection, records, &meetings).await?;
    let jobs: Vec<ImportedJob<'_>> = records
        .iter()
        .zip(&meetings)
        .flat_map(|(record, meeting)| {
            record.jobs.iter().map(|job| ImportedJob {
                meeting: *meeting,
                kind: job.kind,
                progress: &job.progress,
            })
        })
        .collect();
    insert_imported_jobs(connection, &jobs).await
}

/// One meeting id per record, in order.
async fn insert_meetings(
    connection: &mut PgConnection,
    records: &[&LegacyMeetingRecord],
) -> Result<Vec<MeetingId>> {
    let mut ids = Vec::with_capacity(records.len());
    let mut sources = Vec::with_capacity(records.len());
    let mut streams = Vec::with_capacity(records.len());
    let mut titles = Vec::with_capacity(records.len());
    let mut started = Vec::with_capacity(records.len());
    let mut revisions = Vec::with_capacity(records.len());
    for record in records {
        check_key(&record.stream_key, "stream_key")?;
        ids.push(MeetingId::mint().as_uuid());
        sources.push(record.source_kind.as_str());
        streams.push(record.stream_key.as_str());
        titles.push(record.title.as_deref());
        started.push(to_db(record.started_at, "started_at")?);
        revisions.push(record.input_revision.as_i64());
    }
    let pipeline_version = PipelineVersion::mc_legacy();
    // The final SELECT reads the snapshot from before the insert, so it takes the id from
    // `inserted` for a new meeting and from `meetings` for an existing one.
    let rows = sqlx::query!(
        r#"WITH offered AS (
             SELECT * FROM UNNEST($1::uuid[], $2::text[], $3::text[], $4::text[],
                                  $5::timestamptz[], $6::bigint[])
               WITH ORDINALITY AS o(id, source_kind, stream_key, title, started_at,
                                    input_revision, position)),
           inserted AS (
             INSERT INTO meetings (id, source_kind, source_id, stream_key, title, started_at,
                                   input_revision, pipeline_version)
             SELECT id, source_kind, source_kind, stream_key, title, started_at, input_revision,
                    $7
             FROM offered
             ON CONFLICT (source_id, stream_key) DO NOTHING
             RETURNING id, title),
           indexed AS (
             INSERT INTO search_documents (field, meeting_id, body)
             SELECT 'title', id, title FROM inserted WHERE title IS NOT NULL)
           SELECT o.position AS "position!", COALESCE(i.id, m.id) AS "id!"
           FROM offered o
           LEFT JOIN inserted i ON i.id = o.id
           LEFT JOIN meetings m ON m.source_id = o.source_kind AND m.stream_key = o.stream_key
           ORDER BY o.position"#,
        &ids,
        &sources as &[&str],
        &streams as &[&str],
        &titles as &[Option<&str>],
        &started as &[OffsetDateTime],
        &revisions,
        pipeline_version.as_str(),
    )
    .fetch_all(connection)
    .await?;
    if rows.len() != records.len() {
        return Err(Error::Corrupt {
            field: "imported meeting ids",
        });
    }
    Ok(rows
        .into_iter()
        .map(|row| MeetingId::from_uuid(row.id))
        .collect())
}

async fn insert_legacy_rows(
    connection: &mut PgConnection,
    records: &[&LegacyMeetingRecord],
    meetings: &[MeetingId],
) -> Result<()> {
    let meeting_ids: Vec<Uuid> = meetings.iter().map(|meeting| meeting.as_uuid()).collect();
    let legacy_ids: Vec<i64> = records
        .iter()
        .map(|record| record.legacy_id.as_i64())
        .collect();
    let input_kinds: Vec<&str> = records
        .iter()
        .map(|record| record.input_kind.as_str())
        .collect();
    let input_files: Vec<&str> = records
        .iter()
        .map(|record| record.input_file.as_str())
        .collect();
    let created = records
        .iter()
        .map(|record| to_db(record.mc_created_at, "mc_created_at"))
        .collect::<Result<Vec<_>>>()?;
    let updated = records
        .iter()
        .map(|record| to_db(record.mc_updated_at, "mc_updated_at"))
        .collect::<Result<Vec<_>>>()?;
    sqlx::query!(
        "INSERT INTO legacy_mc_meetings (meeting_id, legacy_mc_id, input_kind, input_file,
                                         mc_created_at, mc_updated_at)
         SELECT * FROM UNNEST($1::uuid[], $2::bigint[], $3::text[], $4::text[],
                              $5::timestamptz[], $6::timestamptz[])",
        &meeting_ids,
        &legacy_ids,
        &input_kinds as &[&str],
        &input_files as &[&str],
        &created,
        &updated,
    )
    .execute(connection)
    .await?;
    Ok(())
}
