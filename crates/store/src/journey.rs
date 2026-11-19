//! Everything stored about one call, for `lifefs debug journey`: its meetings, its observations
//! counted per source, and each job with its transitions.

use jiff::Timestamp;
use lifefs_core::{InputRevision, MeetingId, SourceKind};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::jobs::{JobSummary, JobTransition, select_jobs, summary};
use crate::{Error, Result, Store, clock};

/// What to trace: a meeting or a call, by uuid, or a call by its stream key (the log stem).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JourneySubject {
    Meeting(MeetingId),
    Call(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetingRecord {
    pub id: MeetingId,
    pub source_kind: SourceKind,
    pub stream_key: String,
    pub title: Option<String>,
    pub started_at: Timestamp,
    pub input_revision: InputRevision,
}

/// The observations one source holds for the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceObservations {
    pub source_kind: SourceKind,
    pub count: u64,
    pub first_observed_at: Timestamp,
    pub last_observed_at: Timestamp,
    pub first_received_at: Timestamp,
    pub last_received_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobJourney {
    pub job: JobSummary,
    pub transitions: Vec<JobTransition>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Journey {
    pub stream_key: String,
    pub meetings: Vec<MeetingRecord>,
    pub observations: Vec<SourceObservations>,
    pub jobs: Vec<JobJourney>,
}

struct MeetingRow {
    id: Uuid,
    source_kind: String,
    stream_key: String,
    title: Option<String>,
    started_at: OffsetDateTime,
    input_revision: i64,
}

impl Store {
    /// # Errors
    /// Returns [`Error::MeetingNotFound`] or a stored-value error.
    pub async fn meeting(&self, id: MeetingId) -> Result<MeetingRecord> {
        let row = sqlx::query_as!(
            MeetingRow,
            "SELECT id, source_kind, stream_key, title, started_at, input_revision
             FROM meetings WHERE id = $1",
            id.as_uuid(),
        )
        .fetch_optional(&self.pool)
        .await?
        .ok_or(Error::MeetingNotFound(id))?;
        meeting_record(row)
    }

    /// # Errors
    /// Returns [`Error::MeetingNotFound`] for an unknown meeting, or a stored-value error.
    pub async fn journey(&self, subject: &JourneySubject) -> Result<Journey> {
        let stream_key = match subject {
            JourneySubject::Meeting(id) => match self.meeting(*id).await {
                Ok(meeting) => meeting.stream_key,
                // A call id is a uuid too, and a meeting's `stream_key` holds it.
                Err(Error::MeetingNotFound(_)) => {
                    let call = lifefs_core::CallId::from_uuid(id.as_uuid());
                    match self.call_transitions(call).await {
                        Ok(_) => {}
                        Err(Error::CallNotFound(_)) => return Err(Error::MeetingNotFound(*id)),
                        Err(other) => return Err(other),
                    }
                    id.as_uuid().to_string()
                }
                Err(other) => return Err(other),
            },
            JourneySubject::Call(stream_key) => stream_key.clone(),
        };
        let meetings = sqlx::query_as!(
            MeetingRow,
            "SELECT id, source_kind, stream_key, title, started_at, input_revision
             FROM meetings WHERE stream_key = $1 ORDER BY started_at, id",
            stream_key,
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(meeting_record)
        .collect::<Result<Vec<_>>>()?;
        let observations = self.stream_observations(&stream_key).await?;
        let mut jobs = Vec::new();
        for meeting in &meetings {
            for job in self.meeting_jobs(meeting.id).await? {
                let transitions = self.job_history(job.job).await?;
                jobs.push(JobJourney { job, transitions });
            }
        }
        Ok(Journey {
            stream_key,
            meetings,
            observations,
            jobs,
        })
    }

    async fn stream_observations(&self, stream_key: &str) -> Result<Vec<SourceObservations>> {
        let rows = sqlx::query!(
            r#"SELECT source_kind, count(*) AS "count!",
                      min(observed_at) AS "first_observed_at!", max(observed_at) AS "last_observed_at!",
                      min(received_at) AS "first_received_at!", max(received_at) AS "last_received_at!"
               FROM observations
               WHERE stream_key = $1
                  OR (source_kind, stream_key) IN
                     (SELECT source_kind, stream_key FROM call_sessions WHERE call_id = $2)
               GROUP BY source_kind ORDER BY source_kind"#,
            stream_key,
            // A call id also names the capture sessions linked to it, whose observations
            // carry the session id as their stream key.
            stream_key.parse::<uuid::Uuid>().ok(),
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(SourceObservations {
                    source_kind: row.source_kind.parse()?,
                    count: u64::try_from(row.count)
                        .map_err(|_| Error::Corrupt { field: "count" })?,
                    first_observed_at: clock::from_db(row.first_observed_at, "observed_at")?,
                    last_observed_at: clock::from_db(row.last_observed_at, "observed_at")?,
                    first_received_at: clock::from_db(row.first_received_at, "received_at")?,
                    last_received_at: clock::from_db(row.last_received_at, "received_at")?,
                })
            })
            .collect()
    }

    async fn meeting_jobs(&self, meeting: MeetingId) -> Result<Vec<JobSummary>> {
        let rows = select_jobs!("WHERE meeting_id = $1 ORDER BY id", meeting.as_uuid())
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(summary).collect()
    }
}

fn meeting_record(row: MeetingRow) -> Result<MeetingRecord> {
    Ok(MeetingRecord {
        id: MeetingId::from_uuid(row.id),
        source_kind: row.source_kind.parse()?,
        stream_key: row.stream_key,
        title: row.title,
        started_at: clock::from_db(row.started_at, "started_at")?,
        input_revision: InputRevision::from_i64(row.input_revision),
    })
}
