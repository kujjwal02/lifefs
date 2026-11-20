//! Polls the server for what the menu bar shows: a notification when a note is written or its
//! summary fails, and the menu's call status, recent notes, sources and pause item. It keeps only
//! which notes it has announced; the server holds the rest.

use std::collections::BTreeSet;
use std::time::Duration;

use lifefs_permissions::Permission;
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::call_stop::StopTarget;
use crate::job_watch::{self, JobWatch};
use crate::main_view_ids::MeetingId;
use crate::notifications::{self, NoteAlert};
use crate::permission_rows;
use crate::server::{NoteProgress, RecentNote, ServerClient, ServerError};
use crate::server_replies::{CallStatus, CallView};
use crate::tray::model::{CallNow, CallPhase, Feed, LiveCallRow, NoteRow, ReadFailure};
use crate::tray::{self, Rebuild};

const POLL_INTERVAL: Duration = Duration::from_secs(10);
const RECENT_NOTE_COUNT: u8 = 5;
/// Reading a permission starts a short-lived copy of the app, so Screen Recording is read every
/// sixth poll (a minute) rather than every poll.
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
}

fn announcement(note: &RecentNote) -> Option<Announcement> {
    let meeting_id = note.meeting_id.clone();
    match note.note {
        NoteProgress::Ready => Some(Announcement::NoteReady { meeting_id }),
        NoteProgress::SummaryFailed => Some(Announcement::SummaryFailed { meeting_id }),
        NoteProgress::NoteFailed => Some(Announcement::NoteFailed { meeting_id }),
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
                "{title}: the note has the transcript. Choose Inspector in the lifefs menu to retry it."
            ),
            click_target: meeting_id,
        },
        Announcement::NoteFailed { meeting_id } => NoteAlert {
            title: "Note failed".to_owned(),
            body: format!(
                "{title}: no note was written. Choose Inspector in the lifefs menu to retry it."
            ),
            click_target: meeting_id,
        },
    }
}

/// Polls until the app quits.
pub async fn run(app: AppHandle) {
    let mut watch = NoteWatch::Unprimed;
    let mut jobs = JobWatch::Unprimed;
    let mut polls_since_read: u32 = 0;
    loop {
        if polls_since_read == 0 {
            show_screen_recording(&app).await;
        }
        polls_since_read = (polls_since_read + 1) % POLLS_PER_PERMISSION_READ;
        let server = app.state::<DesktopState>().server();
        let notes = server.recent_notes(RECENT_NOTE_COUNT).await;
        watch = announce_notes(&app, &notes, watch).await;
        jobs = job_watch::announce_failed_jobs(&app, &server, jobs).await;
        refresh_menu(&app, &server, notes).await;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Shows a refused Screen Recording in the menu: without it a call records no video and nothing
/// else says so.
async fn show_screen_recording(app: &AppHandle) {
    let answer = permission_rows::answer(app, Permission::ScreenRecording).await;
    tray::update(app, Rebuild::WhenChanged, |state| {
        state.screen_recording = answer;
    });
}

/// Reads the server and the outbox once and redraws the menu, after a menu action changed them.
pub async fn refresh(app: &AppHandle) {
    let server = app.state::<DesktopState>().server();
    let notes = server.recent_notes(RECENT_NOTE_COUNT).await;
    refresh_menu(app, &server, notes).await;
}

/// Reads the token file and the server address again after the user fixed them, wakes the
/// drainer, and redraws the menu from the new server.
pub async fn reconnect(app: &AppHandle) {
    if reconnect_now(app).is_some() {
        refresh(app).await;
    }
}

/// Builds the server client again from the token files and `LIFEFS_SERVER_URL`, and wakes the
/// drainer, which may be paused on a token the user has since fixed. The caller redraws the menu.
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
                &format!("could not build the server client from LIFEFS_SERVER_URL: {error}"),
            );
            None
        }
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
    let call = feed(server.live_calls().await, |calls| {
        CallNow::of(calls.into_iter().filter_map(live_call_row).collect())
    });
    let sources = feed(server.sources_health().await, |listed| {
        listed
            .into_iter()
            .map(|health| (health.source, health.connection))
            .collect()
    });
    let notes = feed(notes, |notes| {
        notes.into_iter().filter_map(note_row).collect()
    });
    let uploads = crate::uploads::status(app)
        .await
        .map_or(Feed::Failed(ReadFailure::OutboxUnreadable), Feed::Read);
    tray::update(app, Rebuild::WhenChanged, |state| {
        state.show_calls(call);
        state.sources = sources;
        state.notes = notes;
        state.uploads = uploads;
    });
    crate::pause_menu::refresh(app).await;
}

/// A server read as the menu shows it: the reply through `row`, or why it failed.
fn feed<T, R>(read: Result<T, ServerError>, row: impl FnOnce(T) -> R) -> Feed<R> {
    match read {
        Ok(reply) => Feed::Read(row(reply)),
        Err(error) => Feed::Failed(match error {
            ServerError::Transport(_) => ReadFailure::ServerUnreachable,
            ServerError::Status(_) => ReadFailure::ServerFailed,
            ServerError::Reply(_) => ReadFailure::ServerReplyUnknown,
            ServerError::NoToken => ReadFailure::NoToken,
            ServerError::TokenFileExposed => ReadFailure::TokenFileExposed,
            ServerError::Refused(_) => ReadFailure::TokenRefused,
        }),
    }
}

/// `None` for an ended call: the live list holds none, so one there is a server fault.
fn live_call_row(call: CallView) -> Option<LiveCallRow> {
    let phase = match call.status {
        CallStatus::Detected { .. } => CallPhase::Detected,
        CallStatus::Recording { .. } => CallPhase::Recording,
        CallStatus::Paused { .. } => CallPhase::Paused,
        CallStatus::Ended { .. } => {
            crate::log::warn(
                "tray.live_call_ended",
                "the server listed an ended call among the live calls",
            );
            return None;
        }
    };
    Some(LiveCallRow {
        phase,
        title: call.title,
        started_at: call.started_at,
        stop: StopTarget {
            call_id: call.id,
            source: call.source,
            session_ids: call.session_ids,
        },
    })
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
