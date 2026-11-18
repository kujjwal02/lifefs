//! Imported observations, written in bulk: one statement per chunk inserts the rows and their
//! search documents. Same rules as `Store::put_observation`, at import volume.

use lifefs_core::{ClosedSet, ObservationId};
use lifefs_import_mc::WriteOutcome;
use lifefs_import_mc::records::ObservationRecord;
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use super::ledger::CHUNK_ROWS;
use lifefs_store::import::{check_key, search_text, to_db};
use lifefs_store::{Error, Result};

/// Writes observations new to the ledger. Each is `Inserted`, or `Conflict` when the
/// observations table already holds other bytes under its key.
pub(super) async fn insert(
    connection: &mut PgConnection,
    records: &[&ObservationRecord],
) -> Result<Vec<WriteOutcome>> {
    let mut outcomes = Vec::with_capacity(records.len());
    for chunk in records.chunks(CHUNK_ROWS) {
        outcomes.extend(insert_chunk(&mut *connection, chunk).await?);
    }
    Ok(outcomes)
}

struct Columns<'a> {
    ids: Vec<Uuid>,
    source_kinds: Vec<&'static str>,
    external_ids: Vec<&'a str>,
    stream_keys: Vec<&'a str>,
    observed_at: Vec<OffsetDateTime>,
    digests: Vec<Vec<u8>>,
    raws: Vec<&'a str>,
    search_texts: Vec<String>,
}

fn columns<'a>(chunk: &[&'a ObservationRecord]) -> Result<Columns<'a>> {
    let mut columns = Columns {
        ids: Vec::with_capacity(chunk.len()),
        source_kinds: Vec::with_capacity(chunk.len()),
        external_ids: Vec::with_capacity(chunk.len()),
        stream_keys: Vec::with_capacity(chunk.len()),
        observed_at: Vec::with_capacity(chunk.len()),
        digests: Vec::with_capacity(chunk.len()),
        raws: Vec::with_capacity(chunk.len()),
        search_texts: Vec::with_capacity(chunk.len()),
    };
    for record in chunk {
        check_key(&record.external_id, "external_id")?;
        check_key(&record.stream_key, "stream_key")?;
        let body: serde_json::Value =
            serde_json::from_str(&record.raw).map_err(|_| Error::Invalid {
                field: "raw",
                reason: "not a JSON document",
            })?;
        columns.ids.push(ObservationId::mint().as_uuid());
        columns.source_kinds.push(record.source_kind.as_str());
        columns.external_ids.push(&record.external_id);
        columns.stream_keys.push(&record.stream_key);
        columns
            .observed_at
            .push(to_db(record.observed_at, "observed_at")?);
        columns
            .digests
            .push(record.content_sha256.as_bytes().to_vec());
        columns.raws.push(&record.raw);
        columns.search_texts.push(search_text(&body));
    }
    Ok(columns)
}

async fn insert_chunk(
    connection: &mut PgConnection,
    chunk: &[&ObservationRecord],
) -> Result<Vec<WriteOutcome>> {
    let columns = columns(chunk)?;
    // The final SELECT sees the snapshot from before the insert: it returns only the offers
    // whose key was already stored, with that row's id and whether the bytes match.
    let stored = sqlx::query!(
        r#"WITH offered AS (
             SELECT * FROM UNNEST($1::uuid[], $2::text[], $3::text[], $4::text[],
                                  $5::timestamptz[], $6::bytea[], $7::text[], $8::text[])
               WITH ORDINALITY AS o(id, source_kind, external_id, stream_key, observed_at,
                                    content_sha256, raw, search_text, position)),
           inserted AS (
             INSERT INTO observations (id, source_kind, source_id, external_id, stream_key,
                                       observed_at, content_sha256, raw, body)
             SELECT id, source_kind, source_kind, external_id, stream_key, observed_at,
                    content_sha256, convert_to(raw, 'UTF8'), raw::jsonb
             FROM offered
             ON CONFLICT (source_id, external_id) DO NOTHING
             RETURNING id),
           indexed AS (
             INSERT INTO search_documents (field, observation_id, body)
             SELECT 'observation', o.id, o.search_text FROM offered o JOIN inserted i ON i.id = o.id
             RETURNING observation_id)
           SELECT o.position AS "position!", s.id AS "stored_id!",
                  s.content_sha256 = o.content_sha256 AS "is_same!"
           FROM offered o
           JOIN observations s ON s.source_id = o.source_kind AND s.external_id = o.external_id
           WHERE NOT EXISTS (SELECT 1 FROM inserted i WHERE i.id = o.id)"#,
        &columns.ids,
        &columns.source_kinds as &[&str],
        &columns.external_ids as &[&str],
        &columns.stream_keys as &[&str],
        &columns.observed_at,
        &columns.digests,
        &columns.raws as &[&str],
        &columns.search_texts,
    )
    .fetch_all(&mut *connection)
    .await?;
    let mut outcomes = vec![WriteOutcome::Inserted; chunk.len()];
    for row in stored {
        if row.is_same {
            continue;
        }
        let index = usize::try_from(row.position - 1).map_err(|_| Error::Corrupt {
            field: "observation position",
        })?;
        let (Some(slot), Some(digest)) = (outcomes.get_mut(index), columns.digests.get(index))
        else {
            return Err(Error::Corrupt {
                field: "observation position",
            });
        };
        *slot = WriteOutcome::Conflict;
        record_conflict(&mut *connection, row.stored_id, digest).await?;
    }
    Ok(outcomes)
}

async fn record_conflict(
    connection: &mut PgConnection,
    stored: Uuid,
    offered: &[u8],
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO observation_conflicts (observation_id, offered_sha256)
         VALUES ($1, $2) ON CONFLICT DO NOTHING",
        stored,
        offered,
    )
    .execute(connection)
    .await?;
    Ok(())
}
