//! The summary and recording sides of the template context. What the model wrote is escaped like
//! transcript text: it quotes the call, and the call is data.

use serde::Serialize;

use crate::model::{Citation, CommitmentStrength, ExtractedNotes, RecordingLinks};
use crate::text::{inline_markdown, offset_label};

#[derive(Serialize)]
pub(crate) struct NotesView {
    summary: String,
    decisions: Vec<ItemView>,
    action_items: Vec<ItemView>,
    open_questions: Vec<ItemView>,
    my_commitments: Vec<ItemView>,
    caption_fixes: Vec<CaptionFixView>,
}

#[derive(Serialize)]
struct CaptionFixView {
    heard: String,
    likely: String,
    is_unsure: bool,
    links: String,
}

#[derive(Serialize)]
struct ItemView {
    text: String,
    /// Citation links, each `[[#^s<id>|<time>]]`, space separated.
    links: String,
    owner: Option<String>,
    recipient: Option<String>,
    due: Option<String>,
    strength: Option<&'static str>,
}

impl ItemView {
    fn new(text: &str, citations: &[Citation]) -> Self {
        Self {
            text: inline_markdown(text),
            links: citation_links(citations),
            owner: None,
            recipient: None,
            due: None,
            strength: None,
        }
    }
}

// The template follows a task with ", for <name>" or "(due <date>)", so a closing full stop would
// land mid-line.
fn without_full_stop(task: &str) -> &str {
    task.trim_end().trim_end_matches('.')
}

/// One `[[#^s<id>|<time>]]` link per cited segment, space separated.
fn citation_links(citations: &[Citation]) -> String {
    let mut linked: Vec<u32> = Vec::new();
    let mut links = Vec::new();
    for citation in citations {
        if !linked.contains(&citation.segment_id) {
            linked.push(citation.segment_id);
            links.push(format!(
                "[[#^s{}|{}]]",
                citation.segment_id,
                offset_label(citation.start_s)
            ));
        }
    }
    links.join(" ")
}

pub(crate) fn notes_view(notes: &ExtractedNotes) -> NotesView {
    let escaped = |text: &Option<String>| text.as_deref().map(inline_markdown);
    NotesView {
        summary: inline_markdown(&notes.summary),
        decisions: notes
            .decisions
            .iter()
            .map(|item| ItemView::new(&item.decision, &item.citations))
            .collect(),
        action_items: notes
            .action_items
            .iter()
            .map(|item| ItemView {
                owner: escaped(&item.owner),
                due: escaped(&item.due),
                ..ItemView::new(without_full_stop(&item.task), &item.citations)
            })
            .collect(),
        open_questions: notes
            .open_questions
            .iter()
            .map(|item| ItemView::new(&item.question, &item.citations))
            .collect(),
        my_commitments: notes
            .my_commitments
            .iter()
            .map(|item| ItemView {
                recipient: escaped(&item.recipient),
                due: escaped(&item.due),
                strength: Some(match item.strength {
                    CommitmentStrength::Committed => "committed",
                    CommitmentStrength::Hedged => "hedged",
                    CommitmentStrength::Aspirational => "aspirational",
                }),
                ..ItemView::new(without_full_stop(&item.task), &item.citations)
            })
            .collect(),
        caption_fixes: notes
            .caption_fixes
            .iter()
            .map(|fix| CaptionFixView {
                heard: inline_markdown(&fix.heard),
                likely: inline_markdown(&fix.likely),
                is_unsure: fix.is_unsure,
                links: citation_links(&fix.citations),
            })
            .collect(),
    }
}

#[derive(Serialize)]
pub(crate) struct RecordingView {
    video_url: Option<String>,
    /// "24 min, 69 MB".
    video_length: Option<String>,
    video_is_on_drive: bool,
    video_purged_on: Option<String>,
    parts: Vec<RecordingPartView>,
    folder_url: String,
    drive_folder_url: Option<String>,
}

#[derive(Serialize)]
struct RecordingPartView {
    label: Option<String>,
    mic_url: Option<String>,
    remote_url: Option<String>,
    /// A link opens the Drive copy.
    is_on_drive: bool,
}

pub(crate) fn recording_view(recording: &RecordingLinks) -> RecordingView {
    RecordingView {
        video_url: recording.video.as_ref().map(|video| video.url.clone()),
        video_length: recording
            .video
            .as_ref()
            .and_then(|video| video.length_label.clone()),
        video_is_on_drive: recording
            .video
            .as_ref()
            .is_some_and(|video| video.is_on_drive),
        video_purged_on: recording.video_purged_on.clone(),
        parts: recording
            .parts
            .iter()
            .map(|part| RecordingPartView {
                label: part.label.clone(),
                mic_url: part.mic_url.clone(),
                remote_url: part.remote_url.clone(),
                is_on_drive: part.is_on_drive,
            })
            .collect(),
        folder_url: recording.folder_url.clone(),
        drive_folder_url: recording.drive_folder_url.clone(),
    }
}
