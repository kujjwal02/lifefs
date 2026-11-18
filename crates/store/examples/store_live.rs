//! Live check of the store on a dev database. Usage: `store_live <mode>` with `DATABASE_URL` set,
//! where mode is `migrate`, `observe`, `lease-expiry`, `revise` or `search <text>`. Writes synthetic rows
//! only. `lease-expiry` cancels every unfinished job first, so run it on a dev database only.

use std::io::Write as _;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{
    InputRevision, JobKind, JobProgress, JobState, LEASE_DURATION, PipelineVersion, SourceKind,
};
use lifefs_store::{
    ControlEvent, Error, JobFilter, NewMeeting, NewObservation, SearchQuery, Store,
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let database_url = std::env::var("DATABASE_URL")?;
    let store = Store::connect(&database_url).await?;
    let mut arguments = std::env::args().skip(1);
    let mode = arguments.next().unwrap_or_default();
    match mode.as_str() {
        "migrate" => {
            store.migrate().await?;
            say("migrations applied")
        }
        "observe" => observe(&store).await,
        "lease-expiry" => lease_expiry(&store).await,
        "revise" => revise(&store).await,
        "search" => search(&store, &arguments.collect::<Vec<_>>().join(" ")).await,
        other => anyhow::bail!(
            "mode {other:?}; valid options: migrate, observe, lease-expiry, revise, search <text>"
        ),
    }
}

fn say(line: &str) -> anyhow::Result<()> {
    writeln!(std::io::stdout().lock(), "{line}")?;
    Ok(())
}

async fn observe(store: &Store) -> anyhow::Result<()> {
    let stream_key = format!("live-{}", Timestamp::now().as_millisecond());
    let mut observation = NewObservation {
        source_kind: SourceKind::Meet,
        external_id: format!("{stream_key}:1"),
        stream_key: stream_key.clone(),
        observed_at: Timestamp::now(),
        raw: br#"{"event":{"type":"caption","text":"quarterly lifefs roadmap review"}}"#.to_vec(),
    };
    say(&format!(
        "first:   {:?}",
        store.put_observation(&observation).await?
    ))?;
    say(&format!(
        "second:  {:?}",
        store.put_observation(&observation).await?
    ))?;
    observation.raw = br#"{"event":{"type":"caption","text":"changed bytes"}}"#.to_vec();
    say(&format!(
        "changed: {:?}",
        store.put_observation(&observation).await?
    ))?;
    let journey = store
        .journey(&lifefs_store::JourneySubject::Call(stream_key))
        .await?;
    say(&format!("journey: {:?}", journey.observations))
}

/// Cancels unfinished jobs and adds one queued job, so the next lease takes it.
async fn queue_one_job(store: &Store, version: &PipelineVersion) -> anyhow::Result<()> {
    for state in [JobState::Queued, JobState::Leased, JobState::WaitingRetry] {
        let filter = JobFilter {
            state: Some(state),
            kind: None,
            limit: 1000,
        };
        for job in store.list_jobs(filter).await? {
            store.send(job.job, ControlEvent::Cancel).await?;
        }
    }
    let meeting = store
        .add_meeting(&NewMeeting {
            source_kind: SourceKind::Meet,
            stream_key: format!("live-{}", Timestamp::now().as_millisecond()),
            title: Some("Lease expiry live check".to_owned()),
            started_at: Timestamp::now(),
            input_revision: InputRevision::FIRST,
            pipeline_version: version.clone(),
        })
        .await?;
    let lifefs_store::Recorded::Inserted(meeting) = meeting else {
        anyhow::bail!("the meeting existed already");
    };
    let job = store
        .add_job(
            meeting,
            JobKind::Transcribe,
            &JobProgress::queued(InputRevision::FIRST),
        )
        .await?;
    say(&format!("job: {job:?}"))?;
    Ok(())
}

async fn lease_expiry(store: &Store) -> anyhow::Result<()> {
    let version = PipelineVersion::parse("live-check")?;
    queue_one_job(store, &version).await?;
    let Some(mut stale) = store.lease_next(&[JobKind::Transcribe], &version).await? else {
        anyhow::bail!("no job to lease");
    };
    say(&format!(
        "lease A: attempt {} token {:?} expires {}",
        stale.attempt, stale.token, stale.expires_at
    ))?;
    say(&format!(
        "lease with no kinds: {:?}",
        store.lease_next(&[], &version).await?
    ))?;
    store.renew(&mut stale).await?;
    say(&format!("lease A renewed: expires {}", stale.expires_at))?;
    say(&format!(
        "second lease while A holds: {:?}",
        store.lease_next(&[JobKind::Transcribe], &version).await?
    ))?;
    let wait = LEASE_DURATION + Duration::from_secs(5);
    say(&format!(
        "waiting {} s for lease A to expire",
        wait.as_secs()
    ))?;
    tokio::time::sleep(wait).await;
    let Some(fresh) = store.lease_next(&[JobKind::Transcribe], &version).await? else {
        anyhow::bail!("the expired job was not leased again");
    };
    say(&format!(
        "lease B: attempt {} token {:?} same job: {}",
        fresh.attempt,
        fresh.token,
        fresh.job == stale.job
    ))?;
    match store.succeed(&stale).await {
        Err(Error::LeaseLost) => say("stale succeed with A: LeaseLost")?,
        other => anyhow::bail!("stale succeed with A gave {other:?}"),
    }
    match store.renew(&mut stale).await {
        Err(Error::LeaseLost) => say("stale renew with A: LeaseLost")?,
        other => anyhow::bail!("stale renew with A gave {other:?}"),
    }
    store.succeed(&fresh).await?;
    say(&format!(
        "final: {:?}",
        store.job(fresh.job).await?.progress.state
    ))?;
    for transition in store.job_history(fresh.job).await? {
        say(&format!(
            "transition {} {} -> {} ({})",
            transition.at, transition.from, transition.to, transition.cause
        ))?;
    }
    Ok(())
}

/// A meeting with one cancelled and one queued job gets a newer input: the queued job moves to
/// the new revision and the cancelled one stays cancelled.
async fn revise(store: &Store) -> anyhow::Result<()> {
    let meeting = store
        .add_meeting(&NewMeeting {
            source_kind: SourceKind::Meet,
            stream_key: format!("live-{}", Timestamp::now().as_millisecond()),
            title: Some("Revise input live check".to_owned()),
            started_at: Timestamp::now(),
            input_revision: InputRevision::FIRST,
            pipeline_version: PipelineVersion::parse("live-check")?,
        })
        .await?;
    let lifefs_store::Recorded::Inserted(meeting) = meeting else {
        anyhow::bail!("the meeting existed already");
    };
    let queued = JobProgress::queued(InputRevision::FIRST);
    let mut jobs = Vec::new();
    for kind in [JobKind::Transcribe, JobKind::MatchCalendar] {
        let lifefs_store::Recorded::Inserted(job) = store.add_job(meeting, kind, &queued).await?
        else {
            anyhow::bail!("the job existed already");
        };
        jobs.push(job);
    }
    if let Some(first) = jobs.first() {
        store.send(*first, ControlEvent::Cancel).await?;
    }
    let revised = store
        .revise_input(meeting, InputRevision::FIRST.next())
        .await?;
    say(&format!("revise_input moved {revised} job(s)"))?;
    for job in jobs {
        let summary = store.job(job).await?;
        say(&format!(
            "job {job:?}: {:?} at revision {}",
            summary.progress.state,
            summary.progress.input_revision.as_i64()
        ))?;
    }
    Ok(())
}

async fn search(store: &Store, text: &str) -> anyhow::Result<()> {
    let query = SearchQuery {
        text: text.to_owned(),
        limit: Some(5),
    };
    for hit in store.search(&query).await? {
        say(&format!(
            "rank {:.3} {:?} snippet {:?} highlights {:?}",
            hit.rank, hit.target, hit.snippet, hit.highlights
        ))?;
    }
    Ok(())
}
