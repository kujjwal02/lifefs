//! The transcript side of the template context: who attended, the speaker lines, the chat, the
//! huddle line and the line above the transcript. Every string a person said passes through
//! `inline_markdown`, because the call is data and must not become Markdown structure.

use lifefs_core::{
    FallbackReason, HuddleHealth, SlackHuddle, SpeakerNaming, Transcript, TranscriptionSource,
};
use serde::Serialize;

use crate::model::{LibraryTitle, NoteModel};
use crate::note_path::UNTITLED_CALL;
use crate::text::{inline_markdown, offset_label};

/// The owner's title, else the calendar event's, else the call app's, else a generated one, else
/// a placeholder.
pub(crate) fn note_title(note: &NoteModel) -> &str {
    let (user, generated) = match &note.library_title {
        LibraryTitle::FromCapture => (None, None),
        LibraryTitle::Generated(title) => (None, Some(title.as_str())),
        LibraryTitle::User(title) => (Some(title.as_str()), None),
    };
    user.or_else(|| {
        note.calendar_match
            .event
            .as_ref()
            .and_then(|event| event.title.as_deref())
    })
    .or(note.transcript.title.as_deref())
    .or(generated)
    .unwrap_or(UNTITLED_CALL)
}

/// The name a transcript speaker goes by: the settings name for the local user, else the label.
fn speaker_name<'a>(note: &'a NoteModel, speaker: &'a str) -> &'a str {
    if note.transcript.my_speaker.as_deref() == Some(speaker) {
        note.my_name.as_deref().unwrap_or(speaker)
    } else {
        speaker
    }
}

/// The people who joined: the call app's list, else everyone who spoke or wrote in the chat, plus
/// the local user. Invitees who never joined are left out.
pub(crate) fn attendees(note: &NoteModel) -> Vec<String> {
    let transcript = &note.transcript;
    let mut names: Vec<String> = Vec::new();
    let mut add = |name: &str| {
        if !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
    };
    if transcript.attendees.is_empty() {
        let people = transcript
            .segments
            .iter()
            .map(|segment| segment.speaker.as_str())
            .chain(
                transcript
                    .chat_messages
                    .iter()
                    .map(|message| message.sender.as_str()),
            )
            .chain(transcript.my_speaker.as_deref());
        for speaker in people {
            add(speaker_name(note, speaker));
        }
    } else {
        for attendee in &transcript.attendees {
            add(&attendee.name);
        }
    }
    names
}

/// Everyone the matched calendar event invites, whether or not they joined.
pub(crate) fn invited(note: &NoteModel) -> Vec<String> {
    note.calendar_match
        .event
        .iter()
        .flat_map(|event| event.invited_names.iter().cloned())
        .collect()
}

pub(crate) fn duration_min(transcript: &Transcript) -> i64 {
    transcript.duration().as_secs().max(0).saturating_add(59) / 60
}

#[derive(Serialize)]
pub(crate) struct SegmentView {
    /// The block id suffix, `^s<id>`, that citations link to.
    id: usize,
    at: String,
    speaker: String,
    text: String,
}

#[derive(Serialize)]
pub(crate) struct ChatMessageView {
    at: String,
    sender: String,
    text: String,
}

pub(crate) fn segment_views(note: &NoteModel) -> Vec<SegmentView> {
    note.transcript
        .segments
        .iter()
        .enumerate()
        .map(|(index, segment)| SegmentView {
            id: index + 1,
            at: offset_label(segment.start_s),
            speaker: inline_markdown(speaker_name(note, &segment.speaker)),
            text: inline_markdown(&segment.text),
        })
        .collect()
}

pub(crate) fn chat_message_views(note: &NoteModel) -> Vec<ChatMessageView> {
    let started_at = note.transcript.started_at;
    note.transcript
        .chat_messages
        .iter()
        .map(|message| ChatMessageView {
            at: offset_label(message.sent_at.duration_since(started_at).as_secs_f64()),
            sender: inline_markdown(speaker_name(note, &message.sender)),
            text: inline_markdown(&message.text),
        })
        .collect()
}

#[derive(Serialize)]
pub(crate) struct HuddleView {
    /// "#team-review in Acme", or the DM's names.
    place: String,
    duration: String,
    /// Set when the captions were not read in full.
    captions_warning: Option<&'static str>,
}

pub(crate) fn huddle_view(transcript: &Transcript, huddle: &SlackHuddle) -> HuddleView {
    // A DM's channel field holds the other people's names, so it has whitespace.
    let place = if huddle.channel.contains(char::is_whitespace) {
        format!("DM with {} in {}", huddle.channel, huddle.workspace)
    } else {
        format!("#{} in {}", huddle.channel, huddle.workspace)
    };
    let captions_warning = match huddle.health {
        HuddleHealth::Healthy | HuddleHealth::Untested => None,
        HuddleHealth::Degraded => Some("read in part; some lines or names may be missing"),
        HuddleHealth::CaptionsOff => Some("off for part of the huddle"),
        HuddleHealth::Broken => Some("could not be read for part of the huddle"),
    };
    HuddleView {
        place: inline_markdown(&place),
        duration: format!("{} min", duration_min(transcript)),
        captions_warning,
    }
}

/// Whether caption lines remain, so caption fixes still apply.
pub(crate) fn has_caption_lines(source: &TranscriptionSource) -> bool {
    match source {
        TranscriptionSource::Captions
        | TranscriptionSource::Pending { .. }
        | TranscriptionSource::CaptionsKept { .. } => true,
        TranscriptionSource::Speech {
            has_caption_lines, ..
        } => *has_caption_lines,
    }
}

/// The line above the transcript: where its lines came from and why, when not all captions.
pub(crate) fn transcription_line(note: &NoteModel) -> Option<String> {
    match &note.transcription {
        TranscriptionSource::Captions => None,
        TranscriptionSource::Pending { provider_label, .. } => Some(format!(
            "These lines are the captions. A transcript from the call audio by {provider_label} replaces them once the audio uploads."
        )),
        TranscriptionSource::CaptionsKept {
            provider_label,
            error,
            ..
        } => Some(format!(
            "These lines are the captions: the call audio got no transcript from {provider_label} ({error})."
        )),
        TranscriptionSource::Speech {
            provider_label,
            reason,
            speech_min,
            has_caption_lines,
            ..
        } => {
            let why = reason_sentence(*reason);
            let source = if *has_caption_lines {
                format!(
                    "{speech_min:.0} minutes of this transcript come from the call audio, transcribed by {provider_label} since {why}. The rest are the captions."
                )
            } else {
                format!("Transcribed from the call audio by {provider_label}, since {why}.")
            };
            let numbering = match note.transcript.speaker_naming {
                SpeakerNaming::Diarized => {
                    " Speakers the captions could not name are numbered within each 5-minute part."
                }
                SpeakerNaming::Real | SpeakerNaming::MeVsThem => "",
            };
            Some(format!("{source}{numbering}"))
        }
    }
}

fn reason_sentence(reason: FallbackReason) -> &'static str {
    match reason {
        FallbackReason::Empty => "the captions were empty",
        FallbackReason::TooFew => "the captions had almost no lines",
        FallbackReason::Failed => "the captions failed",
        FallbackReason::Sparse => "the captions missed speech",
        FallbackReason::OtherLanguage => "the captions were in another language",
        FallbackReason::NonEnglishSpeech => "the call was partly not in English",
        FallbackReason::Garbled => "the captions were garbled",
        FallbackReason::Forced => "a reprocess asked for it",
    }
}
