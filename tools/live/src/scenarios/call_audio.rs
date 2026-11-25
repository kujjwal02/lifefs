//! Phase 3's server path for call audio: a device posts `call-audio` lines for a Meet call that
//! ended, the lines join the call of their key and time, `transcripts_complete` runs the
//! transcript step again, and speech fills the window the captions left empty. A second upload of
//! every line changes nothing. A call on the same Meet code one day later takes none of the speech.
//!
//! Every line is made up and carries its own past time, so a 10-minute call takes seconds to send.
//! The transcript step needs no LLM, so the checks stop there.

mod audio_lines;
mod stored_facts;

use std::time::Duration;

use anyhow::Context as _;
use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallAudioLine, CallKey, ClosedSet as _, MeetingId, SourceKind};
use reqwest::Method;
use serde_json::{Value, json};

use crate::live::{Live, Reply};
use crate::narrate::say;
use crate::scenarios::meet_session::MeetSession;
use crate::server::Timers;
use crate::wait;

use self::audio_lines::{audio_lines, kind};
use self::stored_facts::{
    TranscriptFacts, check_owner, facts, first_transcript, parsed, transcribe_job,
};

pub const TIMERS: Timers = Timers::SHORT;
const TRANSCRIPT_LIMIT: Duration = Duration::from_secs(60);

const CALL_LENGTH_S: i64 = 600;
const NEXT_CALL_AFTER_S: i64 = 86_400;
const NEXT_CALL_LENGTH_S: i64 = 120;
/// The first call's captions: one each 10 s for its first 2 minutes, none after.
const CAPTION_COUNT: i64 = 12;
const NEXT_CALL_CAPTION_COUNT: i64 = 5;
const CAPTION_TEXTS: [&str; 4] = [
    "we should review the budget numbers before the next meeting",
    "the release plan needs one more week for the final checks",
    "please send the notes to everyone after this call ends today",
    "I think the second option is better for the whole team",
];

/// # Errors
/// The server refused a Meet line, a query failed, or a transcript did not arrive in time. A
/// wrong status, owner, count or hash is a failed check.
pub async fn run(live: &Live) -> anyhow::Result<()> {
    let stamp = Timestamp::now().as_second();
    let started_at = Timestamp::from_second(stamp - NEXT_CALL_AFTER_S - 900)?;
    let code = format!("lca-{stamp}");
    let key = CallKey::parse(&code).map_err(|error| anyhow::anyhow!("{error}"))?;

    let mut session = MeetSession::new("call-audio", stamp, Some(&code));
    send_call(live, &mut session, started_at, CAPTION_COUNT, CALL_LENGTH_S).await?;
    let captions_only = first_transcript(live, &session.key).await?;
    say(format!(
        "call-audio: first call {} closed, captions only: {captions_only}",
        captions_only.call
    ));
    live.check(
        "call-audio: the caption transcript has every caption and none after the captioned part",
        captions_only.segments == CAPTION_COUNT
            && captions_only.late_segments == 0
            && captions_only.speech_segments == 0,
    );

    let lines = audio_lines(&key, started_at);
    let with_speech = upload_and_rerun(live, &session.key, &lines, &captions_only).await?;
    upload_again(live, &session.key, &lines, &with_speech).await?;
    next_day_call(live, &code, stamp, started_at, &with_speech).await
}

/// Uploads the audio lines once and waits for the transcript rerun they queue. Gives the first
/// call's transcript after it.
async fn upload_and_rerun(
    live: &Live,
    session: &str,
    lines: &[CallAudioLine],
    captions_only: &TranscriptFacts,
) -> anyhow::Result<TranscriptFacts> {
    for line in lines {
        let reply = put_line(live, line).await?;
        live.check(
            &format!("call-audio: PUT {} answered {reply}", kind(line)),
            reply == "201 inserted",
        );
    }
    check_owner(live, "after the upload", captions_only, 1).await?;

    let wanted_revision = captions_only.revision + 1;
    // The step stores the transcript first and its job row after, so the wait covers both.
    let rerun = wait::until(
        "the transcript rerun to finish",
        TRANSCRIPT_LIMIT,
        || async {
            let Some(now) = facts(live, session).await? else {
                return Ok(None);
            };
            let job = transcribe_job(live, &now.meeting).await?;
            Ok((now.revision >= wanted_revision && job.starts_with("succeeded")).then_some(()))
        },
    )
    .await;
    let with_speech = facts(live, session)
        .await?
        .context("the first call lost its transcript")?;
    let rerun_job = transcribe_job(live, &with_speech.meeting).await?;
    say(format!(
        "call-audio: after transcripts_complete: {with_speech}, transcribe job {rerun_job}"
    ));
    live.check(
        "call-audio: transcripts_complete queued one transcript rerun and it finished",
        rerun.is_ok() && with_speech.revision == wanted_revision,
    );
    live.check(
        "call-audio: the transcript hash changed",
        with_speech.sha256 != captions_only.sha256,
    );
    live.check(
        "call-audio: the window with no captions now has speech segments",
        with_speech.late_segments > 0 && with_speech.speech_segments == with_speech.late_segments,
    );
    live.check(
        "call-audio: the window with dense captions keeps them",
        with_speech.segments - with_speech.late_segments == CAPTION_COUNT,
    );
    Ok(with_speech)
}

/// Uploads every audio line a second time: each is unchanged and no rerun is queued.
async fn upload_again(
    live: &Live,
    session: &str,
    lines: &[CallAudioLine],
    with_speech: &TranscriptFacts,
) -> anyhow::Result<()> {
    let rerun_job = transcribe_job(live, &with_speech.meeting).await?;
    for line in lines {
        let reply = put_line(live, line).await?;
        live.check(
            &format!("call-audio: second PUT {} answered {reply}", kind(line)),
            reply == "200 unchanged",
        );
    }
    let after_replay = facts(live, session)
        .await?
        .context("the first call lost its transcript")?;
    let replay_job = transcribe_job(live, &with_speech.meeting).await?;
    say(format!(
        "call-audio: after the second upload: {after_replay}, transcribe job {replay_job}"
    ));
    live.check(
        "call-audio: the second upload queued no rerun",
        after_replay.revision == with_speech.revision
            && after_replay.sha256 == with_speech.sha256
            && replay_job == rerun_job,
    );
    Ok(())
}

/// A second call on the same Meet code one day later, with captions and no audio: it is a new
/// call, and the first call's audio stays with the first call.
async fn next_day_call(
    live: &Live,
    code: &str,
    stamp: i64,
    started_at: Timestamp,
    with_speech: &TranscriptFacts,
) -> anyhow::Result<()> {
    let next_started_at = started_at + SignedDuration::from_secs(NEXT_CALL_AFTER_S);
    let mut next_session = MeetSession::new("call-audio-next", stamp, Some(code));
    send_call(
        live,
        &mut next_session,
        next_started_at,
        NEXT_CALL_CAPTION_COUNT,
        NEXT_CALL_LENGTH_S,
    )
    .await?;
    let next = first_transcript(live, &next_session.key).await?;
    say(format!(
        "call-audio: next day's call {} on the same code: {next}",
        next.call
    ));
    live.check(
        "call-audio: the next day's call is a new call",
        next.call != with_speech.call,
    );
    live.check(
        "call-audio: the next day's transcript holds its own captions and no speech segment",
        next.segments == NEXT_CALL_CAPTION_COUNT && next.speech_segments == 0,
    );
    let next_lines = live
        .store()
        .call_audio_input(parsed::<MeetingId>(&next.meeting)?)
        .await?;
    say(format!(
        "call-audio: audio lines the next day's call owns: {}",
        next_lines.len()
    ));
    live.check(
        "call-audio: the next day's call owns no audio line",
        next_lines.is_empty(),
    );
    check_owner(live, "with two calls on the code", with_speech, 2).await
}

/// One whole Meet call from `started_at`: the start, `caption_count` captions 10 s apart, a
/// heartbeat each minute after them, and a `left` end after `length_s`.
async fn send_call(
    live: &Live,
    session: &mut MeetSession,
    started_at: Timestamp,
    caption_count: i64,
    length_s: i64,
) -> anyhow::Result<()> {
    let at = |call_s: i64| started_at + SignedDuration::from_secs(call_s);
    session.start_at(live, at(0)).await?;
    for (number, text) in (1..=caption_count).zip(CAPTION_TEXTS.iter().cycle()) {
        session.caption_at(live, at(number * 10), text).await?;
    }
    let captioned_minutes = caption_count * 10 / 60;
    for minute in (captioned_minutes + 1)..(length_s / 60) {
        session.heartbeat_at(live, at(minute * 60)).await?;
    }
    session.end_at(live, at(length_s), "left").await
}

/// Uploads `line` as the desktop's outbox does and gives `<status> <outcome>`.
pub(super) async fn put_line(live: &Live, audio_line: &CallAudioLine) -> anyhow::Result<String> {
    let body = json!({"stream_key": audio_line.call_key().as_str(),
                      "observed_at": Timestamp::now().to_string(),
                      "payload": audio_line});
    let path = format!(
        "/observations/{}/{}",
        SourceKind::CallAudio.as_str(),
        audio_line.external_id()
    );
    let reply = live.api(Method::PUT, &path, Some(&body)).await?;
    Ok(receipt_text(&reply))
}

/// `<status> <outcome>` of an observation upload, `-` for an answer with no outcome.
pub(super) fn receipt_text(reply: &Reply) -> String {
    let outcome = reply
        .json()
        .ok()
        .and_then(|receipt| {
            receipt
                .get("outcome")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "-".to_owned());
    format!("{} {outcome}", reply.status)
}
