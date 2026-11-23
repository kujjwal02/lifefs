//! A transcript window keeps no word said after the user stopped the call that recorded it
//! (decision 101). The desktop holds the audio only at its next reconcile after it hears of the
//! Stop, so a window may hold up to one live read (10 s) of speech past the Stop. The window
//! keeps its time, its length and its speech spans: the call's record still shows the audio ran.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallAudioLine, ObservationId};
use sqlx::PgConnection;

use super::key_book;
use crate::Result;
use crate::observations::{ReplacedSearch, replace_inserted_in};

/// Drops from the window just stored as `observation` each word said after a user Stop of its
/// call. Writes nothing when no word goes.
///
/// # Errors
/// [`crate::Error::Corrupt`] for a stored call that does not parse, [`crate::Error::Json`] or
/// [`crate::Error::Database`].
pub(super) async fn strip_words_after_stop(
    connection: &mut PgConnection,
    observation: ObservationId,
    line: &CallAudioLine,
) -> Result<()> {
    let CallAudioLine::TranscriptWindow {
        call_key,
        stem,
        window,
        window_started_at,
        provider,
        words,
        audio,
    } = line.clone()
    else {
        return Ok(());
    };
    let book = key_book(connection, call_key.as_str()).await?;
    let word_count = words.len();
    let kept: Vec<_> = words
        .into_iter()
        .filter(|word| {
            // A time past the range is no real word; it counts as after any Stop.
            let said_at = window_started_at
                .checked_add(SignedDuration::from_millis(i64::from(word.start_ms)))
                .unwrap_or(Timestamp::MAX);
            !book.is_after_user_stop(said_at)
        })
        .collect();
    if kept.len() == word_count {
        return Ok(());
    }
    let stripped = CallAudioLine::TranscriptWindow {
        call_key,
        stem,
        window,
        window_started_at,
        provider,
        words: kept,
        audio,
    };
    replace_inserted_in(
        connection,
        observation,
        &serde_json::to_vec(&stripped)?,
        ReplacedSearch::IndexBody,
    )
    .await
}
