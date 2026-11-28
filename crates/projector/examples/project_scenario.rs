//! Live-test driver for the projector. Reads a scenario JSON, then either prints the rendered
//! note or writes it into a notes folder, keeping the ownership state in a JSON file between runs.
//!
//! ```text
//! project_scenario render <scenario.json>
//! project_scenario write <scenario.json> <notes-folder> <state.json> [keep|overwrite]
//! ```
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use lifefs_core::{MeetingId, Transcript, TranscriptionSource};
use lifefs_projector::{
    ActionItem, CalendarEvent, CalendarMatch, CaptionFix, Citation, Commitment, CommitmentStrength,
    Decision, EditPolicy, ExtractedNotes, Extraction, LibraryTitle, NoteModel, NoteOwnership,
    NoteTemplate, OpenQuestion, OwnershipUpdate, WriteScope, project_note, render_note,
};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
struct Scenario {
    legacy_meeting_id: i64,
    my_name: Option<String>,
    transcript: Transcript,
    calendar_match: StoredCalendarMatch,
    notes: Option<StoredNotes>,
    extraction_provider: Option<String>,
}

#[derive(Deserialize)]
struct StoredCalendarMatch {
    event: Option<StoredEvent>,
}

#[derive(Deserialize)]
struct StoredEvent {
    title: Option<String>,
    invited: Vec<String>,
}

#[derive(Deserialize)]
struct StoredCitation {
    segment_id: u32,
    start_s: f64,
}

#[derive(Deserialize)]
struct StoredNotes {
    summary: String,
    decisions: Vec<StoredDecision>,
    action_items: Vec<StoredAction>,
    open_questions: Vec<StoredQuestion>,
    my_commitments: Vec<StoredCommitment>,
    caption_fixes: Vec<StoredFix>,
}

#[derive(Deserialize)]
struct StoredDecision {
    decision: String,
    citations: Vec<StoredCitation>,
}

#[derive(Deserialize)]
struct StoredAction {
    task: String,
    owner: Option<String>,
    due: Option<String>,
    citations: Vec<StoredCitation>,
}

#[derive(Deserialize)]
struct StoredQuestion {
    question: String,
    citations: Vec<StoredCitation>,
}

#[derive(Deserialize)]
struct StoredCommitment {
    task: String,
    recipient: Option<String>,
    due: Option<String>,
    strength: String,
    citations: Vec<StoredCitation>,
}

#[derive(Deserialize)]
struct StoredFix {
    heard: String,
    likely: String,
    is_unsure: bool,
    citations: Vec<StoredCitation>,
}

fn citations(stored: Vec<StoredCitation>) -> Vec<Citation> {
    stored
        .into_iter()
        .map(|citation| Citation {
            segment_id: citation.segment_id,
            start_s: citation.start_s,
        })
        .collect()
}

fn strength(name: &str) -> Result<CommitmentStrength> {
    Ok(match name {
        "committed" => CommitmentStrength::Committed,
        "hedged" => CommitmentStrength::Hedged,
        "aspirational" => CommitmentStrength::Aspirational,
        other => bail!("strength {other:?}: valid options: committed, hedged, aspirational"),
    })
}

fn extracted(stored: StoredNotes) -> Result<ExtractedNotes> {
    Ok(ExtractedNotes {
        summary: stored.summary,
        decisions: stored
            .decisions
            .into_iter()
            .map(|item| Decision {
                decision: item.decision,
                citations: citations(item.citations),
            })
            .collect(),
        action_items: stored
            .action_items
            .into_iter()
            .map(|item| ActionItem {
                task: item.task,
                owner: item.owner,
                due: item.due,
                citations: citations(item.citations),
            })
            .collect(),
        open_questions: stored
            .open_questions
            .into_iter()
            .map(|item| OpenQuestion {
                question: item.question,
                citations: citations(item.citations),
            })
            .collect(),
        my_commitments: stored
            .my_commitments
            .into_iter()
            .map(|item| {
                Ok(Commitment {
                    strength: strength(&item.strength)?,
                    task: item.task,
                    recipient: item.recipient,
                    due: item.due,
                    citations: citations(item.citations),
                })
            })
            .collect::<Result<_>>()?,
        caption_fixes: stored
            .caption_fixes
            .into_iter()
            .map(|item| CaptionFix {
                heard: item.heard,
                likely: item.likely,
                is_unsure: item.is_unsure,
                citations: citations(item.citations),
            })
            .collect(),
    })
}

fn model(path: &Path, as_imported: bool) -> Result<NoteModel> {
    let scenario: Scenario = serde_json::from_slice(&std::fs::read(path)?)?;
    let extraction = match (scenario.notes, scenario.extraction_provider) {
        (Some(notes), Some(provider_label)) => Extraction::Complete {
            notes: extracted(notes)?,
            provider_label,
        },
        _ => Extraction::Partial,
    };
    Ok(NoteModel {
        meeting_id: MeetingId::mint(),
        legacy_meeting_id: as_imported.then_some(scenario.legacy_meeting_id),
        transcript: scenario.transcript,
        calendar_match: CalendarMatch {
            event: scenario.calendar_match.event.map(|event| CalendarEvent {
                title: event.title,
                invited_names: event.invited,
            }),
        },
        extraction,
        my_name: scenario.my_name,
        time_zone: TimeZone::get("Asia/Kolkata")?,
        recording: None,
        transcription: TranscriptionSource::Captions,
        library_title: LibraryTitle::FromCapture,
        owner_notes_markdown: String::new(),
        template: NoteTemplate::BuiltIn,
    })
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    meeting_id: Option<MeetingId>,
    note_path: Option<PathBuf>,
    known_note_sha256s: BTreeSet<String>,
    section_sha256s: BTreeMap<String, String>,
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scenario = args.get(1).context("scenario path")?;
    match args.first().map(String::as_str) {
        Some("render") => {
            let note = model(Path::new(scenario), true)?;
            write!(
                std::io::stdout(),
                "{}",
                render_note(&note, Timestamp::now())?
            )?;
        }
        Some("write") => {
            let folder = args.get(2).context("notes folder")?;
            let state_path = args.get(3).context("state file")?;
            let policy = match args.get(4).map(String::as_str) {
                None | Some("keep") => EditPolicy::Keep,
                Some("overwrite") => EditPolicy::Overwrite,
                Some(other) => bail!("policy {other:?}: valid options: keep, overwrite"),
            };
            write(
                Path::new(scenario),
                Path::new(folder),
                Path::new(state_path),
                policy,
            )?;
        }
        other => bail!("mode {other:?}: valid options: render, write"),
    }
    Ok(())
}

fn write(scenario: &Path, folder: &Path, state_path: &Path, policy: EditPolicy) -> Result<()> {
    let mut state: State = match std::fs::read(state_path) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(_) => State::default(),
    };
    let mut note = model(scenario, true)?;
    // The meeting keeps its id across runs, as the store would.
    note.meeting_id = *state.meeting_id.get_or_insert(note.meeting_id);
    let ownership = NoteOwnership {
        note_path: state.note_path.clone(),
        known_note_sha256s: state.known_note_sha256s.clone(),
        section_sha256s: state.section_sha256s.clone(),
        paths_held_by_other_notes: std::collections::BTreeSet::new(),
    };
    let projection = project_note(
        folder,
        &note,
        &ownership,
        WriteScope::WholeNote,
        policy,
        Timestamp::now(),
    )?;
    match projection.ownership_update {
        OwnershipUpdate::WholeNote {
            note_sha256,
            section_sha256s,
        } => {
            state.known_note_sha256s.insert(note_sha256);
            state.section_sha256s = section_sha256s;
        }
        OwnershipUpdate::OneSection {
            name,
            section_sha256,
        } => {
            state
                .section_sha256s
                .insert(name.to_owned(), section_sha256);
        }
    }
    state.note_path = Some(projection.note_path.clone());
    std::fs::write(state_path, serde_json::to_vec_pretty(&state)?)?;
    writeln!(
        std::io::stdout(),
        "{:?} {}",
        projection.outcome,
        projection.note_path.display()
    )?;
    Ok(())
}
