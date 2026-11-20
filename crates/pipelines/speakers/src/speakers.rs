//! The speakers of one call and who each one is. The `speakers` row is the one place a speaker's
//! identity is stored; the three columns always agree, here and in the table's CHECK.

use std::collections::BTreeMap;

use lifefs_core::speaker::{
    SpeakerIdentity, SpeakerIdentityError, SpeakerIdentityEvent, speaker_identity_step,
};
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::SpeakersError;
pub use crate::assignment::SpeakerAssignment;
use crate::people::PersonId;

/// One speaker of a call. `display_name` is the tied person's name, for every assignment that
/// carries a person. `Debug` prints the name's length only.
#[derive(Clone, PartialEq, Eq)]
pub struct MeetingSpeaker {
    pub call_id: Uuid,
    pub speaker: u8,
    pub assignment: SpeakerAssignment,
    pub display_name: Option<String>,
}

// Hand-written so a `?speaker` in a log never prints a name.
impl std::fmt::Debug for MeetingSpeaker {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MeetingSpeaker")
            .field("call_id", &self.call_id)
            .field("speaker", &self.speaker)
            .field("assignment", &self.assignment)
            .field(
                "display_name_chars",
                &self
                    .display_name
                    .as_deref()
                    .map(|name| name.chars().count()),
            )
            .finish()
    }
}

pub(crate) fn speaker_number(stored: i16) -> Result<u8, SpeakersError> {
    u8::try_from(stored)
        .map_err(|_out_of_range| SpeakersError::Stored("speaker number out of range".into()))
}

fn meeting_speaker(call_id: Uuid, row: &PgRow) -> Result<MeetingSpeaker, SpeakersError> {
    let identity: String = row.try_get("identity")?;
    Ok(MeetingSpeaker {
        call_id,
        speaker: speaker_number(row.try_get("speaker")?)?,
        assignment: SpeakerAssignment::from_columns(
            &identity,
            row.try_get("person_id")?,
            row.try_get("suggested_name")?,
        )?,
        display_name: row.try_get("display_name")?,
    })
}

/// Inserts a row as `unassigned` for each speaker the call lacks. Existing rows stay as they are,
/// and a number merged into another speaker gets no row again.
///
/// # Errors
/// [`SpeakersError::Database`] when the write fails.
pub(crate) async fn ensure_speakers(
    pool: &PgPool,
    call_id: Uuid,
    speakers: &[u8],
) -> Result<(), SpeakersError> {
    let numbers: Vec<i16> = speakers.iter().copied().map(i16::from).collect();
    sqlx::query(
        "insert into speakers (call_id, speaker, identity) \
         select $1, number, $3 from unnest($2::smallint[]) as number \
         where not exists (select 1 from speaker_aliases a \
                           where a.call_id = $1 and a.alias_speaker = number) \
         on conflict (call_id, speaker) do nothing",
    )
    .bind(call_id)
    .bind(numbers)
    .bind(<&'static str>::from(SpeakerIdentity::Unassigned))
    .execute(pool)
    .await?;
    Ok(())
}

/// The call's speakers, by number.
///
/// # Errors
/// [`SpeakersError::Database`] when the read fails, [`SpeakersError::Stored`] for a bad row.
pub async fn list_speakers(
    pool: &PgPool,
    call_id: Uuid,
) -> Result<Vec<MeetingSpeaker>, SpeakersError> {
    let rows = sqlx::query(
        "select s.speaker, s.identity, s.person_id, s.suggested_name, p.display_name \
         from speakers s left join people p on p.id = s.person_id \
         where s.call_id = $1 order by s.speaker",
    )
    .bind(call_id)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| meeting_speaker(call_id, row))
        .collect()
}

/// Sets who a speaker is. The move goes through [`speaker_identity_step`]: a machine assignment
/// leaves a `confirmed` or `marked_unknown` row as it is, and the owner's answer always lands.
///
/// # Errors
/// [`SpeakersError::UnknownSpeaker`] when the call has no such speaker row,
/// [`SpeakersError::Database`] when the write fails.
pub(crate) async fn set_assignment(
    pool: &PgPool,
    call_id: Uuid,
    speaker: u8,
    assignment: &SpeakerAssignment,
) -> Result<(), SpeakersError> {
    let mut transaction = pool.begin().await?;
    set_assignment_in(&mut transaction, call_id, speaker, assignment).await?;
    transaction.commit().await?;
    Ok(())
}

/// [`set_assignment`] inside the caller's transaction.
///
/// # Errors
/// As [`set_assignment`].
pub(crate) async fn set_assignment_in(
    transaction: &mut Transaction<'_, Postgres>,
    call_id: Uuid,
    speaker: u8,
    assignment: &SpeakerAssignment,
) -> Result<(), SpeakersError> {
    step_in(
        transaction,
        call_id,
        speaker,
        assignment.event(),
        assignment,
    )
    .await
}

/// Leaves every speaker tied to a deleted person unassigned, confirmed ones included. Returns
/// how many speakers changed. Errors as [`set_assignment`].
pub(crate) async fn release_person_in(
    transaction: &mut Transaction<'_, Postgres>,
    person_id: PersonId,
) -> Result<u64, SpeakersError> {
    let tied: Vec<(Uuid, i16)> = sqlx::query_as(
        "select call_id, speaker from speakers where person_id = $1 \
         order by call_id, speaker for update",
    )
    .bind(person_id.0)
    .fetch_all(&mut **transaction)
    .await?;
    for (call_id, speaker) in &tied {
        step_in(
            transaction,
            *call_id,
            speaker_number(*speaker)?,
            SpeakerIdentityEvent::PersonDeleted,
            &SpeakerAssignment::Unassigned,
        )
        .await?;
    }
    Ok(u64::try_from(tied.len()).unwrap_or(u64::MAX))
}

/// Moves the speaker's row by `event` and writes the columns of `assignment`, which must be the
/// assignment the step lands on.
async fn step_in(
    transaction: &mut Transaction<'_, Postgres>,
    call_id: Uuid,
    speaker: u8,
    event: SpeakerIdentityEvent,
    assignment: &SpeakerAssignment,
) -> Result<(), SpeakersError> {
    let current = locked_identity(transaction, call_id, speaker).await?;
    let next = match speaker_identity_step(current, event) {
        Ok(next) => next,
        // The owner's decision is kept; the machine write is dropped, not failed.
        Err(SpeakerIdentityError::OwnerDecided { .. }) => return Ok(()),
        Err(refused @ SpeakerIdentityError::NoPerson { .. }) => {
            return Err(SpeakersError::Stored(refused.to_string()));
        }
    };
    if next != assignment.identity() {
        return Err(SpeakersError::Stored(
            "speaker step landed apart from the written assignment".into(),
        ));
    }
    let identity: &'static str = next.into();
    sqlx::query(
        "update speakers set identity = $3, person_id = $4, suggested_name = $5, \
         updated_at = now() where call_id = $1 and speaker = $2",
    )
    .bind(call_id)
    .bind(i16::from(speaker))
    .bind(identity)
    .bind(assignment.person_id())
    .bind(assignment.suggested_name())
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

/// Withdraws a voice match: a speaker that is `suggested` as a person goes
/// back to `unassigned`. A name suggestion and the owner's answers stay.
///
/// # Errors
/// As [`set_assignment`].
pub(crate) async fn withdraw_voice_match(
    pool: &PgPool,
    call_id: Uuid,
    speaker: u8,
) -> Result<(), SpeakersError> {
    let mut transaction = pool.begin().await?;
    match locked_assignment(&mut transaction, call_id, speaker).await? {
        SpeakerAssignment::SuggestedPerson { .. } => {
            set_assignment_in(
                &mut transaction,
                call_id,
                speaker,
                &SpeakerAssignment::Unassigned,
            )
            .await?;
        }
        SpeakerAssignment::Unassigned
        | SpeakerAssignment::SuggestedName { .. }
        | SpeakerAssignment::Confirmed { .. }
        | SpeakerAssignment::MarkedUnknown => {}
    }
    transaction.commit().await?;
    Ok(())
}

/// Locks the speaker's row and reads its whole assignment.
///
/// # Errors
/// [`SpeakersError::UnknownSpeaker`] when the call has no such speaker row,
/// [`SpeakersError::Stored`] for columns that disagree.
pub(crate) async fn locked_assignment(
    transaction: &mut Transaction<'_, Postgres>,
    call_id: Uuid,
    speaker: u8,
) -> Result<SpeakerAssignment, SpeakersError> {
    let row = sqlx::query(
        "select identity, person_id, suggested_name from speakers \
         where call_id = $1 and speaker = $2 for update",
    )
    .bind(call_id)
    .bind(i16::from(speaker))
    .fetch_optional(&mut **transaction)
    .await?
    .ok_or(SpeakersError::UnknownSpeaker { call_id, speaker })?;
    let identity: String = row.try_get("identity")?;
    SpeakerAssignment::from_columns(
        &identity,
        row.try_get("person_id")?,
        row.try_get("suggested_name")?,
    )
}

/// Locks the speaker's row and reads its identity, so a step and its write see one value.
///
/// # Errors
/// [`SpeakersError::UnknownSpeaker`] when the call has no such speaker row,
/// [`SpeakersError::Stored`] for an identity outside the closed set.
pub(crate) async fn locked_identity(
    transaction: &mut Transaction<'_, Postgres>,
    call_id: Uuid,
    speaker: u8,
) -> Result<SpeakerIdentity, SpeakersError> {
    let stored: Option<String> = sqlx::query_scalar(
        "select identity from speakers where call_id = $1 and speaker = $2 for update",
    )
    .bind(call_id)
    .bind(i16::from(speaker))
    .fetch_optional(&mut **transaction)
    .await?;
    let stored = stored.ok_or(SpeakersError::UnknownSpeaker { call_id, speaker })?;
    stored
        .parse::<SpeakerIdentity>()
        .map_err(|unknown| SpeakersError::Stored(unknown.to_string()))
}

/// The name to print for each speaker number: `confirmed` people only. A
/// merged-away number gets the name of the speaker it was merged into.
///
/// # Errors
/// [`SpeakersError::Database`] when a read fails.
pub(crate) async fn display_names(
    pool: &PgPool,
    call_id: Uuid,
) -> Result<BTreeMap<u8, String>, SpeakersError> {
    let rows = sqlx::query(
        "select s.speaker, p.display_name from speakers s \
         join people p on p.id = s.person_id \
         where s.call_id = $1 and s.identity = 'confirmed'",
    )
    .bind(call_id)
    .fetch_all(pool)
    .await?;
    let mut names = BTreeMap::new();
    for row in &rows {
        names.insert(
            speaker_number(row.try_get("speaker")?)?,
            row.try_get::<String, _>("display_name")?,
        );
    }
    let aliases = crate::merge::canonical_speakers(pool, call_id).await?;
    for (alias, canonical) in aliases {
        if let Some(name) = names.get(&canonical).cloned() {
            names.insert(alias, name);
        }
    }
    Ok(names)
}
