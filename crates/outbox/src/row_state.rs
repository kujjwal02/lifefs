//! A stored row's lifecycle state: read it from the file, step it, and write it back, all inside
//! the caller's transaction.

use rusqlite::{OptionalExtension as _, Transaction, params};

use crate::entry::{OutboxEntry, OutboxEvent, RowFault};
use crate::{OutboxError, OutboxId};

pub(crate) fn ids_in_state(
    transaction: &Transaction<'_>,
    state: &str,
) -> Result<Vec<OutboxId>, OutboxError> {
    let mut statement =
        transaction.prepare("SELECT id FROM outbox WHERE state = ?1 ORDER BY id")?;
    let ids = statement
        .query_map(params![state], |row| row.get::<_, i64>(0))?
        .map(|id| id.map(OutboxId::from_row))
        .collect::<Result<_, _>>()?;
    Ok(ids)
}

pub(crate) fn set_state(
    transaction: &Transaction<'_>,
    id: OutboxId,
    event: OutboxEvent,
) -> Result<(), OutboxError> {
    let stored: Option<(String, Option<String>)> = transaction
        .query_row(
            "SELECT state, reject_reason FROM outbox WHERE id = ?1",
            params![id.as_row()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (state, reason) = stored.ok_or(OutboxError::UnknownId(id))?;
    let next = read_entry(id, &state, reason)?.step(event)?;
    let next_reason = match &next {
        OutboxEntry::Rejected { fault } => Some(fault.name()),
        OutboxEntry::Pending | OutboxEntry::Sending | OutboxEntry::Sent => None,
    };
    transaction.execute(
        "UPDATE outbox SET state = ?2, reject_reason = ?3 WHERE id = ?1",
        params![id.as_row(), next.name(), next_reason],
    )?;
    Ok(())
}

fn read_entry(
    id: OutboxId,
    state: &str,
    reason: Option<String>,
) -> Result<OutboxEntry, OutboxError> {
    match (state, reason) {
        ("pending", None) => Ok(OutboxEntry::Pending),
        ("sending", None) => Ok(OutboxEntry::Sending),
        ("sent", None) => Ok(OutboxEntry::Sent),
        ("rejected", Some(name)) => RowFault::parse(&name)
            .map(|fault| OutboxEntry::Rejected { fault })
            .map_err(|reason| OutboxError::CorruptRow {
                id,
                field: "reject_reason",
                reason,
            }),
        _ => Err(OutboxError::CorruptRow {
            id,
            field: "state",
            reason: format!("{state} with a mismatched reject_reason"),
        }),
    }
}
