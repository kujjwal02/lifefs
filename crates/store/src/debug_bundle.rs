//! The debug bundle's read: open and recent calls, the jobs worth a look, every transition of
//! both, and each source connection's state. Ids, states, counts, times and fault kinds; the
//! server drops titles, session ids and error text before it replies. One read-only snapshot,
//! one statement per table, so a bundle never mixes two moments.

use std::collections::HashMap;
use std::hash::Hash;

use lifefs_core::{CallId, JobId, SourceConnection, SourceKind};
use sqlx::PgConnection;

use crate::calls::read::{open_and_recent, transitions_of};
use crate::jobs::{select_jobs, summary};
use crate::{CallTransitionRecord, JobSummary, JobTransition, RecentCall, Result, Store, clock};

/// The most jobs a bundle lists.
const MAX_BUNDLE_JOBS: i64 = 500;

#[derive(Debug, Clone)]
pub struct BundledCall {
    pub call: RecentCall,
    pub transitions: Vec<CallTransitionRecord>,
}

#[derive(Debug, Clone)]
pub struct BundledJob {
    pub job: JobSummary,
    pub transitions: Vec<JobTransition>,
}

#[derive(Debug, Clone)]
pub struct DebugSnapshot {
    /// Every open call and the newest ended ones, newest first.
    pub calls: Vec<BundledCall>,
    /// Jobs still moving or failed, and every job of a listed call's meeting.
    pub jobs: Vec<BundledJob>,
    pub sources: Vec<(SourceKind, SourceConnection)>,
}

impl Store {
    /// One snapshot for the inspector's debug bundle: every open call and the `recent_call_limit`
    /// newest (1 to 100), their jobs and the jobs still moving, with transitions.
    ///
    /// # Errors
    /// [`crate::Error::Invalid`] for a limit outside 1 to 100, [`crate::Error::Database`] or a
    /// stored-value error.
    pub async fn debug_snapshot(&self, recent_call_limit: u32) -> Result<DebugSnapshot> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await?;
        let calls = open_and_recent(&mut transaction, recent_call_limit).await?;
        let call_ids: Vec<CallId> = calls.iter().map(|call| call.record.id).collect();
        let mut call_transitions = by_owner(transitions_of(&mut transaction, &call_ids).await?);
        let calls = calls
            .into_iter()
            .map(|call| BundledCall {
                transitions: call_transitions.remove(&call.record.id).unwrap_or_default(),
                call,
            })
            .collect();
        let jobs = bundled_jobs(&mut transaction, &call_meetings(&call_ids)).await?;
        let sources = connection_states(&mut transaction).await?;
        transaction.commit().await?;
        Ok(DebugSnapshot {
            calls,
            jobs,
            sources,
        })
    }
}

/// Groups rows that arrive ordered by owner, keeping each owner's order.
fn by_owner<K: Eq + Hash, V>(rows: Vec<(K, V)>) -> HashMap<K, Vec<V>> {
    let mut grouped: HashMap<K, Vec<V>> = HashMap::new();
    for (owner, row) in rows {
        grouped.entry(owner).or_default().push(row);
    }
    grouped
}

/// A call's meeting is keyed by the call id (see `calls/end.rs`).
fn call_meetings(calls: &[CallId]) -> Vec<String> {
    calls.iter().map(ToString::to_string).collect()
}

async fn bundled_jobs(
    connection: &mut PgConnection,
    call_stream_keys: &[String],
) -> Result<Vec<BundledJob>> {
    let rows = select_jobs!(
        "WHERE state IN ('queued', 'leased', 'waiting_retry', 'failed')
            OR meeting_id IN (SELECT id FROM meetings
                              WHERE source_id IN ('meet', 'slack-huddle')
                                AND stream_key = ANY($1))
         ORDER BY updated_at DESC, id DESC LIMIT $2",
        call_stream_keys,
        MAX_BUNDLE_JOBS,
    )
    .fetch_all(&mut *connection)
    .await?;
    let ids: Vec<i64> = rows.iter().map(|row| row.job_id().as_i64()).collect();
    let transitions = sqlx::query!(
        "SELECT job_id, at, from_state, to_state, cause, event FROM job_transitions
         WHERE job_id = ANY($1) ORDER BY job_id, id",
        &ids,
    )
    .fetch_all(connection)
    .await?
    .into_iter()
    .map(|row| {
        Ok((
            JobId::from_i64(row.job_id),
            JobTransition {
                at: clock::from_db(row.at, "at")?,
                from: row.from_state.parse()?,
                to: row.to_state.parse()?,
                cause: row.cause.parse()?,
                event: serde_json::from_value(row.event)?,
            },
        ))
    })
    .collect::<Result<Vec<_>>>()?;
    let mut transitions = by_owner(transitions);
    rows.iter()
        .map(|row| {
            let job = summary(row)?;
            Ok(BundledJob {
                transitions: transitions.remove(&job.job).unwrap_or_default(),
                job,
            })
        })
        .collect()
}

async fn connection_states(
    connection: &mut PgConnection,
) -> Result<Vec<(SourceKind, SourceConnection)>> {
    sqlx::query!("SELECT source_kind, state FROM source_connections ORDER BY source_kind, account")
        .fetch_all(connection)
        .await?
        .into_iter()
        .map(|row| {
            Ok((
                row.source_kind.parse::<SourceKind>()?,
                serde_json::from_value(row.state)?,
            ))
        })
        .collect()
}
