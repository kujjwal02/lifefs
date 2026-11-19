//! Cancel and hold in the meeting pipeline (round 5, M2 and M3), with the kit as the worker:
//! (a) a Cancel while transcribe runs, then the step finishes; (b) a Cancel while extract waits
//! to retry and the partial render is queued, then `lifefs retry` of the hold head.
//! Renaming the `extractions` table for one extract run makes the "LLM down" fault.

use lifefs_core::{ClosedSet as _, JobId, JobKind, MeetingId};

use crate::drivers::submit_call::{Bodies, MAX_CAPTIONS, submit_call};
use crate::drivers::worker_step::{CancelTiming, Llm, StepEnd, cancel, step};
use crate::evidence::jobs_of;
use crate::live::Live;
use crate::narrate::say;

/// # Errors
/// A driver or query failed.
pub async fn run(live: &Live, llm: Llm) -> anyhow::Result<()> {
    std::fs::create_dir_all(live.notes_dir())?;
    cancel_while_transcribing(live, llm).await?;
    cancel_while_waiting(live, llm).await
}

async fn cancel_while_transcribing(live: &Live, llm: Llm) -> anyhow::Result<()> {
    say("(a) cancel a running transcribe, then its step finishes");
    let meeting = submit_call(live.store(), MAX_CAPTIONS, Bodies::Readable).await?;
    let end = run_step(
        live,
        meeting,
        JobKind::Transcribe,
        CancelTiming::WhileStepRuns,
        llm,
    )
    .await?;
    live.check(
        "a: the store refused the cancelled step's success",
        end == StepEnd::SucceedRefused,
    );
    let jobs = report(live, "a", meeting).await?;
    live.check(
        "a: only the transcribe job, cancelled",
        jobs.len() == 1
            && jobs
                .first()
                .is_some_and(|job| job.ends_with("transcribe cancelled 1")),
    );
    live.check("a: one hold row", hold_count(live, meeting).await? == "1");
    Ok(())
}

async fn cancel_while_waiting(live: &Live, llm: Llm) -> anyhow::Result<()> {
    say("(b) cancel while extract waits to retry and the partial render is queued");
    let meeting = submit_call(live.store(), MAX_CAPTIONS, Bodies::Readable).await?;
    run_step(live, meeting, JobKind::Transcribe, CancelTiming::Never, llm).await?;
    run_step(
        live,
        meeting,
        JobKind::MatchCalendar,
        CancelTiming::Never,
        llm,
    )
    .await?;
    live.rows("ALTER TABLE extractions RENAME TO extractions_down", &[])
        .await?;
    let extract_end = run_step(live, meeting, JobKind::Extract, CancelTiming::Never, llm).await;
    live.rows("ALTER TABLE extractions_down RENAME TO extractions", &[])
        .await?;
    live.check(
        "b1: extract failed while its table was gone",
        extract_end? == StepEnd::Failed,
    );
    let jobs = report(live, "b1", meeting).await?;
    live.check(
        "b1: extract waiting_retry, render_note queued",
        has(&jobs, "extract waiting_retry") && has(&jobs, "render_note queued"),
    );
    live.check("b1: no hold row", hold_count(live, meeting).await? == "0");
    cancel_and_retry(live, meeting).await?;
    finish_note(live, meeting, llm).await
}

/// b2 and b3: the Cancel holds both jobs with `render_note` as the head, and `lifefs retry` of
/// the head queues both again.
async fn cancel_and_retry(live: &Live, meeting: MeetingId) -> anyhow::Result<()> {
    let extract = job_of(live, meeting, JobKind::Extract).await?;
    cancel(live.store(), extract).await?;
    let jobs = report(live, "b2", meeting).await?;
    let head = live
        .rows(
            "SELECT job_id::text FROM meeting_holds WHERE meeting_id = $1::uuid",
            &[&meeting.to_string()],
        )
        .await?;
    let render = job_of(live, meeting, JobKind::RenderNote)
        .await?
        .as_i64()
        .to_string();
    say(format!(
        "b2: hold head (tray Retry target) {}",
        head.join(" ")
    ));
    live.check(
        "b2: both cancelled, the head is render_note",
        has(&jobs, "extract cancelled")
            && has(&jobs, "render_note cancelled")
            && head == [render.clone()],
    );

    let retry = live.cli(&["retry", &render]).await?;
    say(format!(
        "b3: lifefs retry {render} -> exit {:?}: {}",
        retry.exit_code,
        retry.stdout.trim().replace('\n', " / ")
    ));
    let jobs = report(live, "b3", meeting).await?;
    live.check(
        "b3: retry exits 0, both queued, no hold row",
        retry.exit_code == Some(0)
            && has(&jobs, "extract queued")
            && has(&jobs, "render_note queued")
            && hold_count(live, meeting).await? == "0",
    );
    Ok(())
}

/// b4: extract and render run again, and the note is written.
async fn finish_note(live: &Live, meeting: MeetingId, llm: Llm) -> anyhow::Result<()> {
    run_step(live, meeting, JobKind::Extract, CancelTiming::Never, llm).await?;
    run_step(live, meeting, JobKind::RenderNote, CancelTiming::Never, llm).await?;
    let jobs = report(live, "b4", meeting).await?;
    let note_state = live
        .rows(
            "SELECT note_state::text FROM meeting_note_states WHERE meeting_id = $1::uuid",
            &[&meeting.to_string()],
        )
        .await?;
    let note_files = std::fs::read_dir(live.notes_dir())?.count();
    say(format!(
        "b4: note state {}; note files {note_files}",
        note_state.join(" ")
    ));
    match llm {
        Llm::ClaudeCode => live.check(
            "b4: all four succeeded, one note file",
            jobs.iter().all(|job| job.contains(" succeeded ")) && note_files == 1,
        ),
        Llm::Unset => say(
            "b4: no model set, so extract fails as unconfigured; pass --llm claude-code for the note",
        ),
    }
    Ok(())
}

async fn run_step(
    live: &Live,
    meeting: MeetingId,
    kind: JobKind,
    timing: CancelTiming,
    llm: Llm,
) -> anyhow::Result<StepEnd> {
    step(live.store(), meeting, kind, timing, llm, live.notes_dir()).await
}

/// Prints and returns the meeting's jobs, `id kind state revision` each.
async fn report(live: &Live, label: &str, meeting: MeetingId) -> anyhow::Result<Vec<String>> {
    let jobs = jobs_of(live, &meeting.to_string()).await?;
    say(format!("{label}: jobs {}", jobs.join(" | ")));
    Ok(jobs)
}

fn has(jobs: &[String], kind_and_state: &str) -> bool {
    jobs.iter()
        .any(|job| job.contains(&format!(" {kind_and_state} ")))
}

async fn hold_count(live: &Live, meeting: MeetingId) -> anyhow::Result<String> {
    let count = live
        .rows(
            "SELECT count(*)::text FROM meeting_holds WHERE meeting_id = $1::uuid",
            &[&meeting.to_string()],
        )
        .await?;
    Ok(count.join(""))
}

async fn job_of(live: &Live, meeting: MeetingId, kind: JobKind) -> anyhow::Result<JobId> {
    let ids = live
        .rows(
            "SELECT id::text FROM jobs WHERE meeting_id = $1::uuid AND kind = $2",
            &[&meeting.to_string(), kind.as_str()],
        )
        .await?;
    let id = ids
        .first()
        .ok_or_else(|| anyhow::anyhow!("meeting {meeting} has no {} job", kind.as_str()))?;
    Ok(JobId::from_i64(id.parse()?))
}
