//! Polls the server for what the menu bar shows without the popover open: a notification when a
//! note is written or its summary fails, the record glyph while a call is live, and the pause
//! item's label. It keeps only which notes it has announced; the server holds the rest.

use std::collections::BTreeSet;
use std::time::Duration;

use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::job_watch::{self, JobWatch};
use crate::notifications::{self, NoteAlert};
use crate::server::{NoteState, RecentNote, ServerClient, SourceConnection};
use crate::tray;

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
            body: format!("{title}: the note has the transcript. Retry from the menu bar."),
            click_target: meeting_id,
        },
        Announcement::NoteFailed { meeting_id } => NoteAlert {
            title: "Note failed".to_owned(),
            body: format!("{title}: no note was written. Retry from the menu bar."),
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
        watch = announce_notes(&app, &server, watch).await;
        jobs = job_watch::announce_failed_jobs(&app, &server, jobs).await;
        refresh_menu_bar(&app, &server).await;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn announce_notes(app: &AppHandle, server: &ServerClient, watch: NoteWatch) -> NoteWatch {
    let notes = match server.recent_notes(RECENT_NOTE_COUNT).await {
        Ok(notes) => notes,
        Err(error) => {
            crate::log::debug(error.kind(), "recent notes did not load");
            return watch;
        }
    };
    let (next, fresh) = watch.step(&notes);
    if app.state::<DesktopState>().notifies_note_ready() {
        for (found, title) in fresh {
            // A failed submission is logged inside `send`; the next note still tries.
            notifications::send(app, alert(found, title)).await.ok();
        }
    }
    next
}

async fn refresh_menu_bar(app: &AppHandle, server: &ServerClient) {
    if let Ok(calls) = server.live_calls().await {
        tray::show_recording(app, !calls.is_empty());
    }
    if let Ok(sources) = server.sources_health().await {
        let is_all_paused = !sources.is_empty()
            && sources
                .iter()
                .all(|source| source.connection == SourceConnection::Paused);
        tray::show_pause_label(app, is_all_paused);
    }
}
