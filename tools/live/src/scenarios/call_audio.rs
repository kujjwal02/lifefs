//! Phase 3's server path for call audio: a device posts `call-audio` lines for a Meet call that
//! ended, the lines join the call of their key and time, `transcripts_complete` runs the
//! transcript step again, and speech fills the window the captions left empty. A second upload of
//! every line changes nothing. A call on the same Meet code one day later takes none of the speech.
//!
//! Every line is made up and carries its own past time, so a 10-minute call takes seconds to send.
//! The transcript step needs no LLM, so the checks stop there.

use std::time::Duration;

use anyhow::Context as _;
use jiff::{SignedDuration, Timestamp};
use lifefs_core::{
    CallAudioLine, CallId, CallKey, ClosedSet as _, MeetingId, SourceKind, Stem, SttProvider,
    TimedWord,
};
use lifefs_store::call_audio;
use reqwest::Method;
use serde_json::{Value, json};

use crate::live::Live;
use crate::narrate::say;
use crate::scenarios::meet_session::MeetSession;
use crate::server::Timers;
use crate::wait;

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

/// Capture starts 2 s into the call and stops 2 s before its end, as scheduling gives it.
const CAPTURE_EDGE_S: i64 = 2;
const WINDOW_LENGTH_S: i64 = 300;
/// Each stem speaks 40 words of 400 ms, 100 ms apart: 20 s of speech per stem and window.
const WORDS_PER_STEM: u32 = 40;
const WORD_LENGTH_MS: u32 = 400;
const WORD_STRIDE_MS: u32 = 500;
const LOCAL_SPEECH_FROM_MS: u32 = 5_000;
const REMOTE_SPEECH_FROM_MS: u32 = 30_000;
/// Words no caption holds. `facts` counts the transcript segments that hold one, and the two
/// stems share none, so the echo check drops nothing.
const LOCAL_WORDS: [&str; 3] = ["harbour", "lantern", "orchard"];
const REMOTE_WORDS: [&str; 3] = ["granite", "meadow", "juniper"];
/// `capture_started`, two windows of two stems, `capture_ended`, `transcripts_complete`.
const AUDIO_LINE_COUNT: usize = 7;
const WINDOW_LINE_COUNT: usize = 4;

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
        .call_audio_lines(parsed::<MeetingId>(&next.meeting)?)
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

/// The audio lines of the first call, in the order the desktop writes them. Window 0 overlaps
/// the captioned part; window 1 lies in the part with no captions.
fn audio_lines(key: &CallKey, call_started_at: Timestamp) -> Vec<CallAudioLine> {
    let at = |call_s: i64| call_started_at + SignedDuration::from_secs(call_s);
    let capture_ended_at = at(CALL_LENGTH_S - CAPTURE_EDGE_S);
    let mut lines = vec![CallAudioLine::CaptureStarted {
        call_key: key.clone(),
        at: at(CAPTURE_EDGE_S),
    }];
    for (window, window_from_s) in [(0, CAPTURE_EDGE_S), (1, CAPTURE_EDGE_S + WINDOW_LENGTH_S)] {
        for (stem, texts, from_ms) in [
            (Stem::Local, LOCAL_WORDS, LOCAL_SPEECH_FROM_MS),
            (Stem::Remote, REMOTE_WORDS, REMOTE_SPEECH_FROM_MS),
        ] {
            lines.push(CallAudioLine::TranscriptWindow {
                call_key: key.clone(),
                stem,
                window,
                window_started_at: at(window_from_s),
                provider: SttProvider::Parakeet,
                words: words(texts, from_ms),
            });
        }
    }
    lines.push(CallAudioLine::CaptureEnded {
        call_key: key.clone(),
        at: capture_ended_at,
    });
    lines.push(CallAudioLine::TranscriptsComplete {
        call_key: key.clone(),
        at: capture_ended_at,
    });
    lines
}

fn words(texts: [&str; 3], from_ms: u32) -> Vec<TimedWord> {
    (0..WORDS_PER_STEM)
        .zip(texts.iter().cycle())
        .map(|(number, text)| {
            let start_ms = from_ms + number * WORD_STRIDE_MS;
            TimedWord {
                text: (*text).to_owned(),
                start_ms,
                end_ms: start_ms + WORD_LENGTH_MS,
            }
        })
        .collect()
}

const fn kind(line: &CallAudioLine) -> &'static str {
    match line {
        CallAudioLine::CaptureStarted { .. } => "capture_started",
        CallAudioLine::CaptureEnded { .. } => "capture_ended",
        CallAudioLine::TranscriptWindow {
            stem: Stem::Local,
            window: 0,
            ..
        } => "transcript_window 0 local",
        CallAudioLine::TranscriptWindow {
            stem: Stem::Remote,
            window: 0,
            ..
        } => "transcript_window 0 remote",
        CallAudioLine::TranscriptWindow {
            stem: Stem::Local, ..
        } => "transcript_window 1 local",
        CallAudioLine::TranscriptWindow {
            stem: Stem::Remote, ..
        } => "transcript_window 1 remote",
        CallAudioLine::TranscriptsComplete { .. } => "transcripts_complete",
    }
}

/// Uploads `line` as the desktop's outbox does and gives `<status> <outcome>`.
async fn put_line(live: &Live, audio_line: &CallAudioLine) -> anyhow::Result<String> {
    let body = json!({"stream_key": audio_line.call_key().as_str(),
                      "observed_at": Timestamp::now().to_string(),
                      "payload": audio_line});
    let path = format!(
        "/observations/{}/{}",
        SourceKind::CallAudio.as_str(),
        audio_line.external_id()
    );
    let reply = live.api(Method::PUT, &path, Some(&body)).await?;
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
    Ok(format!("{} {outcome}", reply.status))
}

/// Asks the store's own rule which audio lines the first call owns: all of them, whatever other
/// calls share its code.
async fn check_owner(
    live: &Live,
    when: &str,
    first_call: &TranscriptFacts,
    calls_on_code: usize,
) -> anyhow::Result<()> {
    let call = parsed::<CallId>(&first_call.call)?;
    let meeting = parsed::<MeetingId>(&first_call.meeting)?;
    let owned = live.store().call_audio_lines(meeting).await?.len();
    let windows = call_audio::transcript_lines(live.store(), call)
        .await?
        .len();
    let has_capture_start = call_audio::capture_started_at(live.store(), call)
        .await?
        .is_some();
    say(format!(
        "call-audio: {when}: call {} owns {owned} of {AUDIO_LINE_COUNT} audio lines, {windows} \
         windows, capture start known: {has_capture_start}",
        first_call.call
    ));
    live.check(
        &format!(
            "call-audio: every audio line joins the first call, {calls_on_code} call(s) on the code"
        ),
        owned == AUDIO_LINE_COUNT && windows == WINDOW_LINE_COUNT && has_capture_start,
    );
    Ok(())
}

fn parsed<Id: std::str::FromStr>(text: &str) -> anyhow::Result<Id> {
    text.parse()
        .map_err(|_| anyhow::anyhow!("the database gave an id that does not parse"))
}

/// What the database holds for a session's call and its newest transcript. Ids, a hash and
/// counts only.
#[derive(Debug, Clone)]
struct TranscriptFacts {
    call: String,
    meeting: String,
    revision: i64,
    sha256: String,
    segments: i64,
    /// Segments that start in the part of the first call with no captions.
    late_segments: i64,
    /// Segments that hold a word only the audio lines carry.
    speech_segments: i64,
}

impl std::fmt::Display for TranscriptFacts {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "revision {} hash {} segments {} (after 300 s: {}, from speech: {})",
            self.revision,
            self.sha256.get(..12).unwrap_or(&self.sha256),
            self.segments,
            self.late_segments,
            self.speech_segments
        )
    }
}

async fn first_transcript(live: &Live, session: &str) -> anyhow::Result<TranscriptFacts> {
    wait::until(
        "the call to close and its transcript to be stored",
        TRANSCRIPT_LIMIT,
        || facts(live, session),
    )
    .await
}

/// `None` until the call has a meeting whose current input revision has a transcript.
async fn facts(live: &Live, session: &str) -> anyhow::Result<Option<TranscriptFacts>> {
    let rows = live
        .rows(
            "SELECT c.id::text, m.id::text, m.input_revision::text, \
                    encode(t.transcript_sha256, 'hex'), \
                    jsonb_array_length(t.transcript->'segments')::text, \
                    (SELECT count(*) FROM jsonb_array_elements(t.transcript->'segments') AS seg \
                      WHERE (seg->>'start_s')::float8 >= 300)::text, \
                    (SELECT count(*) FROM jsonb_array_elements(t.transcript->'segments') AS seg \
                      WHERE seg->>'text' ~ 'harbour|lantern|orchard|granite|meadow|juniper')::text \
             FROM call_sessions s JOIN calls c ON c.id = s.call_id \
             JOIN meetings m ON m.source_id = c.source_kind AND m.stream_key = c.id::text \
             JOIN meeting_transcripts t \
               ON t.meeting_id = m.id AND t.input_revision = m.input_revision \
             WHERE s.source_kind = 'meet' AND s.stream_key = $1",
            &[session],
        )
        .await?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let mut columns = row.split(' ');
    let mut next = || columns.next().context("the transcript row is short");
    Ok(Some(TranscriptFacts {
        call: next()?.to_owned(),
        meeting: next()?.to_owned(),
        revision: next()?.parse()?,
        sha256: next()?.to_owned(),
        segments: next()?.parse()?,
        late_segments: next()?.parse()?,
        speech_segments: next()?.parse()?,
    }))
}

/// `<state> on revision <n>, <m> input revisions` for the meeting's transcribe job.
async fn transcribe_job(live: &Live, meeting: &str) -> anyhow::Result<String> {
    let rows = live
        .rows(
            "SELECT j.state || ' on revision ' || j.input_revision::text || ', ' || \
                    (SELECT count(*) FROM meeting_inputs i WHERE i.meeting_id = j.meeting_id)::text \
                    || ' input revisions' \
             FROM jobs j WHERE j.meeting_id::text = $1 AND j.kind = 'transcribe'",
            &[meeting],
        )
        .await?;
    Ok(rows
        .first()
        .cloned()
        .unwrap_or_else(|| "missing".to_owned()))
}
