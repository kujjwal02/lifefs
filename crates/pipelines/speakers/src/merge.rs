//! Merges of two speakers of one call. A merge is local to the call: it never joins two people
//! and never writes or moves a voice vector.
//!
//! The separation can split one voice into two speakers. The owner merges `from` into `into`;
//! the alias is kept so a later diarization pass or a transcript reader maps the old number to
//! the kept one. Aliases are stored flat: no alias points at another alias.

use std::collections::BTreeMap;

use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use lifefs_core::speaker::{SpeakerIdentityError, SpeakerIdentityEvent, speaker_identity_step};

use crate::SpeakersError;
use crate::speakers::locked_identity;

/// Alias speaker to the speaker that replaced it, for one call.
///
/// # Errors
/// [`SpeakersError::Stored`] for a speaker number outside 0 to 255, or
/// [`SpeakersError::Database`].
pub async fn canonical_speakers(
    pool: &PgPool,
    call_id: Uuid,
) -> Result<BTreeMap<u8, u8>, SpeakersError> {
    let rows = sqlx::query(
        "select alias_speaker, canonical_speaker from speaker_aliases where call_id = $1",
    )
    .bind(call_id)
    .fetch_all(pool)
    .await?;
    aliases_from_rows(&rows)
}

/// Merges speaker `from` into `into`. The `from` row leaves `speakers`. When the owner had
/// confirmed `from` and had made no decision on `into`, `into` takes the confirmed person.
///
/// # Errors
/// [`SpeakersError::UnknownSpeaker`] when the call has no row for either speaker,
/// [`SpeakersError::Invalid`] as [`with_merge`], [`SpeakersError::Stored`] for a stored value
/// outside its range, or [`SpeakersError::Database`].
pub async fn merge_speakers(
    pool: &PgPool,
    call_id: Uuid,
    from: u8,
    into: u8,
) -> Result<(), SpeakersError> {
    let mut transaction = pool.begin().await?;
    locked_identity(&mut transaction, call_id, from).await?;
    locked_identity(&mut transaction, call_id, into).await?;
    let rows = sqlx::query(
        "select alias_speaker, canonical_speaker from speaker_aliases where call_id = $1 for update",
    )
    .bind(call_id)
    .fetch_all(&mut *transaction)
    .await?;
    let merged = with_merge(aliases_from_rows(&rows)?, from, into)?;
    for (alias, canonical) in &merged {
        sqlx::query(
            "insert into speaker_aliases (call_id, alias_speaker, canonical_speaker) \
             values ($1, $2, $3) \
             on conflict (call_id, alias_speaker) \
             do update set canonical_speaker = excluded.canonical_speaker",
        )
        .bind(call_id)
        .bind(i16::from(*alias))
        .bind(i16::from(*canonical))
        .execute(&mut *transaction)
        .await?;
    }
    carry_identity(&mut transaction, call_id, from, into).await?;
    sqlx::query("delete from speakers where call_id = $1 and speaker = $2")
        .bind(call_id)
        .bind(i16::from(from))
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(())
}

/// The alias map after `from` is merged into `into`. Fails closed on a self merge, on a speaker
/// that is already an alias, and on a stored chain.
///
/// # Errors
/// [`SpeakersError::Invalid`] in each of those three cases.
pub fn with_merge(
    mut aliases: BTreeMap<u8, u8>,
    from: u8,
    into: u8,
) -> Result<BTreeMap<u8, u8>, SpeakersError> {
    if from == into {
        return Err(invalid("from", "a speaker cannot merge into itself"));
    }
    if aliases
        .values()
        .any(|canonical| aliases.contains_key(canonical))
    {
        return Err(invalid("speaker_aliases", "stored aliases form a chain"));
    }
    if aliases.contains_key(&from) || aliases.contains_key(&into) {
        return Err(invalid("from", "the speaker was merged before"));
    }
    for canonical in aliases.values_mut() {
        if *canonical == from {
            *canonical = into;
        }
    }
    aliases.insert(from, into);
    Ok(aliases)
}

const fn invalid(field: &'static str, reason: &'static str) -> SpeakersError {
    SpeakersError::Invalid { field, reason }
}

fn aliases_from_rows(rows: &[sqlx::postgres::PgRow]) -> Result<BTreeMap<u8, u8>, SpeakersError> {
    let mut aliases = BTreeMap::new();
    for row in rows {
        let alias = speaker_number(row.try_get("alias_speaker")?)?;
        let canonical = speaker_number(row.try_get("canonical_speaker")?)?;
        aliases.insert(alias, canonical);
    }
    Ok(aliases)
}

fn speaker_number(stored: i16) -> Result<u8, SpeakersError> {
    u8::try_from(stored)
        .map_err(|_| SpeakersError::Stored("speaker number outside 0 to 255".to_owned()))
}

/// Carries the merged speaker's identity to the kept one where [`speaker_identity_step`] says
/// so: the owner's confirmation of `from` survives the merge, but never replaces a decision the
/// owner made on `into`.
async fn carry_identity(
    transaction: &mut Transaction<'_, Postgres>,
    call_id: Uuid,
    from: u8,
    into: u8,
) -> Result<(), SpeakersError> {
    let merged = locked_identity(transaction, call_id, from).await?;
    let kept = locked_identity(transaction, call_id, into).await?;
    let next = match speaker_identity_step(kept, SpeakerIdentityEvent::Merged { merged }) {
        Ok(next) if next != kept => next,
        Ok(_) | Err(SpeakerIdentityError::OwnerDecided { .. }) => return Ok(()),
    };
    // The step moves the kept speaker only to the merged speaker's identity, so the person
    // columns come from the merged row.
    sqlx::query(
        "update speakers kept \
         set identity = $4, person_id = merged.person_id, \
             suggested_name = merged.suggested_name, updated_at = now() \
         from speakers merged \
         where kept.call_id = $1 and kept.speaker = $3 \
           and merged.call_id = $1 and merged.speaker = $2",
    )
    .bind(call_id)
    .bind(i16::from(from))
    .bind(i16::from(into))
    .bind(<&'static str>::from(next))
    .execute(&mut **transaction)
    .await?;
    Ok(())
}
