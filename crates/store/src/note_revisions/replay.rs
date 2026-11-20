//! A render's revisions (decision 76). Each render appends a `rendered` revision, then replays
//! every stored correction whose old text occurs once in the new note, one revision each with the
//! correction's origin. A correction that no longer applies is kept and reported, never dropped.

use lifefs_core::MeetingId;
use sqlx::{PgConnection, Row as _};

use super::{NoteRevisionOrigin, Replacement, lock_note, newest, replaced_once};
use crate::{Error, Result, Store};

/// A correction an editor made, as stored for replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCorrection {
    /// The revision the correction made.
    pub revision: u32,
    pub origin: NoteRevisionOrigin,
    pub old_text: String,
    pub new_text: String,
}

/// What one replay of a correction did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorrectionReplay {
    Applied,
    OldTextMissing,
    OldTextRepeated { occurrence_count: u32 },
}

impl CorrectionReplay {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::OldTextMissing => "old_text_missing",
            Self::OldTextRepeated { .. } => "old_text_repeated",
        }
    }

    fn occurrence_count(self) -> Option<i32> {
        match self {
            Self::OldTextRepeated { occurrence_count } => {
                Some(i32::try_from(occurrence_count).unwrap_or(i32::MAX))
            }
            Self::Applied | Self::OldTextMissing => None,
        }
    }
}

/// Why the newest render could not replay a correction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaleReason {
    OldTextMissing,
    OldTextRepeated { occurrence_count: u32 },
}

/// A correction the newest render could not replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleCorrection {
    pub correction: StoredCorrection,
    pub reason: StaleReason,
}

/// A render to record: the note as the projector fitted it, before any correction, and the
/// corrections the render replayed on it.
#[derive(Debug, Clone, Copy)]
pub struct RenderedNote<'a> {
    pub meeting: MeetingId,
    pub rendered_markdown: &'a str,
    pub corrections: &'a [StoredCorrection],
}

/// What [`Store::record_rendered_note`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderedNoteOutcome {
    /// A `rendered` revision and one revision per replayed correction were appended.
    Appended { newest_revision: u32 },
    /// The newest revision already holds the corrected note. Nothing was written.
    Unchanged,
    /// The meeting is deleted. Nothing was written.
    MeetingDeleted,
}

/// Replays `corrections` in revision order on `markdown`. Returns the corrected note and what
/// each replay did, in the same order. The rule is the editor's: the old text must occur once.
#[must_use]
pub fn reapply_corrections(
    markdown: &str,
    corrections: &[StoredCorrection],
) -> (String, Vec<CorrectionReplay>) {
    let mut corrected = markdown.to_owned();
    let mut replays = Vec::with_capacity(corrections.len());
    for correction in corrections {
        let replay = match replaced_once(&corrected, &correction.old_text, &correction.new_text) {
            Replacement::Done(next) => {
                corrected = next;
                CorrectionReplay::Applied
            }
            Replacement::Missing => CorrectionReplay::OldTextMissing,
            Replacement::Repeated { occurrence_count } => {
                CorrectionReplay::OldTextRepeated { occurrence_count }
            }
        };
        replays.push(replay);
    }
    (corrected, replays)
}

impl Store {
    /// The meeting's stored corrections, oldest first. Empty for a deleted meeting.
    ///
    /// # Errors
    /// [`crate::Error::Corrupt`] for a stored origin outside the set, [`crate::Error::Database`].
    pub async fn note_corrections(&self, meeting: MeetingId) -> Result<Vec<StoredCorrection>> {
        let mut connection = self.pool.acquire().await?;
        corrections(&mut connection, meeting).await
    }

    /// The corrections the newest render could not replay, oldest first.
    ///
    /// # Errors
    /// [`crate::Error::Corrupt`] for a stored value outside its set, [`crate::Error::Database`].
    pub async fn stale_note_corrections(&self, meeting: MeetingId) -> Result<Vec<StaleCorrection>> {
        let rows = sqlx::query(
            "SELECT c.revision, r.origin, c.old_text, c.new_text, p.outcome, p.occurrence_count
             FROM note_correction_replays p
             JOIN note_corrections c
               ON c.meeting_id = p.meeting_id AND c.revision = p.correction_revision
             JOIN note_revisions r ON r.meeting_id = c.meeting_id AND r.revision = c.revision
             WHERE p.meeting_id = $1 AND p.outcome <> 'applied'
               AND p.rendered_revision = (
                 SELECT max(revision) FROM note_revisions
                 WHERE meeting_id = $1 AND origin = 'rendered')
               AND NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = $1)
             ORDER BY c.revision",
        )
        .bind(meeting.as_uuid())
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|row| {
                let outcome: String = row.try_get("outcome")?;
                let occurrence_count: Option<i32> = row.try_get("occurrence_count")?;
                let reason = match (outcome.as_str(), occurrence_count) {
                    ("old_text_missing", None) => StaleReason::OldTextMissing,
                    ("old_text_repeated", Some(count)) => StaleReason::OldTextRepeated {
                        occurrence_count: revision_number(count, "occurrence_count")?,
                    },
                    _ => return Err(Error::Corrupt { field: "outcome" }),
                };
                Ok(StaleCorrection {
                    correction: stored_correction(row)?,
                    reason,
                })
            })
            .collect()
    }

    /// Appends the render's revisions and records what each replay did, under the note's lock.
    /// When the newest revision already holds the corrected note, nothing is written, so a
    /// render that changed nothing adds no revision.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn record_rendered_note(
        &self,
        render: &RenderedNote<'_>,
    ) -> Result<RenderedNoteOutcome> {
        let id = render.meeting.as_uuid();
        let mut transaction = self.pool.begin().await?;
        lock_note(&mut transaction, render.meeting).await?;
        let is_deleted: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM meeting_deletions WHERE meeting_id = $1)",
        )
        .bind(id)
        .fetch_one(&mut *transaction)
        .await?;
        if is_deleted {
            return Ok(RenderedNoteOutcome::MeetingDeleted);
        }
        let (corrected, replays) =
            reapply_corrections(render.rendered_markdown, render.corrections);
        let current = newest(&mut transaction, id).await?;
        if current
            .as_ref()
            .is_some_and(|note| note.markdown == corrected)
        {
            return Ok(RenderedNoteOutcome::Unchanged);
        }
        let rendered_revision = current.map_or(0, |note| note.revision) + 1;
        append(
            &mut transaction,
            render.meeting,
            rendered_revision,
            NoteRevisionOrigin::Rendered,
            render.rendered_markdown,
        )
        .await?;
        let revision =
            append_replays(&mut transaction, render, rendered_revision, &replays).await?;
        transaction.commit().await?;
        Ok(RenderedNoteOutcome::Appended {
            newest_revision: revision,
        })
    }
}

/// One revision per correction that applied, each with the correction's origin, and one replay
/// row per correction. Returns the newest revision.
async fn append_replays(
    connection: &mut PgConnection,
    render: &RenderedNote<'_>,
    rendered_revision: u32,
    replays: &[CorrectionReplay],
) -> Result<u32> {
    let mut revision = rendered_revision;
    let mut markdown = render.rendered_markdown.to_owned();
    for (correction, replay) in render.corrections.iter().zip(replays) {
        // The same replay as `reapply_corrections`, one step at a time.
        if let Replacement::Done(next) =
            replaced_once(&markdown, &correction.old_text, &correction.new_text)
        {
            markdown = next;
            revision += 1;
            append(
                &mut *connection,
                render.meeting,
                revision,
                correction.origin,
                &markdown,
            )
            .await?;
        }
        sqlx::query(
            "INSERT INTO note_correction_replays
               (meeting_id, rendered_revision, correction_revision, outcome, occurrence_count)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(render.meeting.as_uuid())
        .bind(db_revision(rendered_revision)?)
        .bind(db_revision(correction.revision)?)
        .bind(replay.as_str())
        .bind(replay.occurrence_count())
        .execute(&mut *connection)
        .await?;
    }
    Ok(revision)
}

async fn corrections(
    connection: &mut PgConnection,
    meeting: MeetingId,
) -> Result<Vec<StoredCorrection>> {
    let rows = sqlx::query(
        "SELECT c.revision, r.origin, c.old_text, c.new_text
         FROM note_corrections c
         JOIN note_revisions r ON r.meeting_id = c.meeting_id AND r.revision = c.revision
         WHERE c.meeting_id = $1
           AND NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = $1)
         ORDER BY c.revision",
    )
    .bind(meeting.as_uuid())
    .fetch_all(connection)
    .await?;
    rows.iter().map(stored_correction).collect()
}

fn stored_correction(row: &sqlx::postgres::PgRow) -> Result<StoredCorrection> {
    let revision: i32 = row.try_get("revision")?;
    let origin: String = row.try_get("origin")?;
    Ok(StoredCorrection {
        revision: revision_number(revision, "revision")?,
        origin: NoteRevisionOrigin::parse(&origin)?,
        old_text: row.try_get("old_text")?,
        new_text: row.try_get("new_text")?,
    })
}

async fn append(
    connection: &mut PgConnection,
    meeting: MeetingId,
    revision: u32,
    origin: NoteRevisionOrigin,
    markdown: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO note_revisions (meeting_id, revision, origin, markdown)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(meeting.as_uuid())
    .bind(db_revision(revision)?)
    .bind(origin.as_str())
    .bind(markdown)
    .execute(connection)
    .await?;
    Ok(())
}

fn db_revision(revision: u32) -> Result<i32> {
    i32::try_from(revision).map_err(|_| Error::Corrupt { field: "revision" })
}

fn revision_number(stored: i32, field: &'static str) -> Result<u32> {
    u32::try_from(stored).map_err(|_| Error::Corrupt { field })
}
