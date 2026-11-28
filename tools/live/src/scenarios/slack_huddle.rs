//! A Slack huddle through the server, as the desktop's huddle reader and audio outbox send it.
//! A huddle over the minimum length opens a call titled for its channel, ends with the
//! window-closed reason, owns its audio lines, and runs the note chain to a note file. A huddle
//! under the minimum ends the same way and is judged too short, with no note.
//!
//! Every line is made up and carries its own past time. No model is set, so `extract` runs with
//! the model off and the note holds the transcript only.

mod huddle_lines;
mod stored_facts;

use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallEndReason, CallState, JobState};
use lifefs_store::{NoteProgress, NoteState, TranscriptVerdict};
use reqwest::Method;
use serde_json::{Value, json};

use crate::live::Live;
use crate::narrate::say;
use crate::server::Timers;
use crate::wait;

use self::huddle_lines::Huddle;
use self::stored_facts::{
    CHAIN_KINDS, JobFacts, MeetingFacts, calls_of, is_chain_settled, is_settled, meeting_of,
    note_path, revision_jobs,
};
use super::call_audio::put_line;

pub const TIMERS: Timers = Timers::SHORT;

/// The channel both huddles name, and so the title of their calls.
const CHANNEL: &str = "team-review";
/// A chain step starts within one worker poll of the step before it; 300 polls leave the steps
/// their own run time.
const CHAIN_LIMIT: Duration = Duration::from_millis(TIMERS.poll_interval_ms * 300);
const LENGTH_MARGIN: Duration = Duration::from_secs(30);
const SHORT_HUDDLE_GAP: Duration = Duration::from_secs(20);
/// Both huddles lie one day back, an hour apart, so neither touches the other or a live call.
const HUDDLES_BEFORE: SignedDuration = SignedDuration::from_hours(24);
const SECOND_HUDDLE_AFTER: SignedDuration = SignedDuration::from_hours(1);

/// # Errors
/// The server refused a request, a query failed, or a wait ran out. A wrong reply, state,
/// verdict or count is a failed check.
pub async fn run(live: &Live) -> anyhow::Result<()> {
    point_notes_folder(live).await?;
    // The run's server starts on default settings, so its `slack.min_huddle_seconds` is the default.
    let min_huddle_length = Duration::from_secs(u64::from(
        lifefs_settings::SlackSettings::default().min_huddle_seconds,
    ));
    let first_start = Timestamp::now() - HUDDLES_BEFORE;
    let kept = Huddle::at(first_start, min_huddle_length + LENGTH_MARGIN);
    let short = Huddle::at(
        first_start + SECOND_HUDDLE_AFTER,
        min_huddle_length.saturating_sub(SHORT_HUDDLE_GAP),
    );

    send_huddle(live, "huddle 1", &kept).await?;
    send_audio(live, &kept).await?;
    check_call(live, "huddle 1", &kept).await?;
    check_kept(live, &kept).await?;

    send_huddle(live, "huddle 2", &short).await?;
    check_call(live, "huddle 2", &short).await?;
    check_short(live, &short).await
}

/// Points the server's notes at the run's folder, as `dev-stack.sh` does for the dev server.
async fn point_notes_folder(live: &Live) -> anyhow::Result<()> {
    let notes_dir = live.notes_dir();
    std::fs::create_dir_all(&notes_dir)?;
    let wanted = notes_dir.to_string_lossy().into_owned();
    let current = live
        .api(Method::GET, "/settings/notes", None)
        .await?
        .json()?;
    let is_set = current.get("folder").and_then(Value::as_str) == Some(wanted.as_str());
    if !is_set {
        let body = json!({"folder": wanted});
        let reply = live
            .api(Method::PUT, "/settings/notes", Some(&body))
            .await?;
        live.check(
            &format!(
                "slack-huddle: PUT /settings/notes answered {}",
                reply.status
            ),
            reply.status == 200,
        );
    }
    say(format!(
        "slack-huddle: notes folder was already the run's: {is_set}"
    ));
    Ok(())
}

/// Sends every line of `huddle` with seq 1 up, and checks each was stored new.
async fn send_huddle(live: &Live, label: &str, huddle: &Huddle) -> anyhow::Result<()> {
    let lines = huddle.lines();
    let mut inserted_count = 0;
    for (seq, line) in (1..).zip(&lines) {
        let reply = huddle.put_line(live, seq, line).await?;
        if reply == "201 inserted" {
            inserted_count += 1;
        } else {
            say(format!(
                "slack-huddle: {label}: line {seq} answered {reply}"
            ));
        }
    }
    say(format!(
        "slack-huddle: {label} {}: {inserted_count} of {} huddle lines answered 201 inserted",
        huddle.id,
        lines.len()
    ));
    live.check(
        &format!("slack-huddle: {label}: every huddle line PUT answered 201 inserted"),
        inserted_count == lines.len(),
    );
    Ok(())
}

/// Sends the audio lines of `huddle` after its end, as the desktop does once speech-to-text ran.
async fn send_audio(live: &Live, huddle: &Huddle) -> anyhow::Result<()> {
    let lines = huddle.audio_lines()?;
    let mut inserted_count = 0;
    for (number, line) in (1..).zip(&lines) {
        let reply = put_line(live, line).await?;
        if reply == "201 inserted" {
            inserted_count += 1;
        } else {
            say(format!(
                "slack-huddle: audio line {number} answered {reply}"
            ));
        }
    }
    say(format!(
        "slack-huddle: huddle 1: {inserted_count} of {} audio lines answered 201 inserted",
        lines.len()
    ));
    live.check(
        "slack-huddle: huddle 1: every audio line PUT answered 201 inserted",
        inserted_count == lines.len(),
    );
    Ok(())
}

/// The huddle opened one call titled for its channel, and the call ended as a closed window.
async fn check_call(live: &Live, label: &str, huddle: &Huddle) -> anyhow::Result<()> {
    let ended = wait::until(
        &format!("the call of {label} to end"),
        call_end_limit(),
        || async {
            let calls = calls_of(live, &huddle.id).await?;
            let has_ended = calls.iter().all(|call| call.state() == CallState::Ended);
            Ok((!calls.is_empty() && has_ended).then_some(calls))
        },
    )
    .await?;
    for call in &ended {
        say(format!("slack-huddle: {label}: {call}"));
    }
    live.check(
        &format!("slack-huddle: {label}: one call, titled {CHANNEL}"),
        ended.len() == 1 && ended.iter().all(|call| call.is_titled_for_channel),
    );
    live.check(
        &format!("slack-huddle: {label}: the call ended with reason window_closed"),
        ended
            .iter()
            .all(|call| call.end_reason() == Some(CallEndReason::WindowClosed)),
    );
    Ok(())
}

/// The ended line ends its call in the same write; two idle timeouts cover a sweep that ends it
/// first.
fn call_end_limit() -> Duration {
    Duration::from_millis(u64::from(TIMERS.idle_timeout_ms)).saturating_mul(2)
}

/// Waits until the huddle's meeting has a transcript on its current revision and every job of
/// that revision stopped, or the whole chain did when `needs_chain`.
async fn settled_meeting(
    live: &Live,
    label: &str,
    huddle: &Huddle,
    needs_chain: bool,
) -> anyhow::Result<(MeetingFacts, Vec<JobFacts>)> {
    wait::until(
        &format!("the jobs of {label} to settle"),
        CHAIN_LIMIT,
        || async {
            let Some(meeting) = meeting_of(live, &huddle.id).await? else {
                return Ok(None);
            };
            let jobs = revision_jobs(live, meeting.meeting).await?;
            let has_settled = if needs_chain {
                is_chain_settled(&jobs)
            } else {
                is_settled(&jobs)
            };
            Ok((meeting.verdict.is_some() && has_settled).then_some((meeting, jobs)))
        },
    )
    .await
}

/// Huddle 1: kept, owns every audio line, ran the chain, and wrote one note in the run's folder.
async fn check_kept(live: &Live, huddle: &Huddle) -> anyhow::Result<()> {
    let (meeting, jobs) = settled_meeting(live, "huddle 1", huddle, true).await?;
    say(format!("slack-huddle: huddle 1: {meeting}"));
    say(format!("slack-huddle: huddle 1: jobs {}", job_list(&jobs)));
    live.check(
        "slack-huddle: huddle 1: the transcript verdict is kept",
        meeting.verdict == Some(TranscriptVerdict::Kept),
    );
    let owned_count = live.store().call_audio_input(meeting.meeting).await?.len();
    let sent_count = huddle.audio_lines()?.len();
    say(format!(
        "slack-huddle: huddle 1: the call owns {owned_count} of {sent_count} audio lines"
    ));
    live.check(
        "slack-huddle: huddle 1: the call owns every audio line",
        owned_count == sent_count,
    );
    live.check(
        "slack-huddle: huddle 1: transcribe, match_calendar, extract and render_note succeeded",
        CHAIN_KINDS.iter().all(|kind| {
            jobs.iter()
                .filter(|job| job.kind == *kind)
                .all(|job| job.state == JobState::Succeeded)
        }),
    );
    let note = note_path(live, meeting.meeting).await?;
    let is_in_notes_dir = note
        .as_deref()
        .is_some_and(|path| path.starts_with(live.notes_dir()) && path.is_file());
    let note_file_count = std::fs::read_dir(live.notes_dir())?.count();
    say(format!(
        "slack-huddle: huddle 1: note file in the run's folder: {is_in_notes_dir}, files there: \
         {note_file_count}"
    ));
    live.check(
        "slack-huddle: huddle 1: one note file is in the notes folder",
        is_in_notes_dir && note_file_count == 1,
    );
    Ok(())
}

/// Huddle 2: judged too short, its note state says so, and no note file was written.
async fn check_short(live: &Live, huddle: &Huddle) -> anyhow::Result<()> {
    let (meeting, jobs) = settled_meeting(live, "huddle 2", huddle, false).await?;
    say(format!("slack-huddle: huddle 2: {meeting}"));
    say(format!("slack-huddle: huddle 2: jobs {}", job_list(&jobs)));
    live.check(
        "slack-huddle: huddle 2: the transcript verdict is too_short",
        meeting.verdict == Some(TranscriptVerdict::TooShort),
    );
    live.check(
        "slack-huddle: huddle 2: the note state is too_short",
        meeting.note == NoteProgress::Note(NoteState::TooShort),
    );
    let has_note = note_path(live, meeting.meeting).await?.is_some();
    let note_file_count = std::fs::read_dir(live.notes_dir())?.count();
    say(format!(
        "slack-huddle: huddle 2: note written: {has_note}, files in the run's folder: \
         {note_file_count}"
    ));
    live.check(
        "slack-huddle: huddle 2: no note file is written for it",
        !has_note && note_file_count == 1,
    );
    Ok(())
}

fn job_list(jobs: &[JobFacts]) -> String {
    jobs.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" | ")
}
