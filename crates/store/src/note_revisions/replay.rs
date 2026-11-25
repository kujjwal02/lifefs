//! A render's revisions (decision 76). Each render appends a `rendered` revision, then replays
//! every stored correction whose old text occurs once in the new note where the note format
//! allows a change, one revision each with the correction's origin. A correction that no longer applies is
//! kept and reported, never dropped.

use lifefs_core::MeetingId;
use sqlx::PgConnection;

use super::{KeepsNoteShape, NoteRevisionOrigin, Replacement, lock_note, newest, replaced_once};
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
enum CorrectionReplay {
    Applied,
    Stale(StaleReason),
}

impl CorrectionReplay {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Stale(StaleReason::OldTextMissing) => "old_text_missing",
            Self::Stale(StaleReason::OldTextRepeated { .. }) => "old_text_repeated",
            Self::Stale(StaleReason::BreaksNoteShape) => "breaks_note_shape",
        }
    }

    fn occurrence_count(self) -> Option<i32> {
        match self {
            Self::Stale(StaleReason::OldTextRepeated { occurrence_count }) => {
                Some(i32::try_from(occurrence_count).unwrap_or(i32::MAX))
            }
            Self::Applied
            | Self::Stale(StaleReason::OldTextMissing | StaleReason::BreaksNoteShape) => None,
        }
    }
}

/// Why the newest render could not replay a correction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaleReason {
    OldTextMissing,
    OldTextRepeated {
        occurrence_count: u32,
    },
    /// On the new note the replacement would change the note's shape.
    BreaksNoteShape,
}

/// A correction the newest render could not replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleCorrection {
    pub correction: StoredCorrection,
    pub reason: StaleReason,
}

/// A render to record: the note as the projector fitted it, before any correction, and the
/// corrections the render replayed on it, under the note format's rule.
#[derive(Clone, Copy)]
pub struct RenderedNote<'a> {
    pub meeting: MeetingId,
    pub rendered_markdown: &'a str,
    pub corrections: &'a [StoredCorrection],
    pub keeps_shape: &'a KeepsNoteShape,
}

/// What [`Store::record_rendered_note`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderedNoteOutcome {
    /// A `rendered` revision and one revision per replayed correction were appended.
    Appended,
    /// The newest revision already holds the corrected note. Nothing was written.
    Unchanged,
    /// The meeting is deleted. Nothing was written.
    MeetingDeleted,
    /// An editor stored a correction after the render read them. Nothing was written: the
    /// render must run again, or the new correction would sit under a `rendered` revision.
    CorrectionsChanged,
}

/// Replays `corrections` in revision order on `markdown` and returns the corrected note. The
/// rule is the editor's: the old text must occur once where the note format allows a change.
#[must_use]
pub fn reapply_corrections(
    markdown: &str,
    corrections: &[StoredCorrection],
    keeps_shape: &KeepsNoteShape,
) -> String {
    replay_steps(markdown, corrections, keeps_shape)
        .into_iter()
        .rev()
        .find_map(|step| step.corrected)
        .unwrap_or_else(|| markdown.to_owned())
}

/// What one correction did in a replay, and the note after it when it applied.
struct ReplayStep {
    replay: CorrectionReplay,
    corrected: Option<String>,
}

/// One step per correction, in the same order.
fn replay_steps(
    markdown: &str,
    corrections: &[StoredCorrection],
    keeps_shape: &KeepsNoteShape,
) -> Vec<ReplayStep> {
    let mut current = markdown.to_owned();
    let mut steps = Vec::with_capacity(corrections.len());
    for correction in corrections {
        let replacement = replaced_once(
            &current,
            &correction.old_text,
            &correction.new_text,
            keeps_shape,
        );
        let step = match replacement {
            // The shape rule refuses a blank note, so a replay names that cause.
            Replacement::BreaksNoteShape | Replacement::LeavesNoteBlank => ReplayStep {
                replay: CorrectionReplay::Stale(StaleReason::BreaksNoteShape),
                corrected: None,
            },
            Replacement::Done(next) => {
                current.clone_from(&next);
                ReplayStep {
                    replay: CorrectionReplay::Applied,
                    corrected: Some(next),
                }
            }
            Replacement::Missing => ReplayStep {
                replay: CorrectionReplay::Stale(StaleReason::OldTextMissing),
                corrected: None,
            },
            Replacement::Repeated { occurrence_count } => ReplayStep {
                replay: CorrectionReplay::Stale(StaleReason::OldTextRepeated { occurrence_count }),
                corrected: None,
            },
        };
        steps.push(step);
    }
    steps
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
        let rows = sqlx::query!(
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
            meeting.as_uuid(),
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                let reason = match (row.outcome.as_str(), row.occurrence_count) {
                    ("old_text_missing", None) => StaleReason::OldTextMissing,
                    ("old_text_repeated", Some(count)) => StaleReason::OldTextRepeated {
                        occurrence_count: revision_number(count, "occurrence_count")?,
                    },
                    ("breaks_note_shape", None) => StaleReason::BreaksNoteShape,
                    _ => return Err(Error::Corrupt { field: "outcome" }),
                };
                Ok(StaleCorrection {
                    correction: stored_correction(CorrectionRow {
                        revision: row.revision,
                        origin: row.origin,
                        old_text: row.old_text,
                        new_text: row.new_text,
                    })?,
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
        let is_deleted = sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM meeting_deletions WHERE meeting_id = $1)
                 AS "is_deleted!""#,
            id,
        )
        .fetch_one(&mut *transaction)
        .await?;
        if is_deleted {
            return Ok(RenderedNoteOutcome::MeetingDeleted);
        }
        if corrections(&mut transaction, render.meeting).await? != render.corrections {
            return Ok(RenderedNoteOutcome::CorrectionsChanged);
        }
        let steps = replay_steps(
            render.rendered_markdown,
            render.corrections,
            render.keeps_shape,
        );
        let corrected = steps
            .iter()
            .rev()
            .find_map(|step| step.corrected.as_deref())
            .unwrap_or(render.rendered_markdown);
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
        append_replays(&mut transaction, render, rendered_revision, &steps).await?;
        transaction.commit().await?;
        Ok(RenderedNoteOutcome::Appended)
    }
}

/// One revision per correction that applied, each with the correction's origin, and one replay
/// row per correction.
async fn append_replays(
    connection: &mut PgConnection,
    render: &RenderedNote<'_>,
    rendered_revision: u32,
    steps: &[ReplayStep],
) -> Result<()> {
    let mut revision = rendered_revision;
    for (correction, step) in render.corrections.iter().zip(steps) {
        if let Some(corrected) = &step.corrected {
            revision += 1;
            append(
                &mut *connection,
                render.meeting,
                revision,
                correction.origin,
                corrected,
            )
            .await?;
        }
        let replay = step.replay;
        sqlx::query!(
            "INSERT INTO note_correction_replays
               (meeting_id, rendered_revision, correction_revision, outcome, occurrence_count)
             VALUES ($1, $2, $3, $4, $5)",
            render.meeting.as_uuid(),
            db_revision(rendered_revision)?,
            db_revision(correction.revision)?,
            replay.as_str(),
            replay.occurrence_count(),
        )
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}

async fn corrections(
    connection: &mut PgConnection,
    meeting: MeetingId,
) -> Result<Vec<StoredCorrection>> {
    let rows = sqlx::query_as!(
        CorrectionRow,
        "SELECT c.revision, r.origin, c.old_text, c.new_text
         FROM note_corrections c
         JOIN note_revisions r ON r.meeting_id = c.meeting_id AND r.revision = c.revision
         WHERE c.meeting_id = $1
           AND NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = $1)
         ORDER BY c.revision",
        meeting.as_uuid(),
    )
    .fetch_all(connection)
    .await?;
    rows.into_iter().map(stored_correction).collect()
}

/// One stored correction with the origin of the revision it made.
struct CorrectionRow {
    revision: i32,
    origin: String,
    old_text: String,
    new_text: String,
}

fn stored_correction(row: CorrectionRow) -> Result<StoredCorrection> {
    Ok(StoredCorrection {
        revision: revision_number(row.revision, "revision")?,
        origin: NoteRevisionOrigin::parse(&row.origin)?,
        old_text: row.old_text,
        new_text: row.new_text,
    })
}

async fn append(
    connection: &mut PgConnection,
    meeting: MeetingId,
    revision: u32,
    origin: NoteRevisionOrigin,
    markdown: &str,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO note_revisions (meeting_id, revision, origin, markdown)
         VALUES ($1, $2, $3, $4)",
        meeting.as_uuid(),
        db_revision(revision)?,
        origin.as_str(),
        markdown,
    )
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
