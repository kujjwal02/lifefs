//! The call that owns a capture on the Mac, with its input lines, for the server's answer to the
//! Mac's transcribe step: does the call have captions (decision 151). The ownership rule picks
//! the call from the capture's call key and its end, as it does for the capture's own lines.

use jiff::Timestamp;
use lifefs_core::{Call, CallId, CallKey, ObservationId};
use sqlx::PgConnection;

use crate::call_audio::owning_call_in;
use crate::meeting_pipeline::InputObservation;
use crate::{Result, Store};

/// Where the call of a capture stands, with the lines a meeting input of it would hold.
#[derive(Debug, Clone)]
pub enum CaptureCall {
    /// No call of the key owns the capture's time: the source's lines have not arrived, or never
    /// will.
    NoCall,
    /// The call is open, or it ended in a drop it can still rejoin from.
    Open { inputs: Vec<InputObservation> },
    /// No session can open the call again ([`Call::has_ended_for_good`]).
    EndedForGood { inputs: Vec<InputObservation> },
}

impl Store {
    /// The call that owns a capture of `key` whose last sample is at `capture_ended_at`, as it
    /// stands at `now`.
    ///
    /// # Errors
    /// [`crate::Error::Corrupt`] or [`crate::Error::Json`] for a stored call or line that does
    /// not parse, or [`crate::Error::Database`].
    pub async fn capture_call(
        &self,
        key: &CallKey,
        capture_ended_at: Timestamp,
        now: Timestamp,
    ) -> Result<CaptureCall> {
        let mut connection = self.pool.acquire().await?;
        let Some(call_id) = owning_call_in(&mut connection, key, capture_ended_at).await? else {
            return Ok(CaptureCall::NoCall);
        };
        let Some(call) = stored_call(&mut connection, call_id).await? else {
            return Ok(CaptureCall::NoCall);
        };
        let inputs = input_lines(&mut connection, call_id).await?;
        Ok(if call.has_ended_for_good(now, self.call_limits) {
            CaptureCall::EndedForGood { inputs }
        } else {
            CaptureCall::Open { inputs }
        })
    }
}

async fn stored_call(connection: &mut PgConnection, id: CallId) -> Result<Option<Call>> {
    let stored = sqlx::query_scalar!("SELECT call FROM calls WHERE id = $1", id.as_uuid())
        .fetch_optional(connection)
        .await?;
    Ok(stored.map(serde_json::from_value).transpose()?)
}

/// The call's lines that a meeting input holds, in the order the transcribe step reads them.
async fn input_lines(connection: &mut PgConnection, id: CallId) -> Result<Vec<InputObservation>> {
    let rows = sqlx::query!(
        r#"SELECT o.id, o.source_kind, o.raw
           FROM call_lines l JOIN observations o ON o.id = l.observation_id
           WHERE l.call_id = $1 AND l.is_input
           ORDER BY o.observed_at, length(o.external_id), o.external_id"#,
        id.as_uuid(),
    )
    .fetch_all(connection)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(InputObservation {
                id: ObservationId::from_uuid(row.id),
                source_kind: row.source_kind.parse()?,
                raw: row.raw,
            })
        })
        .collect()
}
