//! The desktop's copies of redacted lines (decision 87). The desktop keeps the `call-audio` row
//! it sent in its outbox and the call folder's `diarization.json`, both with every vector. The
//! list names each redacted line and the speakers erased from it, for the erase list of the
//! purge-due poll. A desktop erase is idempotent, so the list holds every redaction and needs no
//! acknowledgement: a copy that holds no listed vector is left as it is. The list grows by one
//! entry per redacted line and is never pruned.

use lifefs_core::CallKey;
use sqlx::Row;

use crate::{Error, Result, Store};

/// One redacted line the desktop must erase vectors from. `external_id` names the outbox row
/// and the line; `speakers` are the speaker numbers whose vectors the server erased from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopVoiceErase {
    pub call_key: CallKey,
    pub external_id: String,
    pub speakers: Vec<u8>,
}

/// Every redacted line with its erased speakers, by external id.
///
/// # Errors
/// [`Error::Corrupt`] for a stored speaker number outside 0 to 255, or [`Error::Database`].
pub async fn desktop_voice_erases(store: &Store) -> Result<Vec<DesktopVoiceErase>> {
    let rows = sqlx::query(
        "SELECT o.stream_key, o.external_id, array_agg(r.speaker ORDER BY r.speaker) AS speakers
         FROM observation_voice_redactions r JOIN observations o ON o.id = r.observation_id
         GROUP BY o.id, o.stream_key, o.external_id ORDER BY o.external_id",
    )
    .fetch_all(&store.pool)
    .await?;
    rows.iter()
        .map(|row| {
            let speakers: Vec<i16> = row.try_get("speakers")?;
            let call_key: String = row.try_get("stream_key")?;
            Ok(DesktopVoiceErase {
                call_key: CallKey::parse(&call_key).map_err(|_| Error::Corrupt {
                    field: "observations.stream_key",
                })?,
                external_id: row.try_get("external_id")?,
                speakers: speakers
                    .into_iter()
                    .map(|speaker| {
                        u8::try_from(speaker).map_err(|_| Error::Corrupt {
                            field: "observation_voice_redactions.speaker",
                        })
                    })
                    .collect::<Result<_>>()?,
            })
        })
        .collect()
}
