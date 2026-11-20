//! What the database holds for a call after the audio lines arrived: the lines it owns, its
//! newest transcript and its transcribe job.

use anyhow::Context as _;
use lifefs_core::{CallId, MeetingId};
use lifefs_store::call_audio;

use super::TRANSCRIPT_LIMIT;
use super::audio_lines::{AUDIO_LINE_COUNT, WINDOW_LINE_COUNT};
use crate::live::Live;
use crate::narrate::say;
use crate::wait;

/// Asks the store's own rule which audio lines the first call owns: all of them, whatever other
/// calls share its code.
pub(super) async fn check_owner(
    live: &Live,
    when: &str,
    first_call: &TranscriptFacts,
    calls_on_code: usize,
) -> anyhow::Result<()> {
    let call = parsed::<CallId>(&first_call.call)?;
    let meeting = parsed::<MeetingId>(&first_call.meeting)?;
    let owned = live.store().call_audio_input(meeting).await?.len();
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

pub(super) fn parsed<Id: std::str::FromStr>(text: &str) -> anyhow::Result<Id> {
    text.parse()
        .map_err(|_| anyhow::anyhow!("the database gave an id that does not parse"))
}

/// What the database holds for a session's call and its newest transcript. Ids, a hash and
/// counts only.
#[derive(Debug, Clone)]
pub(super) struct TranscriptFacts {
    pub(super) call: String,
    pub(super) meeting: String,
    pub(super) revision: i64,
    pub(super) sha256: String,
    pub(super) segments: i64,
    /// Segments that start in the part of the first call with no captions.
    pub(super) late_segments: i64,
    /// Segments that hold a word only the audio lines carry.
    pub(super) speech_segments: i64,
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

pub(super) async fn first_transcript(
    live: &Live,
    session: &str,
) -> anyhow::Result<TranscriptFacts> {
    wait::until(
        "the call to close and its transcript to be stored",
        TRANSCRIPT_LIMIT,
        || facts(live, session),
    )
    .await
}

/// `None` until the call has a meeting whose current input revision has a transcript.
pub(super) async fn facts(live: &Live, session: &str) -> anyhow::Result<Option<TranscriptFacts>> {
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
pub(super) async fn transcribe_job(live: &Live, meeting: &str) -> anyhow::Result<String> {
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
