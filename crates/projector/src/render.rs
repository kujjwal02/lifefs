//! Renders a meeting note to a string with the built-in template, or the owner's own. The write
//! module puts it on disk.

use jiff::Timestamp;

use crate::error::ProjectorError;
use crate::frontmatter;
use crate::model::{Extraction, NoteModel, NoteTemplate};
use crate::notes_view::{notes_view, recording_view};
use crate::text::{inline_markdown, owner_markdown};
use crate::views::{
    attendees, chat_message_views, has_caption_lines, huddle_view, note_title, segment_views,
    transcription_line,
};

const BUILT_IN_TEMPLATE: &str = include_str!("note.md.j2");

/// The whole note: frontmatter, then one marked block per section. `now` fills `updated`.
///
/// # Errors
///
/// Returns `ProjectorError::Template` when the template fails and `ProjectorError::Frontmatter`
/// when the YAML cannot be written.
pub fn render_note(note: &NoteModel, now: Timestamp) -> Result<String, ProjectorError> {
    let transcript = &note.transcript;
    let started_at = transcript.started_at.to_zoned(note.time_zone.clone());
    let notes = match &note.extraction {
        Extraction::Complete { notes, .. } => Some(notes_view(notes)),
        Extraction::Partial => None,
    };
    let recording = note.recording.as_ref().map(recording_view);

    let mut environment = minijinja::Environment::new();
    environment.set_syntax(
        minijinja::syntax::SyntaxConfig::builder()
            .trim_blocks(true)
            .lstrip_blocks(true)
            .keep_trailing_newline(true)
            .build()?,
    );
    let template = match &note.template {
        NoteTemplate::BuiltIn => BUILT_IN_TEMPLATE,
        NoteTemplate::Owner(template) => template,
    };
    environment.add_template("note.md", template)?;
    let rendered = environment
        .get_template("note.md")?
        .render(minijinja::context! {
            frontmatter => frontmatter::yaml(note, now)?,
            title => inline_markdown(note_title(note)),
            when => started_at.strftime("%Y-%m-%d %H:%M %Z").to_string(),
            huddle => minijinja::value::Serde(transcript.slack_huddle.as_ref().map(|huddle| huddle_view(transcript, huddle))),
            meeting_url => transcript.meeting_url.as_deref(),
            attendees => attendees(note).iter().map(|name| inline_markdown(name)).collect::<Vec<_>>(),
            recording => minijinja::value::Serde(&recording),
            owner_notes => owner_markdown(&note.owner_notes_markdown),
            segments => minijinja::value::Serde(segment_views(note)),
            notes => minijinja::value::Serde(&notes),
            chat_messages => minijinja::value::Serde(chat_message_views(note)),
            transcription => transcription_line(note),
            shows_caption_fixes => has_caption_lines(&note.transcription),
        })?;
    Ok(rendered)
}
