//! Imported jobs: rows written in the state meeting-capture left them in, with no transitions.

use lifefs_core::{
    ClosedSet, FailureCause, FailureKind, JobKind, JobProgress, MeetingId, WaitKind,
};
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{StoredCounts, state_columns};
use crate::{Result, clock};

/// One imported job: its meeting, step and the state mc left it in.
pub(crate) struct ImportedJobRow<'a> {
    pub meeting: MeetingId,
    pub kind: JobKind,
    pub progress: &'a JobProgress,
}

/// Inserts imported jobs with their states in one statement, with no transition rows: the
/// states were reached in meeting-capture. An existing (meeting, step) job is left as it is.
pub(crate) async fn insert_imported(
    connection: &mut PgConnection,
    jobs: &[ImportedJobRow<'_>],
) -> Result<()> {
    let now = clock::now(&mut *connection).await?;
    let at = clock::to_db(now, "now")?;
    let mut columns = ImportedColumns::default();
    for job in jobs {
        let state = state_columns(&job.progress.state, at, now, None)?;
        let counts = StoredCounts::new(job.progress.retry_counts)?;
        columns.meetings.push(job.meeting.as_uuid());
        columns.kinds.push(job.kind.as_str());
        columns.states.push(job.progress.state.kind().as_str());
        columns.revisions.push(job.progress.input_revision.as_i64());
        columns.lease_tokens.push(state.lease_token);
        columns.leased_at.push(state.leased_at);
        columns.lease_expires_at.push(state.lease_expires_at);
        columns
            .wait_kinds
            .push(state.wait_kind.map(WaitKind::as_str));
        columns.run_after.push(state.run_after);
        columns
            .failure_kinds
            .push(state.failure_kind.map(FailureKind::as_str));
        // meeting-capture kept no cause: an imported failure is a fault.
        columns
            .failure_causes
            .push(state.failure_kind.map(|_| FailureCause::Fault.as_str()));
        columns
            .failure_versions
            .push(state.failure_pipeline_version);
        columns.counts.push(counts);
    }
    write_imported_rows(connection, &columns, at).await
}

#[derive(Default)]
struct ImportedColumns {
    meetings: Vec<Uuid>,
    kinds: Vec<&'static str>,
    states: Vec<&'static str>,
    revisions: Vec<i64>,
    lease_tokens: Vec<Option<Uuid>>,
    leased_at: Vec<Option<OffsetDateTime>>,
    lease_expires_at: Vec<Option<OffsetDateTime>>,
    wait_kinds: Vec<Option<&'static str>>,
    run_after: Vec<OffsetDateTime>,
    failure_kinds: Vec<Option<&'static str>>,
    failure_versions: Vec<Option<String>>,
    failure_causes: Vec<Option<&'static str>>,
    counts: Vec<StoredCounts>,
}

async fn write_imported_rows(
    connection: &mut PgConnection,
    columns: &ImportedColumns,
    at: OffsetDateTime,
) -> Result<()> {
    let count =
        |pick: fn(&StoredCounts) -> i32| columns.counts.iter().map(pick).collect::<Vec<_>>();
    sqlx::query!(
        "INSERT INTO jobs (meeting_id, kind, state, input_revision, lease_token, leased_at,
                           lease_expires_at, wait_kind, run_after, failure_kind,
                           failure_pipeline_version, transient_tries, network_tries,
                           resource_held_tries, out_of_run_time_tries, lease_expiries, failure_cause,
                           updated_at)
         SELECT *, $18::timestamptz FROM UNNEST($1::uuid[], $2::text[], $3::text[], $4::bigint[],
                                $5::uuid[], $6::timestamptz[], $7::timestamptz[], $8::text[],
                                $9::timestamptz[], $10::text[], $11::text[], $12::int[],
                                $13::int[], $14::int[], $15::int[], $16::int[], $17::text[])
         ON CONFLICT (meeting_id, kind) DO NOTHING",
        &columns.meetings,
        &columns.kinds as &[&str],
        &columns.states as &[&str],
        &columns.revisions,
        &columns.lease_tokens as &[Option<Uuid>],
        &columns.leased_at as &[Option<OffsetDateTime>],
        &columns.lease_expires_at as &[Option<OffsetDateTime>],
        &columns.wait_kinds as &[Option<&str>],
        &columns.run_after,
        &columns.failure_kinds as &[Option<&str>],
        &columns.failure_versions as &[Option<String>],
        &count(|counts| counts.transient),
        &count(|counts| counts.network),
        &count(|counts| counts.resource_held),
        &count(|counts| counts.out_of_run_time),
        &count(|counts| counts.lease_expiries),
        &columns.failure_causes as &[Option<&str>],
        at,
    )
    .execute(connection)
    .await?;
    Ok(())
}
