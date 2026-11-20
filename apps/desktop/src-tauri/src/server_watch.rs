//! Polls the server for what the menu bar shows: a notification when a note is written or its
//! summary fails, and the menu's call status, recent notes, sources and pause item. It keeps only
//! which notes it has announced; the server holds the rest.

use std::collections::BTreeSet;
use std::time::Duration;

use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::job_watch::{self, JobWatch};
use crate::main_view_ids::MeetingId;
use crate::notifications::{self, NoteAlert};
use crate::server::{LiveCallStatus, NoteState, RecentNote, ServerClient, ServerError};
use crate::tray::model::{CallNow, CallPhase, Feed, LiveCallRow, NoteProgress, NoteRow};
use crate::tray::{self, Rebuild};

const POLL_INTERVAL: Duration = Duration::from_secs(10);
const RECENT_NOTE_COUNT: u8 = 5;

/// Which note states have been announced. `Unprimed` until the first answer, so a start does not
/// announce every note that was already written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteWatch {
    Unprimed,
    Watching { announced: BTreeSet<Announcement> },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Announcement {
    NoteReady { meeting_id: String },
    SummaryFailed { meeting_id: String },
    NoteFailed { meeting_id: String },
}

fn announcement(note: &RecentNote) -> Option<Announcement> {
    let meeting_id = note.meeting_id.clone();
    match note.note {
        NoteState::Ready { .. } => Some(Announcement::NoteReady { meeting_id }),
        NoteState::SummaryFailed { .. } => Some(Announcement::SummaryFailed { meeting_id }),
        NoteState::NoteFailed { .. } => Some(Announcement::NoteFailed { meeting_id }),
        NoteState::Writing | NoteState::TooShort => None,
    }
}

impl NoteWatch {
    /// The next watch and the notes to announce now. Only notes still in `notes` are kept, so
    /// the set stays as small as the list.
    #[must_use]
    pub fn step(self, notes: &[RecentNote]) -> (Self, Vec<(Announcement, String)>) {
        let current: Vec<(Announcement, String)> = notes
            .iter()
            .filter_map(|note| announcement(note).map(|found| (found, note.title.clone())))
            .collect();
        let fresh = match &self {
            Self::Unprimed => Vec::new(),
            Self::Watching { announced } => current
                .iter()
                .filter(|(found, _)| !announced.contains(found))
                .cloned()
                .collect(),
        };
        let announced = current.into_iter().map(|(found, _)| found).collect();
        (Self::Watching { announced }, fresh)
    }
}

fn alert(found: Announcement, title: String) -> NoteAlert {
    match found {
        Announcement::NoteReady { meeting_id } => NoteAlert {
            title: "Note ready".to_owned(),
            body: title,
            click_target: meeting_id,
        },
        Announcement::SummaryFailed { meeting_id } => NoteAlert {
            title: "Summary failed".to_owned(),
            body: format!("{title}: the note has the transcript. Retry it in the inspector."),
            click_target: meeting_id,
        },
        Announcement::NoteFailed { meeting_id } => NoteAlert {
            title: "Note failed".to_owned(),
            body: format!("{title}: no note was written. Retry it in the inspector."),
            click_target: meeting_id,
        },
    }
}

/// Polls until the app quits.
pub async fn run(app: AppHandle) {
    let mut watch = NoteWatch::Unprimed;
    let mut jobs = JobWatch::Unprimed;
    loop {
        let server = app.state::<DesktopState>().server();
        let notes = server.recent_notes(RECENT_NOTE_COUNT).await;
        watch = announce_notes(&app, &notes, watch).await;
        jobs = job_watch::announce_failed_jobs(&app, &server, jobs).await;
        refresh_menu(&app, &server, notes).await;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn announce_notes(
    app: &AppHandle,
    notes: &Result<Vec<RecentNote>, ServerError>,
    watch: NoteWatch,
) -> NoteWatch {
    let notes = match notes {
        Ok(notes) => notes,
        Err(error) => {
            crate::log::debug(error.kind(), "recent notes did not load");
            return watch;
        }
    };
    let (next, fresh) = watch.step(notes);
    if app.state::<DesktopState>().notifies_note_ready() {
        for (found, title) in fresh {
            // A failed submission is logged inside `send`; the next note still tries.
            notifications::send(app, alert(found, title)).await.ok();
        }
    }
    next
}

async fn refresh_menu(
    app: &AppHandle,
    server: &ServerClient,
    notes: Result<Vec<RecentNote>, ServerError>,
) {
    let call = server
        .live_calls()
        .await
        .map_or(Feed::Unreachable, |calls| {
            Feed::Read(calls.into_iter().next().map_or(CallNow::Idle, |call| {
                CallNow::Live(LiveCallRow {
                    phase: match call.status {
                        LiveCallStatus::Detected { .. } => CallPhase::Detected,
                        LiveCallStatus::Recording { .. } => CallPhase::Recording,
                        LiveCallStatus::Paused { .. } => CallPhase::Paused,
                    },
                    title: call.title,
                    started_at: call.started_at,
                })
            }))
        });
    let sources = server
        .sources_health()
        .await
        .map_or(Feed::Unreachable, |listed| {
            Feed::Read(
                listed
                    .into_iter()
                    .map(|health| (health.source, health.connection))
                    .collect(),
            )
        });
    let notes = notes.map_or(Feed::Unreachable, |notes| {
        Feed::Read(notes.into_iter().filter_map(note_row).collect())
    });
    tray::update(app, Rebuild::WhenChanged, |state| {
        state.call = call;
        state.sources = sources;
        state.notes = notes;
    });
    crate::pause_menu::refresh(app);
}

/// A note's menu row. The meeting id is checked here, once, so the row opens a valid view.
fn note_row(note: RecentNote) -> Option<NoteRow> {
    let Ok(meeting_id) = MeetingId::try_from(note.meeting_id) else {
        crate::log::warn(
            "tray.note_id_invalid",
            "the server sent a recent note whose meeting id is not a UUID",
        );
        return None;
    };
    let progress = match note.note {
        NoteState::Ready { .. } => NoteProgress::Ready,
        NoteState::Writing => NoteProgress::Writing,
        NoteState::TooShort => NoteProgress::TooShort,
        NoteState::SummaryFailed { .. } => NoteProgress::SummaryFailed,
        NoteState::NoteFailed { .. } => NoteProgress::NoteFailed,
    };
    Some(NoteRow {
        meeting_id,
        title: note.title,
        progress,
    })
}
