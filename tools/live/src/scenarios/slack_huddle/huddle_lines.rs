//! The made-up lines of one huddle, as the desktop's huddle reader and its audio outbox send
//! them. Every line carries its own past time.

use std::iter::successors;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{
    CallAudioLine, CallKey, ClosedSet as _, SourceKind, Stem, SttProvider, TimedWord,
};
use lifefs_meetings::MIN_CAPTION_SEGMENTS;
use reqwest::Method;
use serde_json::{Value, json};

use super::super::call_audio::receipt_text;
use super::CHANNEL;
use crate::live::Live;

/// The huddle line format the server reads (`lifefs_source_slack_huddle::SCHEMA`), which the
/// kit does not depend on.
const LINE_SCHEMA: u32 = 1;
/// Twice the caption floor, so a huddle is judged by its length alone.
const ROW_COUNT: usize = MIN_CAPTION_SEGMENTS * 2;
/// Six rows 15 s apart end at 90 s, inside the shorter huddle and the first 120 s of the longer.
const ROW_STRIDE: Duration = Duration::from_secs(15);
const HEARTBEAT_STRIDE: Duration = Duration::from_secs(60);
const TILE_AFTER: Duration = Duration::from_secs(1);
/// Capture starts 2 s into the huddle and stops 2 s before its end, as scheduling gives it.
const CAPTURE_EDGE: Duration = Duration::from_secs(2);
const WORDS_PER_STEM: u32 = 10;
const WORD_LENGTH_MS: u32 = 400;
const WORD_STRIDE_MS: u32 = 500;
const SPEECH_FROM_MS: u32 = 5_000;
const SELF_NAME: &str = "Asha Rao";
const SPEAKERS: [&str; 2] = [SELF_NAME, "Ben Ortiz"];
const ROW_TEXTS: [&str; 3] = [
    "we should review the budget numbers before the next meeting",
    "the release plan needs one more week for the final checks",
    "please send the notes to everyone after this huddle ends",
];
const LOCAL_WORDS: [&str; 3] = ["harbour", "lantern", "orchard"];
const REMOTE_WORDS: [&str; 3] = ["granite", "meadow", "juniper"];

/// One huddle: its id, the start the id holds, and its length.
pub(super) struct Huddle {
    pub(super) id: String,
    started_at: Timestamp,
    length: Duration,
}

impl Huddle {
    /// The id is the UTC start with milliseconds, as `HuddleId::at` writes it.
    pub(super) fn at(started_at: Timestamp, length: Duration) -> Self {
        Self {
            id: started_at.strftime("%Y%m%dT%H%M%S%.3fZ").to_string(),
            started_at,
            length,
        }
    }

    fn at_offset(&self, offset: Duration) -> Timestamp {
        self.started_at + offset
    }

    /// `started`, a self tile, the caption rows, a heartbeat each minute and `ended` with cause
    /// `window_closed`, in time order.
    pub(super) fn lines(&self) -> Vec<Value> {
        let line = |offset: Duration, event: &str, fields: Value| {
            let mut body = json!({"event": event, "seen_at": self.at_offset(offset).to_string()});
            if let (Some(body), Value::Object(fields)) = (body.as_object_mut(), fields) {
                body.extend(fields);
            }
            (offset, body)
        };
        let mut timed = vec![
            line(
                Duration::ZERO,
                "started",
                json!({"schema": LINE_SCHEMA, "slack_version": "4.41.105",
                       "layout_profile": "live-kit", "window_title": "Huddle",
                       "channel": CHANNEL, "workspace": "Live Kit"}),
            ),
            line(
                TILE_AFTER,
                "tile",
                json!({"slack_user_id": "U0LIVE1", "name": SELF_NAME, "is_self": true}),
            ),
        ];
        let row_offsets = successors(Some(ROW_STRIDE), |at| Some(*at + ROW_STRIDE));
        let row_lines = row_offsets
            .zip(ROW_TEXTS.iter().cycle())
            .zip(SPEAKERS.iter().cycle())
            .take(ROW_COUNT)
            .enumerate();
        for (number, ((offset, text), speaker)) in row_lines {
            timed.push(line(
                offset,
                "row",
                json!({"row": format!("row-{number}"), "speaker": speaker,
                       "text": text, "backlog": false}),
            ));
        }
        let heartbeats = successors(Some(HEARTBEAT_STRIDE), |at| Some(*at + HEARTBEAT_STRIDE))
            .take_while(|at| *at < self.length);
        timed.extend(heartbeats.map(|offset| line(offset, "heartbeat", json!({}))));
        timed.push(line(
            self.length,
            "ended",
            json!({"cause": "window_closed"}),
        ));
        timed.sort_by_key(|(offset, _)| *offset);
        timed.into_iter().map(|(_, body)| body).collect()
    }

    /// `capture_started`, one transcript window per stem, `capture_ended` and
    /// `transcripts_complete`, in the order the desktop writes them.
    pub(super) fn audio_lines(&self) -> anyhow::Result<Vec<CallAudioLine>> {
        let call_key = CallKey::parse(&self.id).map_err(|error| anyhow::anyhow!("{error}"))?;
        let capture_started_at = self.at_offset(CAPTURE_EDGE);
        let capture_ended_at = self.at_offset(self.length.saturating_sub(CAPTURE_EDGE));
        let window = |stem: Stem, texts: [&str; 3]| CallAudioLine::TranscriptWindow {
            call_key: call_key.clone(),
            stem,
            window: 0,
            window_started_at: capture_started_at,
            provider: SttProvider::Parakeet,
            words: words(texts),
            audio: None,
        };
        Ok(vec![
            CallAudioLine::CaptureStarted {
                call_key: call_key.clone(),
                at: capture_started_at,
            },
            window(Stem::Local, LOCAL_WORDS),
            window(Stem::Remote, REMOTE_WORDS),
            CallAudioLine::CaptureEnded {
                call_key: call_key.clone(),
                at: capture_ended_at,
            },
            CallAudioLine::TranscriptsComplete {
                call_key,
                at: capture_ended_at,
            },
        ])
    }

    /// Uploads the huddle line of `seq` as the desktop's outbox does and gives
    /// `<status> <outcome>`.
    pub(super) async fn put_line(
        &self,
        live: &Live,
        seq: usize,
        huddle_line: &Value,
    ) -> anyhow::Result<String> {
        let seen_at = huddle_line
            .get("seen_at")
            .cloned()
            .unwrap_or_else(|| Value::String(self.started_at.to_string()));
        let body = json!({"stream_key": self.id, "observed_at": seen_at, "payload": huddle_line});
        let path = format!(
            "/observations/{}/{}:{seq}",
            SourceKind::SlackHuddle.as_str(),
            self.id
        );
        let reply = live.api(Method::PUT, &path, Some(&body)).await?;
        Ok(receipt_text(&reply))
    }
}

fn words(texts: [&str; 3]) -> Vec<TimedWord> {
    (0..WORDS_PER_STEM)
        .zip(texts.iter().cycle())
        .map(|(number, text)| {
            let start_ms = SPEECH_FROM_MS + number * WORD_STRIDE_MS;
            TimedWord {
                text: (*text).to_owned(),
                start_ms,
                end_ms: start_ms + WORD_LENGTH_MS,
            }
        })
        .collect()
}
