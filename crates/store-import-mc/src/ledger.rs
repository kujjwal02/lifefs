//! The import ledger: one `import_records` row per record key. A new key is `Inserted`; the same
//! digest again is `Unchanged`; another digest is a `Conflict`, kept in `import_conflicts` while
//! the stored record stays.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use lifefs_import_mc::WriteOutcome;
use sqlx::PgConnection;

use lifefs_store::{Error, Result};

/// Rows per statement: large enough that a log file takes a few round trips, small enough to
/// keep each statement's arrays modest.
pub(super) const CHUNK_ROWS: usize = 5000;

pub(super) struct LedgerEntry<'a> {
    pub namespace: &'static str,
    pub record_id: &'a str,
    pub record_kind: &'static str,
    pub digest: [u8; 32],
}

/// Claims every entry's key and returns one outcome per entry, in order.
pub(super) async fn claim(
    connection: &mut PgConnection,
    entries: &[LedgerEntry<'_>],
) -> Result<Vec<WriteOutcome>> {
    let mut outcomes = vec![WriteOutcome::Unchanged; entries.len()];
    // A key offered twice in one batch is compared with its first offer, in Rust: one statement
    // cannot both insert a key and see it.
    let mut first_offer: HashMap<(&str, &str), usize> = HashMap::new();
    let mut unique: Vec<usize> = Vec::new();
    let mut conflicts: Vec<usize> = Vec::new();
    for (position, entry) in entries.iter().enumerate() {
        match first_offer.entry((entry.namespace, entry.record_id)) {
            Entry::Vacant(vacant) => {
                vacant.insert(position);
                unique.push(position);
            }
            Entry::Occupied(occupied) => {
                let is_same = entries
                    .get(*occupied.get())
                    .is_some_and(|first| first.digest == entry.digest);
                if !is_same {
                    conflicts.push(position);
                    set(&mut outcomes, position, WriteOutcome::Conflict);
                }
            }
        }
    }
    for chunk in unique.chunks(CHUNK_ROWS) {
        for (position, outcome) in claim_chunk(&mut *connection, entries, chunk).await? {
            if outcome == WriteOutcome::Conflict {
                conflicts.push(position);
            }
            set(&mut outcomes, position, outcome);
        }
    }
    record_conflicts(connection, entries, &conflicts).await?;
    Ok(outcomes)
}

fn set(outcomes: &mut [WriteOutcome], position: usize, outcome: WriteOutcome) {
    if let Some(slot) = outcomes.get_mut(position) {
        *slot = outcome;
    }
}

async fn claim_chunk(
    connection: &mut PgConnection,
    entries: &[LedgerEntry<'_>],
    chunk: &[usize],
) -> Result<Vec<(usize, WriteOutcome)>> {
    let picked: Vec<&LedgerEntry<'_>> = chunk
        .iter()
        .filter_map(|position| entries.get(*position))
        .collect();
    let namespaces: Vec<&str> = picked.iter().map(|entry| entry.namespace).collect();
    let record_ids: Vec<&str> = picked.iter().map(|entry| entry.record_id).collect();
    let kinds: Vec<&str> = picked.iter().map(|entry| entry.record_kind).collect();
    let digests: Vec<Vec<u8>> = picked.iter().map(|entry| entry.digest.to_vec()).collect();
    // The final SELECT reads the snapshot from before the insert, so a key it inserted has no
    // stored row there and a key stored earlier has one.
    let rows = sqlx::query!(
        r#"WITH offered AS (
             SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[], $4::bytea[])
               WITH ORDINALITY AS o(namespace, record_id, record_kind, content_sha256, position)),
           inserted AS (
             INSERT INTO import_records (namespace, record_id, record_kind, content_sha256)
             SELECT namespace, record_id, record_kind, content_sha256 FROM offered
             ON CONFLICT DO NOTHING
             RETURNING namespace, record_id)
           SELECT o.position AS "position!",
                  CASE WHEN i.record_id IS NOT NULL THEN 'inserted'
                       WHEN s.content_sha256 = o.content_sha256 THEN 'unchanged'
                       WHEN s.content_sha256 IS NOT NULL THEN 'conflict'
                       ELSE 'raced' END AS "outcome!"
           FROM offered o
           LEFT JOIN inserted i ON i.namespace = o.namespace AND i.record_id = o.record_id
           LEFT JOIN import_records s ON s.namespace = o.namespace AND s.record_id = o.record_id"#,
        &namespaces as &[&str],
        &record_ids as &[&str],
        &kinds as &[&str],
        &digests,
    )
    .fetch_all(connection)
    .await?;
    rows.into_iter()
        .map(|row| {
            let index = usize::try_from(row.position - 1)
                .ok()
                .and_then(|index| chunk.get(index))
                .ok_or(Error::Corrupt {
                    field: "import ledger position",
                })?;
            let outcome = match row.outcome.as_str() {
                "inserted" => WriteOutcome::Inserted,
                "unchanged" => WriteOutcome::Unchanged,
                "conflict" => WriteOutcome::Conflict,
                // Another import committed the key after this statement's snapshot.
                _ => {
                    return Err(Error::Corrupt {
                        field: "import ledger race",
                    });
                }
            };
            Ok((*index, outcome))
        })
        .collect()
}

/// Drops the keys `claim` took in this transaction for records the store then skipped, so the
/// next run offers them again.
pub(super) async fn release(
    connection: &mut PgConnection,
    entries: &[&LedgerEntry<'_>],
) -> Result<()> {
    if entries.is_empty() {
        return Ok(());
    }
    let namespaces: Vec<&str> = entries.iter().map(|entry| entry.namespace).collect();
    let record_ids: Vec<&str> = entries.iter().map(|entry| entry.record_id).collect();
    sqlx::query!(
        "DELETE FROM import_records r
         USING UNNEST($1::text[], $2::text[]) AS o(namespace, record_id)
         WHERE r.namespace = o.namespace AND r.record_id = o.record_id",
        &namespaces as &[&str],
        &record_ids as &[&str],
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Keeps each offered digest once per key.
async fn record_conflicts(
    connection: &mut PgConnection,
    entries: &[LedgerEntry<'_>],
    conflicts: &[usize],
) -> Result<()> {
    if conflicts.is_empty() {
        return Ok(());
    }
    let picked: Vec<&LedgerEntry<'_>> = conflicts
        .iter()
        .filter_map(|position| entries.get(*position))
        .collect();
    let namespaces: Vec<&str> = picked.iter().map(|entry| entry.namespace).collect();
    let record_ids: Vec<&str> = picked.iter().map(|entry| entry.record_id).collect();
    let digests: Vec<Vec<u8>> = picked.iter().map(|entry| entry.digest.to_vec()).collect();
    sqlx::query!(
        "INSERT INTO import_conflicts (namespace, record_id, offered_sha256)
         SELECT DISTINCT o.namespace, o.record_id, o.offered
         FROM UNNEST($1::text[], $2::text[], $3::bytea[]) AS o(namespace, record_id, offered)
         WHERE NOT EXISTS (
           SELECT 1 FROM import_conflicts c
           WHERE c.namespace = o.namespace AND c.record_id = o.record_id
             AND c.offered_sha256 = o.offered)",
        &namespaces as &[&str],
        &record_ids as &[&str],
        &digests,
    )
    .execute(connection)
    .await?;
    Ok(())
}
