//! The people the owner knows. A person exists before any voice is stored for them.

use sqlx::{PgPool, Row};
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
    Enrolled { samples: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub id: PersonId,
    pub display_name: String,
    pub voice: VoiceEnrollment,
    /// Calls in which a speaker is confirmed or auto-labelled as this person.
    pub meeting_count: u32,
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
    let rows = sqlx::query(
        "select p.id, p.display_name, count(v.id) as voiceprint_count, \
         (select count(distinct s.call_id) from speakers s where s.person_id = p.id \
          and s.identity in ('confirmed', 'auto_labelled')) as meeting_count \
         from people p left join voiceprints v on v.person_id = p.id \
         group by p.id, p.display_name \
         order by lower(p.display_name), p.id",
    )
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(Person {
                id: PersonId(row.try_get("id")?),
                display_name: row.try_get("display_name")?,
                voice: enrollment(row.try_get("voiceprint_count")?)?,
                meeting_count: u32::try_from(row.try_get::<i64, _>("meeting_count")?)
                    .map_err(|_out_of_range| {
                        SpeakersError::Stored("meeting count out of range".into())
                    })?,
            })
        })
        .collect()
}

/// Whether a person has this id.
///
/// # Errors
/// [`SpeakersError::Database`] when the read fails.
pub async fn person_exists(pool: &PgPool, person_id: PersonId) -> Result<bool, SpeakersError> {
    let row = sqlx::query("select exists (select 1 from people where id = $1) as known")
        .bind(person_id.0)
        .fetch_one(pool)
        .await?;
    Ok(row.try_get("known")?)
}
