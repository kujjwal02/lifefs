//! What the orchestration hands the projector: one meeting's facts, already resolved. The
//! projector reads no store, clock or settings.

use jiff::tz::TimeZone;
use lifefs_core::{MeetingId, Transcript, TranscriptionSource};

/// Everything one note shows.
#[derive(Debug, Clone)]
pub struct NoteModel {
    pub meeting_id: MeetingId,
    /// The integer id meeting-capture gave an imported meeting. It stays in the `meeting_id` key
    /// of old notes so a rollback to mc finds them. `None` for meetings lifefs captured.
    pub legacy_meeting_id: Option<i64>,
    pub transcript: Transcript,
    pub calendar_match: CalendarMatch,
    pub extraction: Extraction,
    /// The user's name from settings. Replaces the speaker label that is the user.
    pub my_name: Option<String>,
    /// The zone the file name and the frontmatter dates use.
    pub time_zone: TimeZone,
    /// `None` when the meeting has no recording to link.
    pub recording: Option<RecordingLinks>,
    pub transcription: TranscriptionSource,
    /// The title the library gave the meeting after capture.
    pub library_title: LibraryTitle,
    /// The newest revision of the owner's own notes, as they wrote them. Blank when they wrote
    /// none or cleared them.
    pub owner_notes_markdown: String,
    pub template: NoteTemplate,
}

/// The template a note renders with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum NoteTemplate {
    /// The template built into lifefs.
    #[default]
    BuiltIn,
    /// The owner's own minijinja template text, as meeting-capture read it from `note.md.j2`.
    /// It gets the values the built-in template gets and must keep each
    /// `%% mc:begin <name> %%` and `%% mc:end <name> %%` marker pair, or the write is refused.
    Owner(String),
}

/// A title the meeting got after capture. A captured title is the transcript's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryTitle {
    /// The meeting has no title beyond the calendar event's and the call app's.
    FromCapture,
    /// A model named the untitled call. The calendar event's or call app's title wins over it.
    Generated(String),
    /// The owner typed it. It wins over every other title.
    User(String),
}

/// The event behind the call, when one matched.
#[derive(Debug, Clone, Default)]
pub struct CalendarMatch {
    pub event: Option<CalendarEvent>,
}

#[derive(Debug, Clone)]
pub struct CalendarEvent {
    /// `None` for an event with no title.
    pub title: Option<String>,
    /// Everyone the event invites, whether or not they joined.
    pub invited_names: Vec<String>,
}

/// The summary step's outcome (decision 18).
#[derive(Debug, Clone)]
pub enum Extraction {
    /// The step finished. `provider_label` is `<provider>/<model>`.
    Complete {
        notes: ExtractedNotes,
        provider_label: String,
    },
    /// The step failed or has not run. The note holds the transcript alone and carries
    /// `status: partial`.
    Partial,
}

/// Notes after the quote check. A citation names the segment that holds its quote.
#[derive(Debug, Clone, Default)]
pub struct ExtractedNotes {
    pub summary: String,
    pub decisions: Vec<Decision>,
    pub action_items: Vec<ActionItem>,
    pub open_questions: Vec<OpenQuestion>,
    pub my_commitments: Vec<Commitment>,
    pub caption_fixes: Vec<CaptionFix>,
}

#[derive(Debug, Clone)]
pub struct Citation {
    /// The transcript line's number, the `^s<n>` block id.
    pub segment_id: u32,
    pub start_s: f64,
}

#[derive(Debug, Clone)]
pub struct Decision {
    pub decision: String,
    pub citations: Vec<Citation>,
}

#[derive(Debug, Clone)]
pub struct ActionItem {
    pub task: String,
    pub owner: Option<String>,
    pub due: Option<String>,
    pub citations: Vec<Citation>,
}

#[derive(Debug, Clone)]
pub struct OpenQuestion {
    pub question: String,
    pub citations: Vec<Citation>,
}

#[derive(Debug, Clone)]
pub struct Commitment {
    pub task: String,
    pub recipient: Option<String>,
    pub due: Option<String>,
    pub strength: CommitmentStrength,
    pub citations: Vec<Citation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitmentStrength {
    Committed,
    Hedged,
    Aspirational,
}

#[derive(Debug, Clone)]
pub struct CaptionFix {
    pub heard: String,
    pub likely: String,
    pub is_unsure: bool,
    pub citations: Vec<Citation>,
}

/// Links to the call's recording, built by whoever owns the media index (decision 115). Each
/// file link is a `lifefs://call/...` link, which the app opens on the file on the Mac or on the
/// Drive stream, so a purge or a restore changes only the "(on Google Drive)" labels.
#[derive(Debug, Clone)]
pub struct RecordingLinks {
    pub video: Option<VideoLink>,
    /// The date the video was purged, in the note's zone, when it was and no copy remains.
    pub video_purged_on: Option<String>,
    pub parts: Vec<RecordingPart>,
    /// The `lifefs://call/<folder>/folder` link: the meeting page of the call.
    pub folder_url: String,
    /// The call's folder on Google Drive, once the call is archived.
    pub drive_folder_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct VideoLink {
    pub url: String,
    /// Shown in brackets, such as `24 min, 69 MB`. `None` when the size is not known.
    pub length_label: Option<String>,
    /// Only the Drive copy holds the file.
    pub is_on_drive: bool,
}

#[derive(Debug, Clone)]
pub struct RecordingPart {
    /// `Part 2`. Set only when the call has more than one part.
    pub label: Option<String>,
    pub mic_url: Option<String>,
    pub remote_url: Option<String>,
    pub is_on_drive: bool,
}
