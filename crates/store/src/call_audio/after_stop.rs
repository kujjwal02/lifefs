//! A transcript window keeps no word said after the user stopped the call that recorded it
//! (decision 104). The desktop holds the audio only at its next reconcile after it hears of the
//! Stop, so a window may hold up to one live read (10 s) of speech past the Stop. The window
//! keeps its time, its length and its speech spans: the call's record still shows the audio ran.
//! The words go before the window is inserted, so they never reach a row or the search index.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::CallAudioLine;
use sqlx::PgConnection;

use super::key_book;
use crate::Result;

/// `line` without the words said after a user Stop of its call. `None` when it is no transcript
/// window, or when no word goes.
///
/// # Errors
/// [`crate::Error::Corrupt`] for a stored call that does not parse, or
/// [`crate::Error::Database`].
pub(super) async fn without_words_after_stop(
    connection: &mut PgConnection,
    line: &CallAudioLine,
) -> Result<Option<CallAudioLine>> {
    let CallAudioLine::TranscriptWindow {
        call_key,
        stem,
        window,
        window_started_at,
        provider,
        words,
        audio,
        heard_as,
    } = line.clone()
    else {
        return Ok(None);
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
        return Ok(None);
    }
    Ok(Some(CallAudioLine::TranscriptWindow {
        call_key,
        stem,
        window,
        window_started_at,
        provider,
        words: kept,
        audio,
        heard_as,
    }))
}
