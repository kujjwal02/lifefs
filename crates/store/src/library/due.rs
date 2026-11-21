//! The purge's work list (decision 65): each deleted meeting whose purge has a step to run, and
//! what that step needs. Each read stamps the meetings it returns, and the next read takes the
//! longest-untried steps first, so a step that fails on every sweep never holds back the others.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallId, MeetingId};
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use super::erasure::MeetingErasure;
use crate::{Error, Result, Store, clock};

/// The next thing the purge does for one deleted meeting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeetingPurgeStep {
    /// The undo window is over. Delete these files, then call [`Store::erase_meeting_content`].
    EraseContent {
        /// The note and the exports lifefs wrote, as absolute paths.
        files: Vec<String>,
        /// The notes meeting-capture wrote for an imported meeting.
        imported_notes: Vec<ImportedNote>,
    },
    /// The content is erased. Ask the media module to erase the call's media, then call
    /// [`Store::mark_meeting_purged`].
    EraseMedia {
        /// `None` for a meeting that came from no call.
        call: Option<CallId>,
    },
}

/// A note meeting-capture wrote for an imported meeting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedNote {
    /// Relative to mc's vault folder, `/`-separated.
    pub path: String,
    /// Whole-file SHA-256 of each version mc recorded writing. A file with another hash is the
    /// owner's, and the purge leaves it.
    pub known_sha256s: Vec<[u8; 32]>,
}

/// How long a meeting's step has been due, by the database clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepWait {
    /// From when the step fell due to this read.
    pub waited: SignedDuration,
    /// From when the step fell due to the previous read that took it up. `None` on the first.
    pub waited_at_last_try: Option<SignedDuration>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueMeetingPurge {
    pub meeting: MeetingId,
    pub step: MeetingPurgeStep,
    pub wait: StepWait,
}

/// One stamped `meeting_deletions` row, with the step's call.
struct DueRow {
    meeting_id: Uuid,
    state: String,
    purge_after: OffsetDateTime,
    content_erased_at: Option<OffsetDateTime>,
    last_tried_at: Option<OffsetDateTime>,
    tried_at: OffsetDateTime,
    call_id: Option<Uuid>,
}

impl Store {
    /// The deleted meetings whose purge has a step to run now, longest untried first: at most
    /// `limit` whose content is due for erasure, then at most `limit` waiting for their media.
    /// Two lists, so meetings that wait on the media module never hold back a content erase.
    /// A meeting whose step does not read is an `Err` in the list.
    ///
    /// # Errors
    /// [`crate::Error::Corrupt`] for a stored state outside the lifecycle or a hash that is not
    /// 32 bytes, [`crate::Error::Database`].
    pub async fn due_meeting_purges(&self, limit: u32) -> Result<Vec<Result<DueMeetingPurge>>> {
        let mut connection = self.pool.acquire().await?;
        let mut rows = Vec::new();
        for due_state in [MeetingErasure::HIDDEN, MeetingErasure::CONTENT_ERASED] {
            rows.extend(
                sqlx::query_as!(
                    DueRow,
                    r#"WITH due AS (
                       SELECT meeting_id, step_tried_at AS last_tried_at FROM meeting_deletions
                       WHERE state = $2 AND (state <> 'hidden' OR purge_after <= now())
                       ORDER BY step_tried_at NULLS FIRST, purge_after, meeting_id
                       LIMIT $1 FOR UPDATE SKIP LOCKED)
                     UPDATE meeting_deletions d SET step_tried_at = now() FROM due
                     WHERE d.meeting_id = due.meeting_id
                     RETURNING d.meeting_id AS "meeting_id!", d.state AS "state!",
                       d.purge_after AS "purge_after!", d.content_erased_at AS "content_erased_at?",
                       due.last_tried_at AS "last_tried_at?", d.step_tried_at AS "tried_at!",
                       (SELECT c.id FROM meetings m JOIN calls c ON c.id::text = m.stream_key
                        WHERE m.id = d.meeting_id) AS "call_id?""#,
                    i64::from(limit),
                    due_state,
                )
                .fetch_all(&mut *connection)
                .await?,
            );
        }
        let mut due = Vec::with_capacity(rows.len());
        for row in rows {
            // One meeting that does not read must not stop the others; the read stamped it, so
            // the next sweep takes others first.
            match due_purge(&mut connection, &row).await {
                Ok(Some(purge)) => due.push(Ok(purge)),
                Ok(None) => {}
                Err(error) => due.push(Err(error)),
            }
        }
        Ok(due)
    }
}

async fn due_purge(connection: &mut PgConnection, row: &DueRow) -> Result<Option<DueMeetingPurge>> {
    let meeting = MeetingId::from_uuid(row.meeting_id);
    let purge_after = clock::from_db(row.purge_after, "purge_after")?;
    let (step, due_since) = match MeetingErasure::from_row(&row.state, purge_after)? {
        MeetingErasure::Hidden { purge_after } => {
            let step = MeetingPurgeStep::EraseContent {
                files: written_files(connection, meeting).await?,
                imported_notes: imported_notes(connection, meeting).await?,
            };
            (step, purge_after)
        }
        MeetingErasure::ContentErased => {
            let step = MeetingPurgeStep::EraseMedia {
                call: row.call_id.map(CallId::from_uuid),
            };
            // The table's check sets it in every state but `hidden`.
            let erased_at = row.content_erased_at.ok_or(Error::Corrupt {
                field: "content_erased_at",
            })?;
            (step, clock::from_db(erased_at, "content_erased_at")?)
        }
        // The query selects neither.
        MeetingErasure::Shown | MeetingErasure::Purged => return Ok(None),
    };
    let tried_at = clock::from_db(row.tried_at, "step_tried_at")?;
    let last_tried_at = row
        .last_tried_at
        .map(|at| clock::from_db(at, "step_tried_at"))
        .transpose()?;
    let wait = StepWait {
        waited: tried_at.duration_since(due_since),
        waited_at_last_try: last_tried_at.map(|at: Timestamp| at.duration_since(due_since)),
    };
    Ok(Some(DueMeetingPurge {
        meeting,
        step,
        wait,
    }))
}

/// The note file and the export files lifefs wrote for the meeting, as stored: absolute paths.
async fn written_files(connection: &mut PgConnection, meeting: MeetingId) -> Result<Vec<String>> {
    let files = sqlx::query_scalar!(
        r#"SELECT note_path AS "note_path!" FROM note_projections WHERE meeting_id = $1
         UNION SELECT file_path FROM projection_files WHERE meeting_id = $1"#,
        meeting.as_uuid(),
    )
    .fetch_all(connection)
    .await?;
    Ok(files)
}

/// The notes meeting-capture wrote for an imported meeting, with every hash the store knows.
async fn imported_notes(
    connection: &mut PgConnection,
    meeting: MeetingId,
) -> Result<Vec<ImportedNote>> {
    let rows = sqlx::query!(
        r#"SELECT note_path,
                  array_prepend(note_sha256, pending_sha256s) AS "known_sha256s!"
         FROM projections WHERE meeting_id = $1"#,
        meeting.as_uuid(),
    )
    .fetch_all(connection)
    .await?;
    rows.into_iter()
        .map(|row| {
            let known_sha256s = row
                .known_sha256s
                .into_iter()
                .map(|hash| {
                    <[u8; 32]>::try_from(hash).map_err(|_| Error::Corrupt {
                        field: "note_sha256",
                    })
                })
                .collect::<Result<_>>()?;
            Ok(ImportedNote {
                path: row.note_path,
                known_sha256s,
            })
        })
        .collect()
}
