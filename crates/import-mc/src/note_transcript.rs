//! The transcript of an mc meeting, read from the note mc wrote (decision 99). Only a selected
//! row's note is read, at the row's `note_path`, and the vault is never written. The section
//! runs from its `## Transcript` heading to the next `## ` heading or `%%` marker. Each line is
//! `**[m:ss] Speaker:** text`, or `[h:mm:ss]` past the first hour; italic lines are mc's notes
//! on the transcription and are skipped. Problems name a line number or a front matter key,
//! never note text.

use std::path::Path;

use jiff::{SignedDuration, Timestamp};
use lifefs_core::legacy::{LegacyInputKind, LegacyMeetingId};
use lifefs_core::{
    PipelineVersion, Platform, Segment, SpeakerNaming, Transcript, TranscriptOrigin,
};
use serde::Deserialize;

use crate::digest::Sha256Digest;
use crate::error::ImportError;
use crate::files;
use crate::notes::NoteOwnership;
use crate::records::TranscriptRecord;
use crate::report::{NoteTranscriptOutcome, ProblemKind};

/// What a row's note gave its transcript.
pub(crate) enum NoteTranscript {
    Read(TranscriptRecord),
    NoNote,
    NoteDeleted,
    NoSection,
    ForOtherMeeting,
    Unreadable(ProblemKind),
}

impl NoteTranscript {
    pub(crate) const fn outcome(&self) -> NoteTranscriptOutcome {
        match self {
            Self::Read(_) => NoteTranscriptOutcome::Read,
            Self::NoNote => NoteTranscriptOutcome::NoNote,
            Self::NoteDeleted => NoteTranscriptOutcome::NoteDeleted,
            Self::NoSection => NoteTranscriptOutcome::NoTranscriptSection,
            Self::ForOtherMeeting => NoteTranscriptOutcome::NoteForOtherMeeting,
            Self::Unreadable(_) => NoteTranscriptOutcome::Unreadable,
        }
    }
}

/// The mc row facts the transcript takes; the note has no start time of its own.
pub(crate) struct NoteMeeting<'a> {
    pub legacy_id: LegacyMeetingId,
    pub input_kind: LegacyInputKind,
    pub started_at: Timestamp,
    pub title: Option<&'a str>,
}

/// The front matter keys the transcript needs. mc writes many more; they are ignored.
#[derive(Deserialize)]
struct FrontMatter {
    meeting_id: Option<i64>,
    source: Option<String>,
    meeting_url: Option<String>,
}

const HEADING: &str = "## Transcript";

/// Reads the note only when mc's note is still on disk, at the row's own path.
pub(crate) async fn for_row(
    note: Option<&NoteOwnership>,
    note_path: Option<&str>,
    meeting: &NoteMeeting<'_>,
) -> Result<NoteTranscript, ImportError> {
    match (note, note_path) {
        (Some(NoteOwnership::Owned(_)), Some(note_path)) => {
            let text = files::read_text(Path::new(note_path)).await?;
            transcript_of(&text, meeting)
        }
        (Some(NoteOwnership::Deleted(_)), _) => Ok(NoteTranscript::NoteDeleted),
        (Some(NoteOwnership::Owned(_)) | None, _) => Ok(NoteTranscript::NoNote),
    }
}

fn transcript_of(text: &str, meeting: &NoteMeeting<'_>) -> Result<NoteTranscript, ImportError> {
    let Some(front_matter) = front_matter(text) else {
        return Ok(NoteTranscript::ForOtherMeeting);
    };
    let Ok(front) = serde_saphyr::from_str::<FrontMatter>(front_matter) else {
        return Ok(NoteTranscript::Unreadable(front_matter_fault(
            "block",
            "is not YAML with an integer meeting_id",
        )));
    };
    if front.meeting_id != Some(meeting.legacy_id.as_i64()) {
        return Ok(NoteTranscript::ForOtherMeeting);
    }
    let Some(origin) = front
        .source
        .as_deref()
        .and_then(|source| source.parse::<TranscriptOrigin>().ok())
    else {
        return Ok(NoteTranscript::Unreadable(front_matter_fault(
            "source",
            "is not a transcript source lifefs knows",
        )));
    };
    let Some(heading) = text.lines().position(|line| line == HEADING) else {
        return Ok(NoteTranscript::NoSection);
    };
    let segments = match segments(text, heading) {
        Ok(segments) => segments,
        Err(problem) => return Ok(NoteTranscript::Unreadable(problem)),
    };
    let last_offset_s = segments.last().map_or(0, |segment| segment.start_s);
    let Ok(ended_at) = meeting
        .started_at
        .checked_add(SignedDuration::from_secs(i64::from(last_offset_s)))
    else {
        return Ok(NoteTranscript::Unreadable(ProblemKind::TranscriptEnd));
    };
    let ends = TranscriptEnds {
        ended_at,
        last_offset_s,
    };
    Ok(NoteTranscript::Read(record(
        meeting,
        origin,
        front.meeting_url,
        segments,
        &ends,
    )?))
}

/// When the last line starts: the note keeps no line ends or call end.
struct TranscriptEnds {
    ended_at: Timestamp,
    last_offset_s: u32,
}

fn record(
    meeting: &NoteMeeting<'_>,
    origin: TranscriptOrigin,
    meeting_url: Option<String>,
    segments: Vec<NoteLine<'_>>,
    ends: &TranscriptEnds,
) -> Result<TranscriptRecord, serde_json::Error> {
    let transcript = Transcript {
        source: origin,
        started_at: meeting.started_at,
        ended_at: ends.ended_at,
        platform: match meeting.input_kind {
            LegacyInputKind::BrowserCallLog => Platform::Meet,
            LegacyInputKind::SlackHuddleLog => Platform::Slack,
        },
        meeting_url,
        title: meeting.title.map(str::to_owned),
        speaker_naming: SpeakerNaming::Real,
        my_speaker: None,
        attendees: Vec::new(),
        segments: timed(segments),
        chat_messages: Vec::new(),
        slack_huddle: None,
        caption_refusal: None,
    };
    let transcript_json = serde_json::to_value(&transcript)?;
    Ok(TranscriptRecord {
        legacy_id: meeting.legacy_id,
        pipeline_version: PipelineVersion::mc_legacy(),
        segment_count: u32::try_from(transcript.segments.len()).unwrap_or(u32::MAX),
        duration_ms: i64::from(ends.last_offset_s) * 1000,
        transcript_sha256: Sha256Digest::of(transcript_json.to_string().as_bytes()),
        transcript: transcript_json,
    })
}

const fn front_matter_fault(field: &'static str, reason: &'static str) -> ProblemKind {
    ProblemKind::NoteFrontMatter { field, reason }
}

/// The YAML between the opening `---` line and the next `---` line.
fn front_matter(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("---\n")?;
    let end = rest.find("\n---\n")?;
    rest.get(..end)
}

/// One transcript line before its end time is known.
struct NoteLine<'a> {
    start_s: u32,
    speaker: &'a str,
    text: &'a str,
}

/// The lines of the section that starts after line index `heading`.
fn segments(text: &str, heading: usize) -> Result<Vec<NoteLine<'_>>, ProblemKind> {
    let mut lines = Vec::new();
    for (index, line) in text.lines().enumerate().skip(heading + 1) {
        if line.starts_with("## ") || line.starts_with("%%") {
            break;
        }
        let is_italic = line.len() > 1 && line.starts_with('_') && line.ends_with('_');
        if line.trim().is_empty() || is_italic {
            continue;
        }
        let parsed = note_line(line).ok_or(ProblemKind::TranscriptLine { line: index + 1 })?;
        lines.push(parsed);
    }
    Ok(lines)
}

fn note_line(line: &str) -> Option<NoteLine<'_>> {
    let rest = line.strip_prefix("**[")?;
    let (stamp, rest) = rest.split_once("] ")?;
    let (speaker, text) = rest.split_once(":**")?;
    Some(NoteLine {
        start_s: offset_s(stamp)?,
        speaker,
        text: text.strip_prefix(' ').unwrap_or(text),
    })
}

/// `m:ss` or `h:mm:ss` from the start of the call, in seconds.
fn offset_s(stamp: &str) -> Option<u32> {
    let parts = stamp
        .split(':')
        .map(|part| part.parse::<u32>().ok())
        .collect::<Option<Vec<u32>>>()?;
    match parts.as_slice() {
        [minutes, seconds] if *seconds < 60 => minutes.checked_mul(60)?.checked_add(*seconds),
        [hours, minutes, seconds] if *minutes < 60 && *seconds < 60 => hours
            .checked_mul(3600)?
            .checked_add(minutes * 60)?
            .checked_add(*seconds),
        _ => None,
    }
}

/// A line ends where the next one starts. The note gives no end for the last line, so it
/// ends where it starts.
fn timed(lines: Vec<NoteLine<'_>>) -> Vec<Segment> {
    let next_starts: Vec<u32> = lines
        .iter()
        .skip(1)
        .map(|line| line.start_s)
        .chain(lines.last().map(|line| line.start_s))
        .collect();
    lines
        .into_iter()
        .zip(next_starts)
        .map(|(line, end_s)| Segment {
            start_s: f64::from(line.start_s),
            end_s: f64::from(end_s),
            speaker: line.speaker.to_owned(),
            text: line.text.to_owned(),
            speaker_number: None,
        })
        .collect()
}
