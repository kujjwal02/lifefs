//! The merged transcript: caption lines where the captions held, speech-to-text lines in the
//! windows that take speech. Names the remote lines from the captions by time overlap, and
//! drops the mic's words that are the remote speakers heard through the user's speakers. From
//! mc `transcribe/timeline.rs`.

use std::collections::BTreeMap;

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{Segment, SpeakerNaming, Stem, Transcript, TranscriptOrigin};

use super::checks;
use super::{CallSpan, LineOrigin, MergeCounts, Merged, SpokenWord};

/// A mic word within this many seconds of the same remote word is that word heard again.
const MAX_ECHO_OFFSET_S: f64 = 0.4;
/// Speech-to-text lines this much wider on each side still count as overlapping a caption
/// line, since the two clocks place a line a little apart.
const SPEAKER_OVERLAP_SLACK_S: f64 = 1.0;
/// A pause longer than this ends a speech line. The words carry no speaker turn, so a pause is
/// the only line break.
const MAX_PAUSE_IN_LINE_S: f64 = 0.8;
/// A speech line this long ends at the next word, so a monologue stays readable.
const MAX_LINE_WORDS: usize = 60;
/// The label of a remote line no caption names.
/// The label of a remote line no caption speaker names. The speaker labels step replaces it.
pub(crate) const UNNAMED_SPEAKER: &str = "Speaker";

/// One speech-to-text line before its speaker is named.
pub(super) struct SpeechLine {
    stem: Stem,
    start_s: f64,
    end_s: f64,
    words: Vec<SpokenWord>,
}

/// One stem's words in one window as lines, split at pauses.
pub(super) fn speech_lines(stem: Stem, words: &[SpokenWord]) -> Vec<SpeechLine> {
    let mut lines: Vec<SpeechLine> = Vec::new();
    for word in words {
        match lines.last_mut() {
            Some(line)
                if word.start_s - line.end_s <= MAX_PAUSE_IN_LINE_S
                    && line.words.len() < MAX_LINE_WORDS =>
            {
                line.end_s = line.end_s.max(word.end_s);
                line.words.push(word.clone());
            }
            Some(_) | None => lines.push(SpeechLine {
                stem,
                start_s: word.start_s,
                end_s: word.end_s,
                words: vec![word.clone()],
            }),
        }
    }
    lines
}

/// The captions with their lines in `speech_spans` replaced by `lines`. Title, attendees and
/// chat stay from the captions.
///
/// The capture can start before the first caption event sets the captions' start. Speech from
/// before that moment moves the transcript's start back to its first word, and every line's
/// seconds move forward by the same amount, so no line starts below zero.
pub(super) fn merged(
    captions: &Transcript,
    speech_spans: &[CallSpan],
    mut lines: Vec<SpeechLine>,
) -> Merged {
    let my_label = my_label(captions);
    let kept: Vec<Segment> = captions
        .segments
        .iter()
        .flat_map(|segment| outside_speech(segment, speech_spans))
        .collect();
    let echo_words = drop_echo(&mut lines);
    let names = speaker_names(captions, &my_label, &lines);
    let unnamed_lines = lines
        .iter()
        .zip(&names)
        .filter(|(line, name)| line.stem == Stem::Remote && name.is_none())
        .count();

    let caption_lines = kept.len();
    let speech_line_count = lines.len();
    let speech_end_s = lines.iter().map(|line| line.end_s).fold(0.0, f64::max);
    let first_speech_s = lines.iter().map(|line| line.start_s).fold(0.0, f64::min);
    // Zero when no speech word is before the captions' start.
    let before_captions_s = -first_speech_s;
    // The echo step reads each segment's origin by its position.
    let (segments, origins) = ordered_segments(kept, lines, names, &my_label, before_captions_s);

    let transcript = Transcript {
        source: if caption_lines == 0 {
            TranscriptOrigin::Recorder
        } else {
            captions.source
        },
        started_at: call_time(captions, first_speech_s).min(captions.started_at),
        ended_at: captions.ended_at.max(call_time(captions, speech_end_s)),
        speaker_naming: if unnamed_lines > 0 {
            SpeakerNaming::MeVsThem
        } else {
            captions.speaker_naming
        },
        my_speaker: Some(my_label),
        segments,
        ..captions.clone()
    };
    let counts = MergeCounts {
        caption_lines,
        speech_lines: speech_line_count,
        echo_words,
        unnamed_lines,
    };
    Merged {
        transcript,
        counts,
        origins,
    }
}

/// Caption and speech lines in start order, each with its origin. Every line moves forward by
/// `before_captions_s`.
fn ordered_segments(
    kept: Vec<Segment>,
    lines: Vec<SpeechLine>,
    names: Vec<Option<String>>,
    my_label: &str,
    before_captions_s: f64,
) -> (Vec<Segment>, Vec<LineOrigin>) {
    let mut segments: Vec<(Segment, LineOrigin)> = kept
        .into_iter()
        .map(|segment| (segment, LineOrigin::Caption))
        .collect();
    segments.extend(lines.into_iter().zip(names).map(|(line, name)| {
        let (speaker, origin) = match line.stem {
            Stem::Local => (my_label.to_owned(), LineOrigin::MicSpeech),
            Stem::Remote => (
                name.unwrap_or_else(|| UNNAMED_SPEAKER.to_owned()),
                LineOrigin::RemoteSpeech,
            ),
        };
        let segment = Segment {
            start_s: line.start_s,
            end_s: line.end_s,
            speaker,
            text: joined(&line.words),
        };
        (segment, origin)
    }));
    segments.sort_by(|first, second| first.0.start_s.total_cmp(&second.0.start_s));
    if before_captions_s > 0.0 {
        for (segment, _origin) in &mut segments {
            segment.start_s += before_captions_s;
            segment.end_s += before_captions_s;
        }
    }
    segments.into_iter().unzip()
}

/// The name the user's own lines carry: the captions' own, else the attendee marked as the user.
fn my_label(captions: &Transcript) -> String {
    captions
        .my_speaker
        .clone()
        .or_else(|| {
            captions
                .attendees
                .iter()
                .find(|attendee| attendee.is_self)
                .map(|attendee| attendee.name.clone())
        })
        .unwrap_or_else(|| "Me".to_owned())
}

/// The parts of a caption line outside the windows that take speech. A line has no word times,
/// so its words are spread evenly over it, and each goes by its middle: a line across a window
/// edge keeps the words on the captions' side, with its times clipped.
fn outside_speech(segment: &Segment, speech_spans: &[CallSpan]) -> Vec<Segment> {
    let is_speech_time = |call_s: f64| speech_spans.iter().any(|span| span.contains(call_s));
    let crosses_speech = speech_spans
        .iter()
        .any(|span| span.from_s <= segment.end_s && segment.start_s < span.to_s);
    if !crosses_speech {
        return vec![segment.clone()];
    }
    let words: Vec<&str> = segment.text.split_whitespace().collect();
    if words.is_empty() {
        let middle_s = f64::midpoint(segment.start_s, segment.end_s);
        return if is_speech_time(middle_s) {
            Vec::new()
        } else {
            vec![segment.clone()]
        };
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "a caption line has far fewer than 2^52 words"
    )]
    let seconds_per_word = (segment.end_s - segment.start_s).max(0.0) / words.len() as f64;
    #[expect(
        clippy::cast_precision_loss,
        reason = "a caption line has far fewer than 2^52 words"
    )]
    let word_start_s = |index: usize| segment.start_s + seconds_per_word * index as f64;
    let mut parts = Vec::new();
    let mut run_start: Option<usize> = None;
    for index in 0..=words.len() {
        let is_kept =
            index < words.len() && !is_speech_time(word_start_s(index) + seconds_per_word / 2.0);
        match (run_start, is_kept) {
            (None, true) => run_start = Some(index),
            (Some(first), false) => {
                parts.push(Segment {
                    start_s: word_start_s(first),
                    end_s: word_start_s(index),
                    speaker: segment.speaker.clone(),
                    text: words
                        .iter()
                        .skip(first)
                        .take(index - first)
                        .copied()
                        .collect::<Vec<_>>()
                        .join(" "),
                });
                run_start = None;
            }
            (None, false) | (Some(_), true) => {}
        }
    }
    parts
}

/// The moment `call_s` seconds after the captions' start, or before it when `call_s` is negative.
fn call_time(captions: &Transcript, call_s: f64) -> Timestamp {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a call lasts far less than i64 nanoseconds"
    )]
    let length = SignedDuration::from_nanos((call_s * 1e9) as i64);
    captions
        .started_at
        .checked_add(length)
        .unwrap_or(captions.ended_at)
}

/// A name per line, `None` for a mic line or a remote line nothing names: the caption speaker
/// whose lines overlap the line most, else the sole other attendee.
fn speaker_names(
    captions: &Transcript,
    my_label: &str,
    lines: &[SpeechLine],
) -> Vec<Option<String>> {
    let self_names: Vec<&str> = captions
        .attendees
        .iter()
        .filter(|attendee| attendee.is_self)
        .map(|attendee| attendee.name.as_str())
        .chain([my_label])
        .collect();
    let others: Vec<&Segment> = captions
        .segments
        .iter()
        .filter(|segment| !self_names.contains(&segment.speaker.as_str()))
        .filter(|segment| checks::is_speech(&segment.text))
        .collect();
    let mut other_attendees = captions
        .attendees
        .iter()
        .filter(|attendee| !attendee.is_self);
    let sole_other = match (other_attendees.next(), other_attendees.next()) {
        (Some(other), None) => Some(other.name.clone()),
        (Some(_), Some(_)) | (None, _) => None,
    };

    lines
        .iter()
        .map(|line| match line.stem {
            Stem::Local => None,
            Stem::Remote => {
                let from_s = line.start_s - SPEAKER_OVERLAP_SLACK_S;
                let to_s = line.end_s + SPEAKER_OVERLAP_SLACK_S;
                let mut seconds_by_name: BTreeMap<&str, f64> = BTreeMap::new();
                for segment in &others {
                    let shared_s = to_s.min(segment.end_s) - from_s.max(segment.start_s);
                    if shared_s > 0.0 {
                        *seconds_by_name.entry(segment.speaker.as_str()).or_default() += shared_s;
                    }
                }
                seconds_by_name
                    .into_iter()
                    .max_by(|first, second| first.1.total_cmp(&second.1))
                    .map(|(name, _)| name.to_owned())
                    .or_else(|| sole_other.clone())
            }
        })
        .collect()
}

/// Removes the mic's words that a remote speaker said at the same moment, heard again through
/// the user's speakers. A lone match among the user's own words stays: it is more likely the
/// user saying the same common word. Returns how many words went.
fn drop_echo(lines: &mut Vec<SpeechLine>) -> usize {
    let mut remote: Vec<(f64, String)> = lines
        .iter()
        .filter(|line| line.stem == Stem::Remote)
        .flat_map(|line| &line.words)
        .map(|word| (centre_s(word), normalised(&word.text)))
        .filter(|(_, text)| !text.is_empty())
        .collect();
    remote.sort_by(|first, second| first.0.total_cmp(&second.0));
    let is_heard = |word: &SpokenWord| {
        let centre = centre_s(word);
        let text = normalised(&word.text);
        let first = remote.partition_point(|(other_s, _)| *other_s < centre - MAX_ECHO_OFFSET_S);
        remote
            .iter()
            .skip(first)
            .take_while(|(other_s, _)| *other_s <= centre + MAX_ECHO_OFFSET_S)
            .any(|(_, other)| *other == text)
    };
    let mut dropped = 0;
    for line in lines.iter_mut().filter(|line| line.stem == Stem::Local) {
        let words = &line.words;
        let heard: Vec<bool> = words.iter().map(is_heard).collect();
        // A word at either end of the line has no neighbour on that side.
        let is_heard_at = |index: Option<usize>| {
            index
                .and_then(|index| heard.get(index))
                .copied()
                .unwrap_or(false)
        };
        let is_echo: Vec<bool> = (0..words.len())
            .map(|index| {
                is_heard_at(Some(index))
                    && (words.len() == 1
                        || is_heard_at(index.checked_sub(1))
                        || is_heard_at(index.checked_add(1)))
            })
            .collect();
        let echo_count = is_echo.iter().filter(|is_echo| **is_echo).count();
        if echo_count == 0 {
            continue;
        }
        dropped += echo_count;
        let kept: Vec<SpokenWord> = words
            .iter()
            .zip(&is_echo)
            .filter(|(_, is_echo)| !**is_echo)
            .map(|(word, _)| word.clone())
            .collect();
        if let (Some(first), Some(last)) = (kept.first(), kept.last()) {
            line.start_s = first.start_s;
            line.end_s = last.end_s;
        }
        line.words = kept;
    }
    lines.retain(|line| !joined(&line.words).trim().is_empty());
    dropped
}

fn joined(words: &[SpokenWord]) -> String {
    words
        .iter()
        .map(|word| word.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn centre_s(word: &SpokenWord) -> f64 {
    f64::midpoint(word.start_s, word.end_s)
}

fn normalised(text: &str) -> String {
    text.chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
