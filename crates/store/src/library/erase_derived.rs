//! The derived rows of a purged meeting (decision 65): transcripts, notes, imports, voices,
//! titles and citations, and the owner's facts about it: title edits and the speech mark of
//! decision 121. Derived data is rebuildable from observations, which the purge has erased in the
//! same transaction; the owner's facts name a meeting that no longer has content.

use lifefs_core::MeetingId;
use sqlx::PgConnection;
use sqlx::postgres::{PgArguments, Postgres};
use sqlx::query::Query;
use uuid::Uuid;

use crate::Result;

/// Deletes the meeting's derived rows that hold content, and blanks its titles and job errors.
/// Derived data is rebuildable from observations, and these observations are now erased.
pub(super) async fn erase_derived(connection: &mut PgConnection, meeting: MeetingId) -> Result<()> {
    let id = meeting.as_uuid();
    erase_transcripts_and_notes(connection, id).await?;
    erase_imports_and_voices(connection, id).await?;
    erase_owner_facts(connection, id).await?;
    erase_legacy_rows_and_citations(connection, id).await
}

async fn erase_transcripts_and_notes(connection: &mut PgConnection, id: Uuid) -> Result<()> {
    execute_each(
        connection,
        [
            sqlx::query!("DELETE FROM search_documents WHERE meeting_id = $1", id),
            sqlx::query!("DELETE FROM meeting_transcripts WHERE meeting_id = $1", id),
            // The echo pass's muted spans and the audio lines a transcript merged describe it.
            sqlx::query!("DELETE FROM echo_judgements WHERE meeting_id = $1", id),
            // A verdict names a hash of caption lines, which the erase removes.
            sqlx::query!("DELETE FROM caption_verdicts WHERE meeting_id = $1", id),
            sqlx::query!(
                "DELETE FROM meeting_transcript_audio WHERE meeting_id = $1",
                id
            ),
            sqlx::query!(
                "DELETE FROM meeting_calendar_matches WHERE meeting_id = $1",
                id
            ),
            sqlx::query!("DELETE FROM extractions WHERE meeting_id = $1", id),
            sqlx::query!(
                "DELETE FROM note_correction_replays WHERE meeting_id = $1",
                id
            ),
            sqlx::query!("DELETE FROM note_corrections WHERE meeting_id = $1", id),
            sqlx::query!("DELETE FROM note_revisions WHERE meeting_id = $1", id),
            sqlx::query!("DELETE FROM projection_files WHERE meeting_id = $1", id),
            sqlx::query!("DELETE FROM note_projections WHERE meeting_id = $1", id),
        ],
    )
    .await
}

async fn erase_imports_and_voices(connection: &mut PgConnection, id: Uuid) -> Result<()> {
    execute_each(
        connection,
        [
            // The call's speakers hold the names the owner and the name agent gave its voices.
            sqlx::query!(
                "DELETE FROM speaker_aliases
                 WHERE call_id::text = (SELECT stream_key FROM meetings WHERE id = $1)",
                id
            ),
            sqlx::query!(
                "DELETE FROM speakers
                 WHERE call_id::text = (SELECT stream_key FROM meetings WHERE id = $1)",
                id
            ),
            // Decision 67: the voices taken from the call go with it; their enrolments cascade.
            sqlx::query!(
                "DELETE FROM voiceprints
                 WHERE call_id::text = (SELECT stream_key FROM meetings WHERE id = $1)",
                id
            ),
        ],
    )
    .await
}

/// The owner's title edits and speech mark, and the titles they set.
async fn erase_owner_facts(connection: &mut PgConnection, id: Uuid) -> Result<()> {
    execute_each(
        connection,
        [
            sqlx::query!("DELETE FROM meeting_title_edits WHERE meeting_id = $1", id),
            sqlx::query!("DELETE FROM meeting_speech_marks WHERE meeting_id = $1", id),
            // With its edits gone, the meeting no longer has an owner title.
            sqlx::query!(
                "UPDATE meetings SET title = NULL, title_source = 'captured' WHERE id = $1",
                id
            ),
            // The call book keeps its own copy of the title; a captured meeting's key is its call.
            sqlx::query!(
                "UPDATE calls SET title = NULL
                 WHERE id::text = (SELECT stream_key FROM meetings WHERE id = $1)",
                id
            ),
        ],
    )
    .await
}

async fn erase_legacy_rows_and_citations(connection: &mut PgConnection, id: Uuid) -> Result<()> {
    execute_each(
        connection,
        [
            // An mc-imported meeting's frozen extraction, calendar match and transcription keys.
            sqlx::query!("DELETE FROM legacy_extractions WHERE meeting_id = $1", id),
            sqlx::query!("DELETE FROM calendar_matches WHERE meeting_id = $1", id),
            sqlx::query!(
                "DELETE FROM legacy_mc_transcriptions WHERE meeting_id = $1",
                id
            ),
            sqlx::query!(
                "UPDATE jobs SET last_error = NULL WHERE meeting_id = $1",
                id
            ),
            sqlx::query!(
                "DELETE FROM meeting_title_retries WHERE meeting_id = $1",
                id
            ),
            // Chat steps that cite the meeting quote its content; their meeting links cascade.
            sqlx::query!(
                "DELETE FROM chat_steps s USING chat_step_meetings m
                 WHERE m.chat_id = s.chat_id AND m.seq = s.seq AND m.meeting_id = $1",
                id
            ),
        ],
    )
    .await
}

/// Runs the statements in order. One `?` for the list keeps each caller under the complexity
/// cap, which counts every macro expansion.
async fn execute_each<const N: usize>(
    connection: &mut PgConnection,
    statements: [Query<'static, Postgres, PgArguments>; N],
) -> Result<()> {
    for statement in statements {
        statement.execute(&mut *connection).await?;
    }
    Ok(())
}
