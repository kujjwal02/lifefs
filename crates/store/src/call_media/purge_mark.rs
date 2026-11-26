//! The server's half of the purge: the mark that makes a record due once the retention has
//! passed (decision 84), and the lists the desktop and Settings read.

use lifefs_core::call_media::step;
use lifefs_core::{CallId, CallMedia, CallMediaEvent};
use lifefs_settings::MediaRetention;

use super::{CallMediaRecord, record_transition};
use crate::{Result, Store, calls};

/// What one purge sweep marked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurgeSweep {
    pub marked: Vec<CallId>,
}

impl Store {
    /// Moves every record that is `Archived`, and whose capture ended and whose last restore
    /// happened `retention` ago or longer, to `PurgeDue`, through `step`. A record
    /// in any other state is not read, and `step` would refuse it. A restore starts the
    /// retention again, so restored files are not deleted on the next purge pass.
    ///
    /// # Errors
    /// [`crate::Error::StoredVariant`] or [`crate::Error::Database`].
    pub async fn mark_media_purge_due(&self, retention: MediaRetention) -> Result<PurgeSweep> {
        let mut transaction = self.pool.begin().await?;
        calls::lock(&mut transaction).await?;
        let rows = sqlx::query!(
            "SELECT call_id, state FROM call_media
             WHERE state = $1
               AND GREATEST(media_at, restored_at) <= now() - make_interval(days => $2)
             FOR UPDATE",
            <&'static str>::from(CallMedia::Archived),
            i32::from(retention.days()),
        )
        .fetch_all(&mut *transaction)
        .await?;
        let mut marked = Vec::new();
        for row in rows {
            let call = CallId::from_uuid(row.call_id);
            let current = row.state.parse::<CallMedia>()?;
            // Only `Archived` rows are read, which `step` takes; a refusal means the table and the
            // lifecycle disagree, so the sweep fails and marks nothing.
            let next = step(&current, &CallMediaEvent::PurgeDue)?;
            sqlx::query!(
                "UPDATE call_media SET state = $2, purge_marked_at = now() WHERE call_id = $1",
                call.as_uuid(),
                <&'static str>::from(next),
            )
            .execute(&mut *transaction)
            .await?;
            record_transition(
                &mut transaction,
                call,
                current,
                CallMediaEvent::PurgeDue,
                next,
            )
            .await?;
            marked.push(call);
        }
        transaction.commit().await?;
        Ok(PurgeSweep { marked })
    }

    /// The records due for purge whose delete the desktop has not reported, oldest capture
    /// first. A record whose files the desktop kept is among them: the next purge pass tries
    /// again.
    ///
    /// # Errors
    /// [`crate::Error::StoredVariant`] or [`crate::Error::Database`].
    pub async fn media_purge_due(&self) -> Result<Vec<CallMediaRecord>> {
        self.records_in(&[CallMedia::PurgeDue, CallMedia::PurgeKept])
            .await
    }

    /// The records whose files the desktop kept at its last purge pass, oldest capture first.
    ///
    /// # Errors
    /// [`crate::Error::StoredVariant`] or [`crate::Error::Database`].
    pub async fn media_purge_kept(&self) -> Result<Vec<CallMediaRecord>> {
        self.records_in(&[CallMedia::PurgeKept]).await
    }

    /// The title of each call in `calls` that has one: the meeting's, else the call's own. The
    /// meeting wins because the owner may have renamed it. A deleted meeting gives no title, and
    /// a call with none is absent from the reply.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn call_titles(&self, calls: &[CallId]) -> Result<Vec<(CallId, String)>> {
        let ids: Vec<uuid::Uuid> = calls.iter().map(|call| call.as_uuid()).collect();
        // The meeting's stream key is the call id (see `calls/end.rs`). `calls.title` stays until
        // the deferred erase step runs, so a deleted meeting must give no title here rather than
        // fall back to the call's own.
        let rows = sqlx::query!(
            r#"SELECT c.id AS "call_id!",
                      CASE WHEN d.meeting_id IS NULL THEN COALESCE(m.title, c.title) END AS title
               FROM calls c
               LEFT JOIN meetings m
                 ON m.source_id IN ('meet', 'slack-huddle') AND m.stream_key = c.id::text
               LEFT JOIN meeting_deletions d ON d.meeting_id = m.id
               WHERE c.id = ANY($1)"#,
            &ids,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|row| Some((CallId::from_uuid(row.call_id), row.title?)))
            .collect())
    }
}
