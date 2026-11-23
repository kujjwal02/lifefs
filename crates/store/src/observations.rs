//! Layer 1. An observation is written once. The same bytes again change nothing; other bytes
//! under the same key are recorded as a conflict and never applied (cutover section 3).

use jiff::Timestamp;
use lifefs_core::{ClosedSet, ObservationId, SourceKind};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Error, Result, Store, clock};

const MAX_KEY_CHARS: usize = 512;
/// Postgres refuses a `tsvector` over 1 MiB; text past this is not indexed.
const MAX_SEARCH_TEXT_BYTES: usize = 512 * 1024;

/// One observation as a source hands it over.
#[derive(Debug, Clone)]
pub struct NewObservation {
    pub source_kind: SourceKind,
    /// Unique within the source, such as `<log stem>:<line no>`.
    pub external_id: String,
    /// The stream it belongs to, such as the call's log stem.
    pub stream_key: String,
    pub observed_at: Timestamp,
    /// The source's record as it sent it, a JSON document: an upload's `payload`, an import's
    /// line. The content hash covers these bytes, so both paths agree on one record.
    pub raw: Vec<u8>,
}

/// What [`Store::put_observation`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservationWrite {
    Inserted(ObservationId),
    /// The same bytes were stored before.
    Unchanged(ObservationId),
    /// Other bytes are stored under this key. The stored row stays; the offer is recorded in
    /// `observation_conflicts`.
    Conflict(ObservationId),
}

impl Store {
    /// Writes one observation, idempotently by `(source_id, external_id)` and content hash.
    ///
    /// # Errors
    /// Returns [`Error::Invalid`] for an empty or over-long key or bytes that are not JSON,
    /// and [`Error::Database`] when the write fails.
    pub async fn put_observation(&self, new: &NewObservation) -> Result<ObservationWrite> {
        let mut transaction = self.pool.begin().await?;
        let written = put_in(&mut transaction, new).await?;
        transaction.commit().await?;
        Ok(written)
    }
}

/// [`Store::put_observation`] inside the caller's transaction, so a call book update commits
/// with the observation or not at all.
pub(crate) async fn put_in(
    transaction: &mut PgConnection,
    new: &NewObservation,
) -> Result<ObservationWrite> {
    check_key(&new.external_id, "external_id")?;
    check_key(&new.stream_key, "stream_key")?;
    let body: serde_json::Value = serde_json::from_slice(&new.raw).map_err(|_| Error::Invalid {
        field: "raw",
        reason: "not a JSON document",
    })?;
    let sha256 = Sha256::digest(&new.raw).to_vec();
    // A concurrent writer of the same key can hide its row from this statement's snapshot,
    // so a second statement, with a new snapshot, sees it.
    let mut outcome = write(&mut *transaction, new, &body, &sha256).await?;
    if outcome.is_none() {
        outcome = write(&mut *transaction, new, &body, &sha256).await?;
    }
    let Some((kind, id)) = outcome else {
        return Err(Error::Corrupt {
            field: "observation write race",
        });
    };
    let id_value = ObservationId::from_uuid(id);
    match kind.as_str() {
        "inserted" => {
            index(&mut *transaction, id, &body).await?;
            Ok(ObservationWrite::Inserted(id_value))
        }
        "unchanged" => Ok(ObservationWrite::Unchanged(id_value)),
        "conflict" => {
            sqlx::query!(
                "INSERT INTO observation_conflicts (observation_id, offered_sha256)
                 VALUES ($1, $2) ON CONFLICT DO NOTHING",
                id,
                sha256,
            )
            .execute(&mut *transaction)
            .await?;
            Ok(ObservationWrite::Conflict(id_value))
        }
        _ => Err(Error::Corrupt { field: "outcome" }),
    }
}

/// What search keeps for a replaced body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReplacedSearch {
    /// The new body's strings, as for any stored body.
    IndexBody,
    /// Nothing: the body holds no text worth finding. A pass that re-indexes stored bodies must
    /// skip such a row too.
    NoText,
}

/// Replaces the body of an observation that [`put_in`] inserted in this transaction, before it
/// commits, so the offered bytes are never stored. Its bytes, body, hash and search text change
/// together. A retry of the offered bytes is then a conflict and is never applied.
pub(crate) async fn replace_inserted_in(
    connection: &mut PgConnection,
    observation: ObservationId,
    raw: &[u8],
    search: ReplacedSearch,
) -> Result<()> {
    let id = observation.as_uuid();
    let body: serde_json::Value = serde_json::from_slice(raw)?;
    sqlx::query!(
        "UPDATE observations SET raw = $2, body = $3, content_sha256 = $4 WHERE id = $1",
        id,
        raw,
        &body,
        Sha256::digest(raw).to_vec(),
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "DELETE FROM search_documents WHERE observation_id = ANY($1)",
        &[id] as &[Uuid],
    )
    .execute(&mut *connection)
    .await?;
    match search {
        ReplacedSearch::IndexBody => index(connection, id, &body).await,
        ReplacedSearch::NoText => Ok(()),
    }
}

async fn write(
    connection: &mut PgConnection,
    new: &NewObservation,
    body: &serde_json::Value,
    sha256: &[u8],
) -> Result<Option<(String, Uuid)>> {
    let source = new.source_kind.as_str();
    let observed_at = clock::to_db(new.observed_at, "observed_at")?;
    let row = sqlx::query!(
        r#"WITH inserted AS (
             INSERT INTO observations (id, source_kind, source_id, external_id, stream_key,
                                       observed_at, content_sha256, raw, body)
             VALUES ($1, $2, $2, $3, $4, $5, $6, $7, $8)
             ON CONFLICT (source_id, external_id) DO NOTHING
             RETURNING id)
           SELECT 'inserted' AS "outcome!", id AS "id!" FROM inserted
           UNION ALL
           SELECT CASE WHEN content_sha256 = $6 THEN 'unchanged' ELSE 'conflict' END, id
           FROM observations
           WHERE source_id = $2 AND external_id = $3 AND NOT EXISTS (SELECT 1 FROM inserted)"#,
        ObservationId::mint().as_uuid(),
        source,
        new.external_id,
        new.stream_key,
        observed_at,
        sha256,
        new.raw,
        body,
    )
    .fetch_optional(connection)
    .await?;
    Ok(row.map(|row| (row.outcome, row.id)))
}

/// Adds the observation to search: every JSON string value, objects in key order. A generic walk,
/// not a source parser (decision 30).
async fn index(connection: &mut PgConnection, id: Uuid, body: &serde_json::Value) -> Result<()> {
    let text = search_text(body);
    sqlx::query!(
        "INSERT INTO search_documents (field, observation_id, body)
         VALUES ('observation', $1, $2) ON CONFLICT DO NOTHING",
        id,
        text,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// The text search indexes for an observation body, cut to the size Postgres takes.
pub(crate) fn search_text(body: &serde_json::Value) -> String {
    let mut text = String::new();
    collect_strings(body, &mut text);
    if text.len() > MAX_SEARCH_TEXT_BYTES {
        let mut end = MAX_SEARCH_TEXT_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

fn collect_strings(value: &serde_json::Value, text: &mut String) {
    match value {
        serde_json::Value::String(string) => {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(string);
        }
        serde_json::Value::Array(values) => {
            for value in values {
                collect_strings(value, text);
            }
        }
        serde_json::Value::Object(fields) => {
            for value in fields.values() {
                collect_strings(value, text);
            }
        }
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {}
    }
}

pub(crate) fn check_key(key: &str, field: &'static str) -> Result<()> {
    if key.is_empty() {
        return Err(Error::Invalid {
            field,
            reason: "empty",
        });
    }
    if key.chars().count() > MAX_KEY_CHARS {
        return Err(Error::Invalid {
            field,
            reason: "longer than 512 characters",
        });
    }
    Ok(())
}
