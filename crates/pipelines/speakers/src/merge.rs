//! Merges of two speakers of one call. A merge is local to the call: it never joins two people
//! and never writes or moves a voice vector.
//!
//! The separation can split one voice into two speakers. The owner merges `from` into `into`;
//! the alias is kept so a later diarization pass or a transcript reader maps the old number to
//! the kept one. Aliases are stored flat: no alias points at another alias.

use std::collections::BTreeMap;

use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use lifefs_core::speaker::{SpeakerIdentityError, SpeakerIdentityEvent, speaker_identity_step};

use crate::SpeakersError;
use crate::speakers::{SpeakerAssignment, locked_assignment, set_assignment_in, speaker_number};

/// Alias speaker to the speaker that replaced it, for one call.
///
/// # Errors
/// [`SpeakersError::Stored`] for a speaker number outside 0 to 255, or
/// [`SpeakersError::Database`].
pub(crate) async fn canonical_speakers(
    pool: &PgPool,
    call_id: Uuid,
) -> Result<BTreeMap<u8, u8>, SpeakersError> {
    let rows = sqlx::query_as!(
        StoredAlias,
        "select alias_speaker, canonical_speaker from speaker_aliases where call_id = $1",
        call_id,
    )
    .fetch_all(pool)
    .await?;
    aliases_from_rows(rows)
}

/// Merges speaker `from` into `into`. The `from` row leaves `speakers`. When the owner had
/// confirmed `from` and had made no decision on `into`, `into` takes the confirmed person. When
/// `into` is unassigned it takes a machine suggestion of `from`.
///
/// # Errors
/// [`SpeakersError::UnknownSpeaker`] when the call has no row for either speaker,
/// [`SpeakersError::Invalid`] when the owner confirmed the two as two different people, or
/// confirmed `from` and marked `into` unknown,
/// [`SpeakersError::Invalid`] as [`with_merge`], [`SpeakersError::Stored`] for a stored value
/// outside its range, or [`SpeakersError::Database`].
pub async fn merge_speakers(
    pool: &PgPool,
    call_id: Uuid,
    from: u8,
    into: u8,
) -> Result<(), SpeakersError> {
    let mut transaction = pool.begin().await?;
    // Rows are locked in speaker-number order, as a person delete locks them.
    let (from_assignment, into_assignment) = if from < into {
        let from_assignment = locked_assignment(&mut transaction, call_id, from).await?;
        (
            from_assignment,
            locked_assignment(&mut transaction, call_id, into).await?,
        )
    } else {
        let into_assignment = locked_assignment(&mut transaction, call_id, into).await?;
        (
            locked_assignment(&mut transaction, call_id, from).await?,
            into_assignment,
        )
    };
    refuse_lost_decision(&from_assignment, &into_assignment)?;
    store_merged_aliases(&mut transaction, call_id, from, into).await?;
    carry_identity(
        &mut transaction,
        call_id,
        &from_assignment,
        &into_assignment,
        into,
    )
    .await?;
    sqlx::query!(
        "delete from speakers where call_id = $1 and speaker = $2",
        call_id,
        i16::from(from),
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(())
}

/// Locks the call's aliases and stores them as [`with_merge`] leaves them.
///
/// # Errors
/// As [`with_merge`], [`SpeakersError::Stored`] for a stored speaker number outside 0 to 255, or
/// [`SpeakersError::Database`].
async fn store_merged_aliases(
    transaction: &mut Transaction<'_, Postgres>,
    call_id: Uuid,
    from: u8,
    into: u8,
) -> Result<(), SpeakersError> {
    let rows = sqlx::query_as!(
        StoredAlias,
        "select alias_speaker, canonical_speaker from speaker_aliases where call_id = $1 for update",
        call_id,
    )
    .fetch_all(&mut **transaction)
    .await?;
    let merged = with_merge(aliases_from_rows(rows)?, from, into)?;
    for (alias, canonical) in &merged {
        sqlx::query!(
            "insert into speaker_aliases (call_id, alias_speaker, canonical_speaker) \
             values ($1, $2, $3) \
             on conflict (call_id, alias_speaker) \
             do update set canonical_speaker = excluded.canonical_speaker",
            call_id,
            i16::from(*alias),
            i16::from(*canonical),
        )
        .execute(&mut **transaction)
        .await?;
    }
    Ok(())
}

/// Refuses a merge that would drop a decision of the owner: `into` keeps its own decision, so a
/// confirmation of `from` to another person or onto a speaker marked unknown would be lost, and
/// `from` marked unknown would leave its turns open to a voice match on an undecided `into`.
///
/// # Errors
/// [`SpeakersError::Invalid`] in those three cases.
fn refuse_lost_decision(
    from_assignment: &SpeakerAssignment,
    into_assignment: &SpeakerAssignment,
) -> Result<(), SpeakersError> {
    match (from_assignment, into_assignment) {
        (
            SpeakerAssignment::Confirmed {
                person_id: merged_person,
            },
            SpeakerAssignment::Confirmed {
                person_id: kept_person,
            },
        ) if merged_person != kept_person => Err(invalid(
            "into",
            "the two speakers are confirmed as two different people",
        )),
        (SpeakerAssignment::Confirmed { .. }, SpeakerAssignment::MarkedUnknown) => Err(invalid(
            "into",
            "the owner confirmed the merged speaker and marked the kept one unknown",
        )),
        (
            SpeakerAssignment::MarkedUnknown,
            SpeakerAssignment::Unassigned
            | SpeakerAssignment::SuggestedPerson { .. }
            | SpeakerAssignment::SuggestedName { .. },
        ) => Err(invalid(
            "from",
            "the owner marked the merged speaker unknown; mark the kept one first",
        )),
        (
            SpeakerAssignment::Confirmed { .. },
            SpeakerAssignment::Unassigned
            | SpeakerAssignment::SuggestedPerson { .. }
            | SpeakerAssignment::SuggestedName { .. }
            | SpeakerAssignment::Confirmed { .. },
        )
        | (
            SpeakerAssignment::MarkedUnknown,
            SpeakerAssignment::Confirmed { .. } | SpeakerAssignment::MarkedUnknown,
        )
        | (
            SpeakerAssignment::Unassigned
            | SpeakerAssignment::SuggestedPerson { .. }
            | SpeakerAssignment::SuggestedName { .. },
            SpeakerAssignment::Unassigned
            | SpeakerAssignment::SuggestedPerson { .. }
            | SpeakerAssignment::SuggestedName { .. }
            | SpeakerAssignment::Confirmed { .. }
            | SpeakerAssignment::MarkedUnknown,
        ) => Ok(()),
    }
}

/// The alias map after `from` is merged into `into`. Fails closed on a self merge, on a speaker
/// that is already an alias, and on a stored chain.
///
/// # Errors
/// [`SpeakersError::Invalid`] in each of those three cases.
fn with_merge(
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

/// A `speaker_aliases` row as Postgres returns it.
struct StoredAlias {
    alias_speaker: i16,
    canonical_speaker: i16,
}

fn aliases_from_rows(rows: Vec<StoredAlias>) -> Result<BTreeMap<u8, u8>, SpeakersError> {
    let mut aliases = BTreeMap::new();
    for row in rows {
        let alias = speaker_number(row.alias_speaker)?;
        let canonical = speaker_number(row.canonical_speaker)?;
        aliases.insert(alias, canonical);
    }
    Ok(aliases)
}

/// Carries the merged speaker's identity to the kept one. The owner's confirmation of `from`
/// moves through [`speaker_identity_step`], so it never replaces a decision the owner made on
/// `into`. A machine suggestion of `from` moves only onto an unassigned `into`, as the
/// same machine event.
async fn carry_identity(
    transaction: &mut Transaction<'_, Postgres>,
    call_id: Uuid,
    merged: &SpeakerAssignment,
    kept: &SpeakerAssignment,
    into: u8,
) -> Result<(), SpeakersError> {
    match (merged, kept) {
        (SpeakerAssignment::Confirmed { .. }, _) => {
            let event = SpeakerIdentityEvent::Merged {
                merged: merged.identity(),
            };
            match speaker_identity_step(kept.identity(), event) {
                Ok(next) if next != kept.identity() => {
                    set_assignment_in(transaction, call_id, into, merged).await?;
                }
                Ok(_) | Err(SpeakerIdentityError::OwnerDecided { .. }) => {}
                Err(refused @ SpeakerIdentityError::NoPerson { .. }) => {
                    return Err(SpeakersError::Stored(refused.to_string()));
                }
            }
        }
        (
            SpeakerAssignment::SuggestedPerson { .. } | SpeakerAssignment::SuggestedName { .. },
            SpeakerAssignment::Unassigned,
        ) => {
            set_assignment_in(transaction, call_id, into, merged).await?;
        }
        (SpeakerAssignment::Unassigned | SpeakerAssignment::MarkedUnknown, _)
        | (
            SpeakerAssignment::SuggestedPerson { .. } | SpeakerAssignment::SuggestedName { .. },
            SpeakerAssignment::SuggestedPerson { .. }
            | SpeakerAssignment::SuggestedName { .. }
            | SpeakerAssignment::Confirmed { .. }
            | SpeakerAssignment::MarkedUnknown,
        ) => {}
    }
    Ok(())
}
