//! The lifefs engine: `lifefs-core::legacy::job_from_legacy` of each mc row, and the jobs the
//! lifefs store holds after `lifefs import mc`. lifefs has no Meet or huddle parser until
//! phase 2 (decision 30) and no `TranscripTonic` parser at all (decision 41).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::str::FromStr as _;

use lifefs_core::legacy::{LEGACY_MEETING_COLUMNS, LegacyMeetingRow, job_from_legacy};
use lifefs_core::{InputRevision, Job, JobKind, JobProgress, MeetingId, SourceKind};
use lifefs_store::{JourneySubject, Store};
use rusqlite::{Connection, OpenFlags, Row};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::clone::{InputKind, McClone};
use crate::engine::{EngineOutput, LifefsEngine};
use crate::legacy::LegacyJobRow;

#[derive(Debug, thiserror::Error)]
pub enum LifefsError {
    #[error("cannot read mc job store {path} with LEGACY_MEETING_COLUMNS: {source}")]
    Sqlite {
        path: PathBuf,
        source: rusqlite::Error,
    },
    #[error("cannot start the async runtime for the store: {0}")]
    Runtime(#[source] std::io::Error),
    #[error("cannot open the lifefs store: {0}")]
    Store(#[from] lifefs_store::Error),
    #[error("cannot read legacy_mc_meetings from the lifefs store: {0}")]
    Database(#[from] sqlx::Error),
}

pub struct Lifefs {
    legacy_rows: BTreeMap<i64, LegacyMeetingRow>,
    /// Only the job-state stage reads the store, so the parse stage runs without a database.
    store: Option<ImportedStore>,
}

struct ImportedStore {
    runtime: tokio::runtime::Runtime,
    store: Store,
    meeting_by_mc_id: BTreeMap<i64, MeetingId>,
}

impl Lifefs {
    /// Reads every mc row with [`LEGACY_MEETING_COLUMNS`], and the store's mc id map when a
    /// database URL is given.
    ///
    /// # Errors
    /// Returns [`LifefsError`] when the job store or the lifefs store cannot be read.
    pub fn open(clone: &McClone, database_url: Option<&str>) -> Result<Self, LifefsError> {
        let legacy_rows = read_legacy_rows(&clone.job_store_path())?;
        let store = database_url.map(ImportedStore::open).transpose()?;
        Ok(Self { legacy_rows, store })
    }
}

impl ImportedStore {
    fn open(database_url: &str) -> Result<Self, LifefsError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(LifefsError::Runtime)?;
        let (store, meeting_by_mc_id) = runtime.block_on(async {
            let store = Store::connect(database_url).await?;
            let meeting_by_mc_id = read_meeting_by_mc_id(database_url).await?;
            Ok::<_, LifefsError>((store, meeting_by_mc_id))
        })?;
        Ok(Self {
            runtime,
            store,
            meeting_by_mc_id,
        })
    }

    /// The meeting's own jobs. A journey covers every meeting on the stream, so it is filtered.
    fn jobs(&self, meeting: MeetingId) -> EngineOutput {
        let journey = match self
            .runtime
            .block_on(self.store.journey(&JourneySubject::Meeting(meeting)))
        {
            Ok(journey) => journey,
            Err(error) => return EngineOutput::Refused(format!("store read failed: {error}")),
        };
        let Some(record) = journey.meetings.iter().find(|record| record.id == meeting) else {
            return EngineOutput::Absent;
        };
        let jobs = journey
            .jobs
            .iter()
            .filter(|journey_job| journey_job.job.meeting == meeting)
            .map(|journey_job| (journey_job.job.kind, &journey_job.job.progress));
        EngineOutput::Produced(jobs_json(record.source_kind, record.input_revision, jobs))
    }
}

/// `legacy_mc_meetings` maps mc ids to lifefs meetings, and the store has no public lookup for
/// it yet. The handoff requests `Store::legacy_meeting`; until then this one query reads it on a
/// read-only connection.
async fn read_meeting_by_mc_id(
    database_url: &str,
) -> Result<BTreeMap<i64, MeetingId>, LifefsError> {
    let options = PgConnectOptions::from_str(database_url)?
        .options([("default_transaction_read_only", "on")]);
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let rows: Vec<(i64, uuid::Uuid)> =
        sqlx::query_as("SELECT legacy_mc_id, meeting_id FROM legacy_mc_meetings")
            .fetch_all(&pool)
            .await?;
    pool.close().await;
    Ok(rows
        .into_iter()
        .map(|(mc_id, meeting)| (mc_id, MeetingId::from_uuid(meeting)))
        .collect())
}

impl LifefsEngine for Lifefs {
    fn parse(&self, kind: InputKind, _input: &[u8]) -> EngineOutput {
        match kind {
            InputKind::BrowserCallLog | InputKind::SlackHuddleLog => EngineOutput::NotBuilt,
        }
    }

    fn has_imported(&self, mc_meeting_id: i64) -> bool {
        self.store
            .as_ref()
            .is_some_and(|store| store.meeting_by_mc_id.contains_key(&mc_meeting_id))
    }

    fn jobs_from_legacy(&self, row: &LegacyJobRow) -> EngineOutput {
        let Some(legacy_row) = self.legacy_rows.get(&row.meeting_id) else {
            return EngineOutput::Refused("row not read with LEGACY_MEETING_COLUMNS".to_owned());
        };
        match job_from_legacy(legacy_row) {
            Ok(mapped) => EngineOutput::Produced(jobs_json(
                mapped.source_kind,
                mapped.input_revision,
                mapped.jobs.iter().map(|job| (job.kind, &job.progress)),
            )),
            Err(error) => EngineOutput::Refused(error.to_string()),
        }
    }

    fn imported_jobs(&self, mc_meeting_id: i64) -> EngineOutput {
        let Some(store) = &self.store else {
            return EngineOutput::Absent;
        };
        match store.meeting_by_mc_id.get(&mc_meeting_id) {
            Some(meeting) => store.jobs(*meeting),
            None => EngineOutput::Absent,
        }
    }
}

/// One shape for both sides: the meeting's source and revision, and each job keyed by kind.
fn jobs_json<'a>(
    source_kind: SourceKind,
    input_revision: InputRevision,
    jobs: impl Iterator<Item = (JobKind, &'a JobProgress)>,
) -> Value {
    let jobs: serde_json::Map<String, Value> = jobs
        .map(|(kind, progress)| (kind.to_string(), progress_json(progress)))
        .collect();
    json!({
        "source_kind": source_kind.to_string(),
        "input_revision": input_revision.as_i64(),
        "jobs": jobs,
    })
}

fn progress_json(progress: &JobProgress) -> Value {
    let detail = match &progress.state {
        Job::Queued | Job::Succeeded | Job::Cancelled => json!({}),
        Job::Leased { expires_at, .. } => json!({ "expires_at": expires_at.to_string() }),
        Job::WaitingRetry { wait, due_at } => {
            json!({ "wait": wait.to_string(), "due_at": due_at.to_string() })
        }
        Job::Failed {
            kind,
            pipeline_version,
        } => json!({
            "failure_kind": kind.to_string(),
            "pipeline_version": pipeline_version.to_string(),
        }),
    };
    let counts = progress.retry_counts;
    json!({
        "state": progress.state.kind().to_string(),
        "detail": detail,
        "input_revision": progress.input_revision.as_i64(),
        "retry_counts": {
            "transient": counts.transient,
            "network": counts.network,
            "resource_held": counts.resource_held,
            "out_of_run_time": counts.out_of_run_time,
            "lease_expiries": counts.lease_expiries,
        },
    })
}

/// Every `meetings` row as the importer reads it. Opens SQLite read-only.
fn read_legacy_rows(job_store: &Path) -> Result<BTreeMap<i64, LegacyMeetingRow>, LifefsError> {
    let sqlite_error = |source| LifefsError::Sqlite {
        path: job_store.to_path_buf(),
        source,
    };
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(job_store, flags).map_err(sqlite_error)?;
    let mut statement = connection
        .prepare(&format!(
            "SELECT {LEGACY_MEETING_COLUMNS} FROM meetings ORDER BY id"
        ))
        .map_err(sqlite_error)?;
    let rows = statement
        .query_map([], legacy_row)
        .map_err(sqlite_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sqlite_error)?;
    Ok(rows.into_iter().map(|row| (row.id, row)).collect())
}

/// Field order follows [`LEGACY_MEETING_COLUMNS`].
fn legacy_row(row: &Row<'_>) -> rusqlite::Result<LegacyMeetingRow> {
    Ok(LegacyMeetingRow {
        id: row.get(0)?,
        input_kind: row.get(1)?,
        input_revision: row.get(2)?,
        finished_step: row.get(3)?,
        failure: row.get(4)?,
        failure_kind: row.get(5)?,
        extraction_error: row.get(6)?,
        extraction_attempts: row.get(7)?,
        next_extraction_at_ms: row.get(8)?,
        has_extraction_json: row.get(9)?,
        updated_at: row.get(10)?,
    })
}
