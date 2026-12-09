//! Seeds a database through the store API for the CLI's live steps: one call with three
//! observations, its meeting, and one job in each of four states. Synthetic rows only.

use jiff::Timestamp;
use lifefs_core::{
    FailureCause, FailureKind, InputRevision, Job, JobKind, JobProgress, MeetingId,
    PipelineVersion, SourceKind, StepFailure,
};
use lifefs_store::{NewMeeting, NewObservation, Recorded, Store};

use crate::narrate::say;

/// # Errors
/// A store write failed, or the rows existed already.
pub async fn seed_cli(store: &Store) -> anyhow::Result<()> {
    let version = PipelineVersion::parse("cli-seed")?;
    let stream_key = format!("cli-seed-{}", Timestamp::now().as_millisecond());
    let lines = [
        r#"{"type":"caption","speaker":"Asha","text":"the quarterly roadmap needs a search page"}"#,
        r#"{"type":"caption","speaker":"Ravi","text":"retry the failed extraction after lunch"}"#,
        r#"{"type":"chat","speaker":"Asha","text":"roadmap link in the doc"}"#,
    ];
    for (number, line) in (1_u32..).zip(lines) {
        let write = store
            .put_observation(&NewObservation {
                source_kind: SourceKind::Meet,
                external_id: format!("{stream_key}:{number}"),
                stream_key: stream_key.clone(),
                observed_at: Timestamp::now(),
                raw: line.as_bytes().to_vec(),
            })
            .await?;
        say(format!("observation {number}: {write:?}"));
    }
    let Recorded::Inserted(meeting) = store
        .add_meeting(&NewMeeting {
            source_kind: SourceKind::Meet,
            stream_key: stream_key.clone(),
            title: Some("Roadmap sync".to_owned()),
            started_at: Timestamp::now(),
            input_revision: InputRevision::FIRST,
            pipeline_version: version.clone(),
        })
        .await?
    else {
        anyhow::bail!("meeting for {stream_key} existed already");
    };
    say(format!("call {stream_key}, meeting {meeting}"));
    add_jobs(store, meeting, &version).await
}

async fn add_jobs(
    store: &Store,
    meeting: MeetingId,
    version: &PipelineVersion,
) -> anyhow::Result<()> {
    // Transcribe: leased and succeeded, so it has transitions.
    let queued = JobProgress::queued(InputRevision::FIRST);
    store.add_job(meeting, JobKind::Transcribe, &queued).await?;
    let Some(lease) = store.lease_next(&[JobKind::Transcribe], version).await? else {
        anyhow::bail!("no transcribe job to lease");
    };
    store.succeed(&lease).await?;
    // Match: leased and failed as a bug, with a last error.
    store
        .add_job(meeting, JobKind::MatchCalendar, &queued)
        .await?;
    let Some(lease) = store.lease_next(&[JobKind::MatchCalendar], version).await? else {
        anyhow::bail!("no match job to lease");
    };
    let after = store
        .fail(
            &lease,
            StepFailure::NeedsCodeFix,
            FailureCause::Fault,
            "calendar id was empty",
            version,
        )
        .await?;
    say(format!("match_calendar: {after:?}"));
    // Extract: imported as failed for good (decision 26), no transitions.
    let failed = JobProgress {
        state: Job::Failed {
            kind: FailureKind::Transient,
            pipeline_version: PipelineVersion::mc_legacy(),
        },
        ..queued.clone()
    };
    store.add_job(meeting, JobKind::Extract, &failed).await?;
    // Render: queued.
    store.add_job(meeting, JobKind::RenderNote, &queued).await?;
    say("jobs: transcribe succeeded, match_calendar failed, extract failed, render_note queued");
    Ok(())
}
