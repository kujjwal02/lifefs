//! The server's half of the purge: the mark that makes a record due once the retention has
//! passed (decision 84), and the lists the desktop and Settings read.

use lifefs_core::call_media::step;
use lifefs_core::{CallId, CallMedia, CallMediaEvent};
use lifefs_settings::MediaRetention;

use sqlx::PgConnection;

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
        // Each desktop purge pass with `media.purge_enabled` on asks for this; most find nothing
        // due, and the call book lock would hold them behind the intake for nothing.
        let is_any_due = sqlx::query_scalar!(
            r#"SELECT EXISTS (
                 SELECT 1 FROM call_media
                 WHERE state = $1
                   AND GREATEST(media_at, restored_at) <= now() - make_interval(days => $2)
               ) AS "is_any!""#,
            <&'static str>::from(CallMedia::Archived),
            i32::from(retention.days()),
        )
        .fetch_one(&self.pool)
        .await?;
        if !is_any_due {
            return Ok(PurgeSweep { marked: Vec::new() });
        }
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
            mark_in(&mut transaction, call, &row.state, CallMediaEvent::PurgeDue).await?;
            marked.push(call);
        }
        transaction.commit().await?;
        Ok(PurgeSweep { marked })
    }

    /// Decision 112, with the owner's switch on: moves every `Finalized` or `VideoPurgeWithdrawn`
    /// record whose capture ended, and whose last restore happened, `retention` ago or longer,
    /// and whose manifest holds a `call_video` file, to `VideoPurgeDue`. Both states mean Drive
    /// holds no verified copy, so the desktop deletes the video alone and keeps the stems.
    ///
    /// # Errors
    /// [`crate::Error::StoredVariant`] or [`crate::Error::Database`].
    pub async fn mark_video_purge_due(&self, retention: MediaRetention) -> Result<PurgeSweep> {
        let unmarked_states = [
            <&'static str>::from(CallMedia::Finalized),
            <&'static str>::from(CallMedia::VideoPurgeWithdrawn),
        ];
        // Each desktop purge pass with the switch on asks for this; most find nothing due.
        let is_any_due = sqlx::query_scalar!(
            r#"SELECT EXISTS (
                 SELECT 1 FROM call_media
                 WHERE state = ANY($1)
                   AND GREATEST(media_at, restored_at) <= now() - make_interval(days => $2)
                   AND manifest -> 'files' @> '[{"role": "call_video"}]'::jsonb
               ) AS "is_any!""#,
            &unmarked_states as &[&str],
            i32::from(retention.days()),
        )
        .fetch_one(&self.pool)
        .await?;
        if !is_any_due {
            return Ok(PurgeSweep { marked: Vec::new() });
        }
        let mut transaction = self.pool.begin().await?;
        calls::lock(&mut transaction).await?;
        let rows = sqlx::query!(
            r#"SELECT call_id, state FROM call_media
               WHERE state = ANY($1)
                 AND GREATEST(media_at, restored_at) <= now() - make_interval(days => $2)
                 AND manifest -> 'files' @> '[{"role": "call_video"}]'::jsonb
               FOR UPDATE"#,
            &unmarked_states as &[&str],
            i32::from(retention.days()),
        )
        .fetch_all(&mut *transaction)
        .await?;
        let mut marked = Vec::new();
        for row in rows {
            let call = CallId::from_uuid(row.call_id);
            mark_in(
                &mut transaction,
                call,
                &row.state,
                CallMediaEvent::VideoPurgeDue,
            )
            .await?;
            marked.push(call);
        }
        transaction.commit().await?;
        Ok(PurgeSweep { marked })
    }

    /// Decision 112, with the owner's switch off: moves every record due for a video purge whose
    /// delete the desktop has not reported to `VideoPurgeWithdrawn`, so no pass that starts after
    /// the switch went off deletes a video. A pass already holding the mark may still report
    /// its delete, which that state takes.
    ///
    /// # Errors
    /// [`crate::Error::StoredVariant`] or [`crate::Error::Database`].
    pub async fn withdraw_video_purge(&self) -> Result<PurgeSweep> {
        let marked_states = [
            <&'static str>::from(CallMedia::VideoPurgeDue),
            <&'static str>::from(CallMedia::VideoPurgeKept),
        ];
        // Each desktop purge pass with the switch off asks for this; most find no mark, and
        // the call book lock would hold them behind the intake for nothing.
        let is_any_marked = sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM call_media WHERE state = ANY($1)) AS "is_any!""#,
            &marked_states as &[&str],
        )
        .fetch_one(&self.pool)
        .await?;
        if !is_any_marked {
            return Ok(PurgeSweep { marked: Vec::new() });
        }
        let mut transaction = self.pool.begin().await?;
        calls::lock(&mut transaction).await?;
        let rows = sqlx::query!(
            "SELECT call_id, state FROM call_media WHERE state = ANY($1) FOR UPDATE",
            &marked_states as &[&str],
        )
        .fetch_all(&mut *transaction)
        .await?;
        let mut withdrawn = Vec::new();
        for row in rows {
            let call = CallId::from_uuid(row.call_id);
            mark_in(
                &mut transaction,
                call,
                &row.state,
                CallMediaEvent::VideoPurgeWithdrawn,
            )
            .await?;
            withdrawn.push(call);
        }
        transaction.commit().await?;
        Ok(PurgeSweep { marked: withdrawn })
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

    /// The records due for a video purge (decision 112) whose delete the desktop has not
    /// reported, oldest capture first, kept ones among them.
    ///
    /// # Errors
    /// [`crate::Error::StoredVariant`] or [`crate::Error::Database`].
    pub async fn video_purge_due(&self) -> Result<Vec<CallMediaRecord>> {
        self.records_in(&[CallMedia::VideoPurgeDue, CallMedia::VideoPurgeKept])
            .await
    }

    /// The records whose files the desktop kept at its last purge pass, oldest capture first.
    ///
    /// # Errors
    /// [`crate::Error::StoredVariant`] or [`crate::Error::Database`].
    pub async fn media_purge_kept(&self) -> Result<Vec<CallMediaRecord>> {
        self.records_in(&[CallMedia::PurgeKept]).await
    }

    /// The records whose video the desktop kept at its last video purge pass, oldest capture
    /// first.
    ///
    /// # Errors
    /// [`crate::Error::StoredVariant`] or [`crate::Error::Database`].
    pub async fn video_purge_kept(&self) -> Result<Vec<CallMediaRecord>> {
        self.records_in(&[CallMedia::VideoPurgeKept]).await
    }

    /// The title of each call in `calls` that has one: the meeting's, else the call's own. The
    /// meeting wins because the owner may have renamed it. A deleted meeting gives no title, and
    /// a call with none is absent from the reply.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn call_titles(&self, calls: &[CallId]) -> Result<Vec<(CallId, String)>> {
        let ids: Vec<uuid::Uuid> = calls.iter().map(|call| call.as_uuid()).collect();
        // The meeting's stream key is the call id: the query joins by the key
        // `calls::read::meeting_of` states. `calls.title` stays until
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

/// Steps one record by a mark or a withdrawal and stores the move. A mark sets `purge_marked_at`;
/// a withdrawal keeps it, since a late delete acts on that mark, and clears the keep reason. The
/// caller read only states `step` takes, so a refusal means the table and the lifecycle
/// disagree, and the sweep fails and moves nothing.
async fn mark_in(
    connection: &mut PgConnection,
    call: CallId,
    stored_state: &str,
    event: CallMediaEvent,
) -> Result<()> {
    let current = stored_state.parse::<CallMedia>()?;
    let next = step(&current, &event)?;
    sqlx::query!(
        "UPDATE call_media
         SET state = $2,
             purge_marked_at = CASE WHEN $3 THEN now() ELSE purge_marked_at END,
             purge_kept_reason = CASE WHEN $3 THEN purge_kept_reason END,
             purge_kept_at = CASE WHEN $3 THEN purge_kept_at END
         WHERE call_id = $1",
        call.as_uuid(),
        <&'static str>::from(next),
        is_mark(event),
    )
    .execute(&mut *connection)
    .await?;
    record_transition(connection, call, current, event, next).await
}

/// Whether `event` marks a record due, as opposed to withdrawing the mark.
const fn is_mark(event: CallMediaEvent) -> bool {
    match event {
        CallMediaEvent::PurgeDue | CallMediaEvent::VideoPurgeDue => true,
        CallMediaEvent::VideoPurgeWithdrawn
        | CallMediaEvent::FinalizeStarted
        | CallMediaEvent::FinalizeSucceeded
        | CallMediaEvent::FinalizeFailed
        | CallMediaEvent::ArchiveVerified
        | CallMediaEvent::Restored
        | CallMediaEvent::PurgeKept
        | CallMediaEvent::LocalFilesDeleted
        | CallMediaEvent::EraseRequested
        | CallMediaEvent::Erased => false,
    }
}
