//! Polls the server for what the menu bar shows: a notification when a note is written or its
//! summary fails, and the menu's recent notes, sources and pause item. The call status row comes
//! from `live_calls`, which owns that read. Each poll also reads the server's time zone for
//! `shown_zone`. This loop keeps only which notes it has announced; the server holds the rest.

use std::collections::BTreeSet;
use std::time::Duration;

use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::job_watch::{self, JobWatch};
use crate::main_view_ids::MeetingId;
use crate::notifications::{self, NoteAlert};
use crate::server::{
    CallMeeting, NoteProgress, RecentCalls, RecentNote, ServerClient, ServerError,
};
use crate::shown_zone::ZoneRead;
use crate::tray::model::{Feed, NoteRow, ReadFailure};
use crate::tray::{self, Rebuild};

const POLL_INTERVAL: Duration = Duration::from_secs(10);
const RECENT_NOTE_COUNT: u8 = 5;
/// Reading the permissions starts a short-lived copy of the app, so the menu's permission rows
/// are read every sixth poll (a minute) rather than every poll.
const POLLS_PER_PERMISSION_READ: u32 = 6;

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
    EditsBlockNote { meeting_id: String },
}

fn announcement(note: &RecentNote) -> Option<Announcement> {
    let meeting_id = note.meeting_id.clone();
    match note.note {
        NoteProgress::Ready => Some(Announcement::NoteReady { meeting_id }),
        NoteProgress::SummaryFailed => Some(Announcement::SummaryFailed { meeting_id }),
        NoteProgress::NoteFailed => Some(Announcement::NoteFailed { meeting_id }),
        NoteProgress::EditsBlockNote => Some(Announcement::EditsBlockNote { meeting_id }),
        NoteProgress::Writing | NoteProgress::TooShort | NoteProgress::Cancelled => None,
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
            body: format!(
                "{title}: the note has the transcript. Choose Retry failed jobs in the lifefs menu to retry it."
            ),
            click_target: meeting_id,
        },
        Announcement::NoteFailed { meeting_id } => NoteAlert {
            title: "Note failed".to_owned(),
            body: format!(
                "{title}: no note was written. Choose Retry failed jobs in the lifefs menu to retry it."
            ),
            click_target: meeting_id,
        },
        Announcement::EditsBlockNote { meeting_id } => NoteAlert {
            title: "Note not updated".to_owned(),
            body: format!(
                "{title}: your edits changed the sections lifefs writes. Undo your edits, then choose Retry under the note in Recent notes in the lifefs menu. Or choose Overwrite my edits there."
            ),
            click_target: meeting_id,
        },
    }
}

/// Polls until the app quits. `zone_read` is how the cached zone read at start.
pub async fn run(app: AppHandle, mut zone_read: ZoneRead) {
    let mut watch = NoteWatch::Unprimed;
    let mut jobs = JobWatch::Unprimed;
    let mut polls_since_read: u32 = 0;
    loop {
        if polls_since_read == 0 {
            tray::menu_reads::show_permissions(&app).await;
        }
        polls_since_read = (polls_since_read + 1) % POLLS_PER_PERMISSION_READ;
        let server = app.state::<DesktopState>().server();
        zone_read = crate::shown_zone::refresh(&app, &server, zone_read).await;
        let recent = server.recent_calls(RECENT_NOTE_COUNT).await;
        watch = announce_notes(&app, &recent, watch).await;
        jobs = job_watch::announce_failed_jobs(&app, &server, &recent, jobs).await;
        refresh_menu(&app, &server, recent).await;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Reads the server and the outbox once and redraws the menu, after a menu action changed them.
/// The live calls are read again too, so a stopped call leaves the menu and the capture at once.
pub async fn refresh(app: &AppHandle) {
    crate::live_calls::read_soon(app);
    let server = app.state::<DesktopState>().server();
    let recent = server.recent_calls(RECENT_NOTE_COUNT).await;
    refresh_menu(app, &server, recent).await;
}

/// Reads the token files again after the user or the app's server wrote them, wakes the
/// drainer, and redraws the menu from the new server.
pub async fn reconnect(app: &AppHandle) {
    if reconnect_now(app).is_some() {
        refresh(app).await;
    }
}

/// Builds the server client again from the token files, and wakes the drainer, which may be
/// paused on a token the user has since fixed. The caller redraws the menu.
/// `None` when the client could not be built; the failure is logged.
pub fn reconnect_now(app: &AppHandle) -> Option<ServerClient> {
    match app.state::<DesktopState>().reconnect() {
        Ok(server) => {
            crate::uploads::wake_drainer(app);
            Some(server)
        }
        Err(error) => {
            crate::log::warn(
                "server.reconnect_failed",
                &format!("could not build the server client: {error}"),
            );
            None
        }
    }
}

async fn announce_notes(
    app: &AppHandle,
    recent: &Result<RecentCalls, ServerError>,
    watch: NoteWatch,
) -> NoteWatch {
    let notes = match recent {
        Ok(recent) => &recent.notes,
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
    recent: Result<RecentCalls, ServerError>,
) {
    let sources = feed(server.sources_health().await, |listed| {
        listed
            .into_iter()
            .map(|health| (health.source, health.connection))
            .collect()
    });
    let (notes, meetings) = match recent {
        Ok(recent) => (
            Feed::Read(recent.notes.into_iter().filter_map(note_row).collect()),
            recent
                .meetings
                .into_iter()
                .filter_map(call_meeting)
                .collect(),
        ),
        // An ended call keeps a meeting it was shown with, so a failed read changes no row.
        Err(error) => (Feed::Failed(ReadFailure::of(&error)), Vec::new()),
    };
    let uploads = crate::uploads::status(app)
        .await
        .map_or(Feed::Failed(ReadFailure::OutboxUnreadable), Feed::Read);
    tray::update(app, Rebuild::WhenChanged, |state| {
        state.sources = sources;
        state.notes = notes;
        state.show_call_meetings(&meetings);
        state.uploads = uploads;
    });
    tray::menu_reads::refresh(app, server).await;
    crate::pause_menu::refresh(app).await;
}

/// A server read as the menu shows it: the reply through `row`, or why it failed.
fn feed<T, R>(read: Result<T, ServerError>, row: impl FnOnce(T) -> R) -> Feed<R> {
    match read {
        Ok(reply) => Feed::Read(row(reply)),
        Err(error) => Feed::Failed(ReadFailure::of(&error)),
    }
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
    Some(NoteRow {
        meeting_id,
        title: note.title,
        progress: note.note,
    })
}

/// A call and its meeting, for the call's Recent calls row. The meeting id is checked here, once,
/// so the row opens a valid view.
fn call_meeting(listed: CallMeeting) -> Option<(String, MeetingId)> {
    let Ok(meeting_id) = MeetingId::try_from(listed.meeting_id) else {
        crate::log::warn(
            "tray.call_meeting_id_invalid",
            "the server sent a recent call whose meeting id is not a UUID",
        );
        return None;
    };
    Some((listed.call_id, meeting_id))
}
