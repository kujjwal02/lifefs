//! What hangs off an mc meeting: the frozen calendar match, the extraction, the note projection
//! and the tombstone of a deleted note. One statement per kind and batch; each finds its meeting
//! through `legacy_mc_meetings`, which the batch's meetings were written to first.

use lifefs_core::{ClosedSet, SourceKind};
use std::collections::BTreeSet;

use lifefs_core::legacy::LegacyMeetingId;
use lifefs_import_mc::records::{
    CalendarMatchOutcome, CalendarMatchRecord, ExtractionProvider, ExtractionRecord,
    ProjectionRecord, TombstoneRecord,
};
use sqlx::PgConnection;

use crate::error::{ImportError, ImportResult};
use lifefs_store::Error;

/// The invitees come from the match's snapshot observation, which the batch before stored:
/// `event.invited[].name`, or `event.attendees[].name` in older snapshots. A `no_event` snapshot
/// has no event, so no invitees. A match whose snapshot is not stored fails the batch: its
/// invitees would be lost.
pub(super) async fn write_calendar_matches(
    connection: &mut PgConnection,
    records: &[&CalendarMatchRecord],
) -> ImportResult<()> {
    if records.is_empty() {
        return Ok(());
    }
    let legacy_ids: Vec<i64> = records
        .iter()
        .map(|record| record.legacy_id.as_i64())
        .collect();
    let external_ids: Vec<&str> = records
        .iter()
        .map(|record| record.observation_external_id.as_str())
        .collect();
    let mut outcomes = Vec::with_capacity(records.len());
    let mut accounts = Vec::with_capacity(records.len());
    let mut event_ids = Vec::with_capacity(records.len());
    let mut titles = Vec::with_capacity(records.len());
    for record in records {
        let (outcome, account, event_id, title) = match &record.outcome {
            CalendarMatchOutcome::Matched {
                account,
                event_id,
                title,
            } => (
                "matched",
                Some(account.as_str()),
                Some(event_id.as_str()),
                title.as_deref(),
            ),
            CalendarMatchOutcome::NoEvent => ("no_event", None, None, None),
        };
        outcomes.push(outcome);
        accounts.push(account);
        event_ids.push(event_id);
        titles.push(title);
    }
    let written = sqlx::query!(
        r#"INSERT INTO calendar_matches (meeting_id, observation_external_id, outcome, account,
                                        event_id, title, invited_names)
           SELECT l.meeting_id, o.external_id, o.outcome, o.account, o.event_id, o.title,
                  COALESCE(jsonb_path_query_array(
                    COALESCE(s.body->'event'->'invited', s.body->'event'->'attendees'),
                    '$[*].name ? (@.type() == "string")'), '[]')
           FROM UNNEST($1::bigint[], $2::text[], $3::text[], $4::text[], $5::text[], $6::text[])
             AS o(legacy_id, external_id, outcome, account, event_id, title)
           JOIN legacy_mc_meetings l ON l.legacy_mc_id = o.legacy_id
           JOIN observations s ON s.source_id = $7 AND s.external_id = o.external_id"#,
        &legacy_ids,
        &external_ids as &[&str],
        &outcomes as &[&str],
        &accounts as &[Option<&str>],
        &event_ids as &[Option<&str>],
        &titles as &[Option<&str>],
        SourceKind::McLegacy.as_str(),
    )
    .execute(&mut *connection)
    .await?;
    let written = written.rows_affected();
    check_matches_found(connection, records, &legacy_ids, &external_ids, written).await
}

/// A calendar match inserts nothing when its mc meeting or its snapshot was not stored. When
/// matches went missing, names the first such meeting.
async fn check_matches_found(
    connection: &mut PgConnection,
    records: &[&CalendarMatchRecord],
    legacy_ids: &[i64],
    external_ids: &[&str],
    rows_written: u64,
) -> ImportResult<()> {
    if rows_written == legacy_ids.len() as u64 {
        return Ok(());
    }
    if let Some(missing) = missing_meeting(&mut *connection, legacy_ids).await? {
        return Err(ImportError::LegacyMeetingNotFound(missing));
    }
    let stored: Vec<String> = sqlx::query_scalar!(
        "SELECT external_id FROM observations WHERE source_id = $1 AND external_id = ANY($2)",
        SourceKind::McLegacy.as_str(),
        external_ids as &[&str],
    )
    .fetch_all(connection)
    .await?;
    let missing = records
        .iter()
        .find(|record| !stored.contains(&record.observation_external_id))
        .ok_or(Error::Corrupt {
            field: "calendar matches written",
        })?;
    Err(ImportError::CalendarSnapshotNotFound(missing.legacy_id))
}

pub(super) async fn write_extractions(
    connection: &mut PgConnection,
    records: &[&ExtractionRecord],
) -> ImportResult<()> {
    if records.is_empty() {
        return Ok(());
    }
    let legacy_ids: Vec<i64> = records
        .iter()
        .map(|record| record.legacy_id.as_i64())
        .collect();
    let providers: Vec<&str> = records
        .iter()
        .map(|record| match record.provider {
            ExtractionProvider::ClaudeCodeSonnet => "claude-code/sonnet",
        })
        .collect();
    let versions: Vec<&str> = records
        .iter()
        .map(|record| record.pipeline_version.as_str())
        .collect();
    let extractions: Vec<&str> = records
        .iter()
        .map(|record| record.extraction_json.as_str())
        .collect();
    let written = sqlx::query!(
        "INSERT INTO legacy_extractions (meeting_id, provider, pipeline_version, extraction_json)
         SELECT l.meeting_id, o.provider, o.pipeline_version, o.extraction_json
         FROM UNNEST($1::bigint[], $2::text[], $3::text[], $4::text[])
           AS o(legacy_id, provider, pipeline_version, extraction_json)
         JOIN legacy_mc_meetings l ON l.legacy_mc_id = o.legacy_id",
        &legacy_ids,
        &providers as &[&str],
        &versions as &[&str],
        &extractions as &[&str],
    )
    .execute(&mut *connection)
    .await?;
    check_all_found(connection, &legacy_ids, written.rows_affected()).await
}

pub(super) async fn write_projections(
    connection: &mut PgConnection,
    records: &[&ProjectionRecord],
) -> ImportResult<()> {
    if records.is_empty() {
        return Ok(());
    }
    let legacy_ids: Vec<i64> = records
        .iter()
        .map(|record| record.legacy_id.as_i64())
        .collect();
    let note_paths: Vec<&str> = records
        .iter()
        .map(|record| record.note_path.as_str())
        .collect();
    let note_digests: Vec<Vec<u8>> = records
        .iter()
        .map(|record| record.note_sha256.as_bytes().to_vec())
        .collect();
    let pending = pending_lists(records);
    let versions: Vec<&str> = records
        .iter()
        .map(|record| record.pipeline_version.as_str())
        .collect();
    let (section_paths, sections, section_digests) = section_columns(records);
    let written = sqlx::query_scalar!(
        r#"WITH inserted AS (
             INSERT INTO projections (meeting_id, note_path, note_sha256, pending_sha256s,
                                      pipeline_version)
             SELECT l.meeting_id, o.note_path, o.note_sha256,
                    ARRAY(SELECT decode(hex, 'hex')
                          FROM unnest(string_to_array(NULLIF(o.pending, ''), ',')) AS hex),
                    o.pipeline_version
             FROM UNNEST($1::bigint[], $2::text[], $3::bytea[], $4::text[], $5::text[])
               AS o(legacy_id, note_path, note_sha256, pending, pipeline_version)
             JOIN legacy_mc_meetings l ON l.legacy_mc_id = o.legacy_id
             RETURNING id, note_path),
           sections AS (
             INSERT INTO projection_sections (projection_id, section, sha256)
             SELECT i.id, s.section, s.sha256
             FROM UNNEST($6::text[], $7::text[], $8::bytea[]) AS s(note_path, section, sha256)
             JOIN inserted i ON i.note_path = s.note_path)
           SELECT count(*) AS "written!" FROM inserted"#,
        &legacy_ids,
        &note_paths as &[&str],
        &note_digests,
        &pending,
        &versions as &[&str],
        &section_paths as &[&str],
        &sections as &[&str],
        &section_digests,
    )
    .fetch_one(&mut *connection)
    .await?;
    let written = u64::try_from(written).map_err(|_| Error::Corrupt {
        field: "projection count",
    })?;
    check_all_found(connection, &legacy_ids, written).await
}

/// A list per row cannot go through UNNEST (Postgres arrays are rectangular), so each row's
/// pending hashes travel as one comma-separated hex string.
fn pending_lists(records: &[&ProjectionRecord]) -> Vec<String> {
    records
        .iter()
        .map(|record| {
            record
                .pending_note_sha256s
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect()
}

/// One row per section across all projections: note path, section name, digest.
fn section_columns<'a>(
    records: &[&'a ProjectionRecord],
) -> (Vec<&'a str>, Vec<&'static str>, Vec<Vec<u8>>) {
    let mut paths = Vec::new();
    let mut sections = Vec::new();
    let mut digests = Vec::new();
    for record in records {
        for section in &record.sections {
            paths.push(record.note_path.as_str());
            sections.push(section.section.as_str());
            digests.push(section.sha256.as_bytes().to_vec());
        }
    }
    (paths, sections, digests)
}

pub(super) async fn write_tombstones(
    connection: &mut PgConnection,
    records: &[&TombstoneRecord],
) -> ImportResult<()> {
    if records.is_empty() {
        return Ok(());
    }
    let note_paths: Vec<&str> = records
        .iter()
        .map(|record| record.note_path.as_str())
        .collect();
    let legacy_ids: Vec<i64> = records
        .iter()
        .map(|record| record.legacy_id.as_i64())
        .collect();
    sqlx::query!(
        "INSERT INTO projection_tombstones (note_path, legacy_mc_id)
         SELECT * FROM UNNEST($1::text[], $2::bigint[])",
        &note_paths as &[&str],
        &legacy_ids,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// A row whose mc meeting was not imported inserts nothing. When rows went missing, names the
/// first such meeting.
pub(super) async fn check_all_found(
    connection: &mut PgConnection,
    legacy_ids: &[i64],
    rows_written: u64,
) -> ImportResult<()> {
    if rows_written == legacy_ids.len() as u64 {
        return Ok(());
    }
    let missing = missing_meeting(connection, legacy_ids)
        .await?
        .ok_or(Error::Corrupt {
            field: "rows written per mc meeting",
        })?;
    Err(ImportError::LegacyMeetingNotFound(missing))
}

/// The first of `legacy_ids` whose mc meeting was not imported.
async fn missing_meeting(
    connection: &mut PgConnection,
    legacy_ids: &[i64],
) -> ImportResult<Option<LegacyMeetingId>> {
    let wanted: BTreeSet<i64> = legacy_ids.iter().copied().collect();
    let found: Vec<i64> = sqlx::query_scalar!(
        "SELECT legacy_mc_id FROM legacy_mc_meetings WHERE legacy_mc_id = ANY($1)",
        &wanted.iter().copied().collect::<Vec<_>>(),
    )
    .fetch_all(connection)
    .await?;
    Ok(wanted
        .into_iter()
        .find(|id| !found.contains(id))
        .map(LegacyMeetingId::from_i64))
}
