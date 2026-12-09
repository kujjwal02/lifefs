//! Polls the server for what the menu bar shows, with one `GET /tray/summary` per poll: a
//! notification when a note is written or its summary fails, and the menu's recent notes,
//! sources, Google accounts, jobs and pause item. The live calls in the same answer go to
//! `live_calls` for the call row and the capture, and the server's time zone to `shown_zone`.
//! Each part of the answer can fail alone: it fails its own menu section and skips its own
//! announcements. This loop keeps only what it has announced and warned about; the server holds
//! the rest.

use std::collections::BTreeSet;
use std::time::Instant;

use jiff::Timestamp;
use tauri::{AppHandle, Manager as _};
use tokio::sync::Notify;

use crate::DesktopState;
use crate::job_watch::{self, JobWatch};
use crate::live_calls::LiveCallsFailure;
use crate::main_view_ids::MeetingId;
use crate::notifications::{self, NoteAlert};
use crate::server::{
    CallMeeting, NoteProgress, RecentCalls, RecentNote, ServerClient, ServerMenuRows, TraySummary,
};
use crate::shown_zone::ZoneRead;
use crate::tray::model::{Feed, NoteRow, ReadFailure};
use crate::tray::{self, Rebuild};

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

/// The wake for a poll now. Managed state, so menu actions, the capture and the poll share it.
#[derive(Debug, Default)]
pub struct PollWake {
    wake: Notify,
}

/// What the poll keeps from one read to the next.
struct PollMemory {
    notes: NoteWatch,
    jobs: JobWatch,
    zone: ZoneRead,
    /// The recent calls whose meeting id was not a UUID at the last answered read, so each is
    /// logged once, not at every poll.
    warned_meeting_calls: BTreeSet<String>,
}

/// Polls at the `server_pace` interval, or at once when woken, until the app quits. `zone_read` is
/// how the cached zone read at start. One task does every read, so reads never overlap. The
/// permission rows have their own slower loop in `menu_reads`.
pub async fn run(app: AppHandle, zone_read: ZoneRead) {
    let mut memory = PollMemory {
        notes: NoteWatch::Unprimed,
        jobs: JobWatch::Unprimed,
        zone: zone_read,
        warned_meeting_calls: BTreeSet::new(),
    };
    loop {
        let read_at = Instant::now();
        memory = poll(&app, memory).await;
        let wake = app.state::<PollWake>();
        tokio::select! {
            () = crate::server_pace::wait_for_next_read(&app, read_at) => {}
            () = wake.wake.notified() => {}
        }
    }
}

/// Asks the poll to read the server and the outbox now and redraw the menu, after a menu action
/// or a new capture session changed them. A stopped call leaves the menu and the capture at once.
/// A wake during a read is kept, so one more read follows it.
pub fn read_soon(app: &AppHandle) {
    app.state::<PollWake>().wake.notify_one();
}

/// One read of the tray summary, shown everywhere it goes. A failed read keeps what was announced
/// and the cached zone. A failed part keeps what its own part announced or cached, and fails only
/// its own menu section.
async fn poll(app: &AppHandle, memory: PollMemory) -> PollMemory {
    let sent_at = Timestamp::now();
    let server = app.state::<DesktopState>().server();
    let (live_calls, server_rows) = match server.tray_summary(RECENT_NOTE_COUNT).await {
        Ok(TraySummary { live_calls, menu }) => (
            live_calls.map_err(LiveCallsFailure::Part),
            menu.map_err(|error| {
                crate::log::debug(error.kind(), "the tray summary's menu parts did not parse");
                ReadFailure::of(&error)
            }),
        ),
        Err(error) => {
            crate::log::debug(error.kind(), "the tray summary did not load");
            let failure = ReadFailure::of(&error);
            (Err(LiveCallsFailure::Reply(error)), Err(failure))
        }
    };
    // First, so the capture hears a call the server ended before the other rows redraw.
    crate::live_calls::show(app, sent_at, live_calls);
    let rows = match server_rows {
        Ok(rows) => rows,
        Err(failure) => {
            refresh_menu(app, Err(failure), &[]).await;
            return memory;
        }
    };
    log_failed_parts(&rows);
    let zone = match &rows.time_zone_in_effect {
        Ok(name) => crate::shown_zone::follow(app, name, &memory.zone),
        Err(_) => memory.zone,
    };
    let notes = match &rows.recent {
        Ok(recent) => announce_notes(app, &recent.notes, memory.notes).await,
        Err(_) => memory.notes,
    };
    let jobs = match &rows.failed_jobs {
        Ok(failed) => job_watch::announce_failed_jobs(app, failed, memory.jobs).await,
        Err(_) => memory.jobs,
    };
    let (meetings, warned_meeting_calls) = match &rows.recent {
        Ok(recent) => call_meetings(recent, &memory.warned_meeting_calls),
        Err(_) => (Vec::new(), memory.warned_meeting_calls),
    };
    refresh_menu(app, Ok(&rows), &meetings).await;
    PollMemory {
        notes,
        jobs,
        zone,
        warned_meeting_calls,
    }
}

/// One debug line per part the server could not read, with its kind.
fn log_failed_parts(rows: &ServerMenuRows) {
    let parts = [
        ("settings", rows.time_zone_in_effect.as_ref().err()),
        ("recent_calls", rows.recent.as_ref().err()),
        ("failed_jobs", rows.failed_jobs.as_ref().err()),
        ("waiting_retry_jobs", rows.waiting_retry_jobs.as_ref().err()),
        ("sources", rows.sources.as_ref().err()),
        ("google", rows.google.as_ref().err()),
    ];
    for (part, failure) in parts {
        if let Some(failure) = failure {
            crate::log::debug(
                failure.kind(),
                &format!("the server could not read the tray summary's {part} part"),
            );
        }
    }
}

/// Reads the token files again after the user or the app's server wrote them, wakes the
/// drainer, and redraws the menu from the new server.
pub fn reconnect(app: &AppHandle) {
    if reconnect_now(app).is_some() {
        read_soon(app);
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

async fn announce_notes(app: &AppHandle, notes: &[RecentNote], watch: NoteWatch) -> NoteWatch {
    let (next, fresh) = watch.step(notes);
    if app.state::<DesktopState>().notifies_note_ready() {
        for (found, title) in fresh {
            // A failed submission is logged inside `send`; the next note still tries.
            notifications::send(app, alert(found, title)).await.ok();
        }
    }
    next
}

/// Each recent call's meeting, for its Recent calls row, and the calls whose meeting id is not a
/// UUID. Only a call that was not in `warned` is logged, so a bad id is logged once.
fn call_meetings(
    recent: &RecentCalls,
    warned: &BTreeSet<String>,
) -> (Vec<(String, MeetingId)>, BTreeSet<String>) {
    let mut invalid = BTreeSet::new();
    let meetings = recent
        .meetings
        .iter()
        .filter_map(|listed| {
            let meeting = call_meeting(listed);
            if meeting.is_none() {
                invalid.insert(listed.call_id.clone());
            }
            meeting
        })
        .collect();
    if invalid.iter().any(|call_id| !warned.contains(call_id)) {
        crate::log::warn(
            "tray.call_meeting_id_invalid",
            "the server sent a recent call whose meeting id is not a UUID",
        );
    }
    (meetings, invalid)
}

/// Redraws the menu's notes, call meetings, sources, Google, job and local rows from one summary
/// read. On a failed read the notes, sources and calendar accounts show the failure, and the
/// other server rows keep the last answer: an ended call keeps a meeting it was shown with. A
/// failed part does the same for its own rows only.
async fn refresh_menu(
    app: &AppHandle,
    server_rows: Result<&ServerMenuRows, ReadFailure>,
    meetings: &[(String, MeetingId)],
) {
    let (sources, notes) = match server_rows {
        Ok(rows) => (
            Feed::of_part(&rows.sources, |sources| {
                sources
                    .iter()
                    .map(|health| (health.source, health.connection))
                    .collect()
            }),
            Feed::of_part(&rows.recent, |recent| {
                recent.notes.iter().cloned().filter_map(note_row).collect()
            }),
        ),
        Err(failure) => (Feed::Failed(failure), Feed::Failed(failure)),
    };
    let uploads = crate::uploads::status(app)
        .await
        .map_or(Feed::Failed(ReadFailure::OutboxUnreadable), Feed::Read);
    tray::update(app, Rebuild::WhenChanged, |state| {
        state.sources = sources;
        state.show_notes(notes);
        state.show_call_meetings(meetings);
        state.uploads = uploads;
    });
    tray::menu_reads::refresh(app, server_rows);
    crate::pause_menu::refresh(app).await;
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
/// `None` when the meeting id is not a UUID; the caller logs it once.
fn call_meeting(listed: &CallMeeting) -> Option<(String, MeetingId)> {
    let meeting_id = MeetingId::try_from(listed.meeting_id.clone()).ok()?;
    Some((listed.call_id.clone(), meeting_id))
}
