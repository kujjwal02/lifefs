//! The Recent notes submenu: a submenu per meeting with its failure or its next try, Open note,
//! Retry for a failed job, and Overwrite my edits for a note the owner's edits refused
//! (meeting-capture `crates/app/src/tray.rs:709-769` at 9ea7e3a).

use jiff::Timestamp;
use lifefs_core::JobKind;

use super::{
    Feed, MenuEntry, NOTE_TITLE_CHARS, NoteRow, TrayAction, TrayState, action, overwrite_rows,
    shorten, text,
};
use crate::job_retry::cause_of;
use crate::server::FailedJob;
use crate::server_replies::{JobView, JobViewFailureCause, JobViewFailureKind};

/// A job in `failed`, from the server's last answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedJobRow {
    job_id: i64,
    meeting_id: String,
    step: JobKind,
    cause: FailureCause,
    /// `EditsRefused` keeps the job out of the failure row and the Retry failed count.
    failure_cause: JobViewFailureCause,
}

impl FailedJobRow {
    pub(super) fn of(job: &FailedJob) -> Self {
        Self {
            job_id: job.id,
            meeting_id: job.meeting_id.clone(),
            step: job.kind,
            cause: FailureCause::of(job.failure_kind),
            failure_cause: cause_of(job),
        }
    }
}

/// Why a job failed, as the server sorts its failures. The failure's own message stays on the
/// server: it may quote content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureCause {
    /// A fault that may pass, after every retry was spent.
    RetriesSpent,
    NeedsYou,
    NeedsFix,
    Unsorted,
}

impl FailureCause {
    const fn of(kind: Option<JobViewFailureKind>) -> Self {
        match kind {
            Some(JobViewFailureKind::Transient) => Self::RetriesSpent,
            Some(JobViewFailureKind::NeedsUser) => Self::NeedsYou,
            Some(JobViewFailureKind::NeedsCodeFix) => Self::NeedsFix,
            None => Self::Unsorted,
        }
    }
}

/// A job in `waiting_retry`, and when the server runs it again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingJobRow {
    meeting_id: String,
    step: JobKind,
    due_at: Timestamp,
}

impl WaitingJobRow {
    #[must_use]
    pub fn of(job: &JobView) -> Self {
        Self {
            meeting_id: job.meeting_id.clone(),
            step: job.kind,
            due_at: job.due_at,
        }
    }
}

impl TrayState {
    /// Shows the server's waiting jobs: each one's next try in its meeting's submenu. A failed
    /// read keeps the last answer.
    pub fn show_waiting_jobs(&mut self, waiting: Vec<WaitingJobRow>) {
        self.waiting_jobs = waiting;
    }
}

/// The Recent notes submenu's rows: one submenu per meeting, then Open notes folder.
pub(super) fn note_entries(state: &TrayState) -> Vec<MenuEntry> {
    let mut entries = match &state.notes {
        Feed::Loading => vec![MenuEntry::Status(text::LOADING.to_owned())],
        Feed::Failed(failure) => vec![MenuEntry::Status(text::failure_text(
            *failure,
            state.own_server,
        ))],
        Feed::Read(rows) if rows.is_empty() => vec![MenuEntry::Status(text::NO_NOTES.to_owned())],
        Feed::Read(rows) => rows.iter().map(|row| meeting_entry(state, row)).collect(),
    };
    entries.push(MenuEntry::Separator);
    entries.push(action(
        text::OPEN_NOTES_FOLDER,
        TrayAction::OpenNotesFolder,
        None,
    ));
    entries
}

/// A meeting's submenu: its newest failed job's step and cause, or its waiting job's next try,
/// then Open note, then Retry for the failed job, then Overwrite my edits when the owner's edits
/// refused the newest render. The server lists failed jobs newest first.
fn meeting_entry(state: &TrayState, row: &NoteRow) -> MenuEntry {
    let meeting_id = row.meeting_id.as_str();
    let failed = state
        .failed_jobs
        .iter()
        .find(|job| job.meeting_id == meeting_id);
    let waiting = state
        .waiting_jobs
        .iter()
        .find(|job| job.meeting_id == meeting_id);
    let mut entries = Vec::new();
    // A render the owner's edits refused is no failure: the old note is intact, and the submenu
    // title says "Not updated: you edited it". So only a faulted job shows a failure row, as only
    // it is announced by `job_watch`. Retry stays: it works once the edits are undone.
    let failure_shown = failed.filter(|job| job.failure_cause == JobViewFailureCause::Fault);
    if let Some(job) = failure_shown {
        entries.push(MenuEntry::Status(text::job_failed(job.step, job.cause)));
    }
    if let Some(job) = waiting {
        entries.push(MenuEntry::Status(text::job_waiting(
            job.step,
            &state.time_zone.clock(job.due_at),
        )));
    }
    entries.push(action(
        text::OPEN_NOTE,
        TrayAction::OpenMeeting(row.meeting_id.clone()),
        None,
    ));
    if let Some(job) = failed {
        entries.push(action(
            text::RETRY,
            TrayAction::RetryJob { job_id: job.job_id },
            None,
        ));
    }
    let overwrite = state.edit_overwrite(&row.meeting_id);
    entries.extend(overwrite_rows::overwrite_entries(row, overwrite));
    MenuEntry::Submenu {
        text: text::note_row(
            &shorten(&row.title, NOTE_TITLE_CHARS),
            overwrite_rows::shown_progress(row.progress, overwrite),
        ),
        entries,
    }
}

/// Retry failed, so every faulted job is retried in 2 clicks, without the inspector. Its count
/// leaves out the renders the owner's edits refused, which `job_retry` does not retry.
pub(super) fn retry_failed_entry(state: &TrayState) -> Option<MenuEntry> {
    let faulted = state
        .failed_jobs
        .iter()
        .filter(|job| job.failure_cause == JobViewFailureCause::Fault)
        .count();
    let count = u32::try_from(faulted).unwrap_or(u32::MAX);
    (count > 0).then(|| MenuEntry::Action {
        text: text::retry_failed(count),
        action: TrayAction::RetryFailedJobs,
        accelerator: None,
    })
}
