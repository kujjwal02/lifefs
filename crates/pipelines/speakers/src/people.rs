//! The people the owner knows. A person exists before any voice is stored for them.

use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::SpeakersError;

const MAX_NAME_CHARS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PersonId(pub Uuid);

/// Whether the owner asked lifefs to remember this person's voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceEnrollment {
    NotEnrolled,
    /// `samples` counts the stored voiceprints.
    Enrolled {
        samples: u32,
    },
}

/// `Debug` prints the name's length only.
#[derive(Clone, PartialEq, Eq)]
pub struct Person {
    pub id: PersonId,
    pub display_name: String,
    pub voice: VoiceEnrollment,
    /// Calls in which a speaker is confirmed as this person.
    pub meeting_count: u32,
}

// Hand-written so a `?person` in a log never prints a name.
impl std::fmt::Debug for Person {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Person")
            .field("id", &self.id)
            .field("display_name_chars", &self.display_name.chars().count())
            .field("voice", &self.voice)
            .field("meeting_count", &self.meeting_count)
            .finish()
    }
}

/// The name as stored: trimmed, 1 to 100 characters, no control characters. Same rule as mrec
/// `valid_name`.
fn checked_name(display_name: &str) -> Result<&str, SpeakersError> {
    let name = display_name.trim();
    if name.is_empty() {
        return Err(SpeakersError::Invalid {
            field: "display_name",
            reason: "must not be empty",
        });
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(SpeakersError::Invalid {
            field: "display_name",
            reason: "must be at most 100 characters",
        });
    }
    if name.chars().any(char::is_control) {
        return Err(SpeakersError::Invalid {
            field: "display_name",
            reason: "must not hold control characters",
        });
    }
    Ok(name)
}

fn enrollment(voiceprint_count: i64) -> Result<VoiceEnrollment, SpeakersError> {
    if voiceprint_count == 0 {
        return Ok(VoiceEnrollment::NotEnrolled);
    }
    let samples = u32::try_from(voiceprint_count)
        .map_err(|_out_of_range| SpeakersError::Stored("voiceprint count out of range".into()))?;
    Ok(VoiceEnrollment::Enrolled { samples })
}

/// Adds a person with no voice.
///
/// # Errors
/// [`SpeakersError::Invalid`] for a bad name, [`SpeakersError::Database`] when the write fails.
pub async fn create_person(pool: &PgPool, display_name: &str) -> Result<Person, SpeakersError> {
    let name = checked_name(display_name)?;
    let id = Uuid::now_v7();
    sqlx::query("insert into people (id, display_name) values ($1, $2)")
        .bind(id)
        .bind(name)
        .execute(pool)
        .await?;
    Ok(Person {
        id: PersonId(id),
        display_name: name.to_owned(),
        voice: VoiceEnrollment::NotEnrolled,
        meeting_count: 0,
    })
}

/// Every person, by name.
///
/// # Errors
/// [`SpeakersError::Database`] when the read fails.
pub async fn list_people(pool: &PgPool) -> Result<Vec<Person>, SpeakersError> {
    people_where(pool, None).await
}

/// What a rename changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamedPerson {
    pub person: Person,
    /// The calls with a speaker confirmed as the person. Their transcripts print the old name
    /// until their transcribe step runs again.
    pub calls_named: Vec<Uuid>,
}

/// Gives a person a new name. Stored voices and speakers stay tied to the person.
///
/// # Errors
/// [`SpeakersError::Invalid`] for a bad name, [`SpeakersError::UnknownPerson`], or
/// [`SpeakersError::Database`].
pub async fn rename_person(
    pool: &PgPool,
    person_id: PersonId,
    display_name: &str,
) -> Result<RenamedPerson, SpeakersError> {
    let name = checked_name(display_name)?;
    let renamed = sqlx::query("update people set display_name = $2 where id = $1")
        .bind(person_id.0)
        .bind(name)
        .execute(pool)
        .await?;
    if renamed.rows_affected() == 0 {
        return Err(SpeakersError::UnknownPerson {
            person_id: person_id.0,
        });
    }
    let person =
        people_where(pool, Some(person_id))
            .await?
            .pop()
            .ok_or(SpeakersError::UnknownPerson {
                person_id: person_id.0,
            })?;
    let calls_named = calls_named(pool, person_id).await?;
    Ok(RenamedPerson {
        person,
        calls_named,
    })
}

/// The calls with a speaker confirmed as the person, the calls whose transcripts print the
/// person's name.
///
/// # Errors
/// [`SpeakersError::Database`] when the read fails.
pub(crate) async fn calls_named<'connection>(
    executor: impl sqlx::PgExecutor<'connection>,
    person_id: PersonId,
) -> Result<Vec<Uuid>, SpeakersError> {
    Ok(sqlx::query_scalar(
        "select distinct call_id from speakers \
         where person_id = $1 and identity = 'confirmed' order by call_id",
    )
    .bind(person_id.0)
    .fetch_all(executor)
    .await?)
}

/// The people with id `only`, or every person when `only` is `None`, by name.
async fn people_where(pool: &PgPool, only: Option<PersonId>) -> Result<Vec<Person>, SpeakersError> {
    let rows = sqlx::query(
        "select p.id, p.display_name, count(v.id) as voiceprint_count, \
         (select count(distinct s.call_id) from speakers s where s.person_id = p.id \
          and s.identity = 'confirmed') as meeting_count \
         from people p left join voiceprints v on v.person_id = p.id \
         where $1::uuid is null or p.id = $1 \
         group by p.id, p.display_name \
         order by lower(p.display_name), p.id",
    )
    .bind(only.map(|person| person.0))
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(Person {
                id: PersonId(row.try_get("id")?),
                display_name: row.try_get("display_name")?,
                voice: enrollment(row.try_get("voiceprint_count")?)?,
                meeting_count: u32::try_from(row.try_get::<i64, _>("meeting_count")?).map_err(
                    |_out_of_range| SpeakersError::Stored("meeting count out of range".into()),
                )?,
            })
        })
        .collect()
}

/// Whether the person exists, holding a key share lock on the row to the transaction's end so
/// no delete removes it under the caller.
///
/// # Errors
/// [`SpeakersError::Database`].
pub(crate) async fn person_locked(
    transaction: &mut Transaction<'_, Postgres>,
    person_id: PersonId,
) -> Result<bool, SpeakersError> {
    let row: Option<Uuid> = sqlx::query_scalar("select id from people where id = $1 for key share")
        .bind(person_id.0)
        .fetch_optional(&mut **transaction)
        .await?;
    Ok(row.is_some())
}
