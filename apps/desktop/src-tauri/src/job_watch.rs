//! Announces jobs that failed, with a click that opens the inspector on the job. Extraction
//! failures are left to the summary-failed alert of the note watcher, which already names them.
//! So is a render the owner's edits refused: the note watcher announces it as "Note not
//! updated", and the old note is intact, so it is no failure.

use std::collections::BTreeSet;

use lifefs_core::JobKind;
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::notifications::{self, NoteAlert};
use crate::server::{FailedJob, NoteProgress, RecentNote};

/// Which failed jobs have been announced. `Unprimed` until the first answer, so a start does not
/// announce every job that failed before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobWatch {
    Unprimed,
    Watching { announced: BTreeSet<i64> },
}

impl JobWatch {
    /// The next watch and the jobs to announce now. Only jobs still failed are kept, so a retried
    /// job that fails again announces again. `edits_blocked` holds the meetings whose newest
    /// render the owner's edits refused.
    #[must_use]
    pub fn step(
        self,
        failed: &[FailedJob],
        edits_blocked: &BTreeSet<String>,
    ) -> (Self, Vec<FailedJob>) {
        let fresh = match &self {
            Self::Unprimed => Vec::new(),
            Self::Watching { announced } => failed
                .iter()
                .filter(|job| {
                    !announced.contains(&job.id) && !is_announced_by_notes(job, edits_blocked)
                })
                .cloned()
                .collect(),
        };
        let announced = failed.iter().map(|job| job.id).collect();
        (Self::Watching { announced }, fresh)
    }
}

/// Whether the note watcher already announces the job's failure.
fn is_announced_by_notes(job: &FailedJob, edits_blocked: &BTreeSet<String>) -> bool {
    match job.kind {
        JobKind::Extract => true,
        JobKind::RenderNote => edits_blocked.contains(&job.meeting_id),
        JobKind::Transcribe
        | JobKind::MatchCalendar
        | JobKind::EchoPass
        | JobKind::CaptionCheck => false,
    }
}

/// The meetings whose note the owner's edits held back.
fn edits_blocked(notes: &[RecentNote]) -> BTreeSet<String> {
    notes
        .iter()
        .filter(|note| note.note == NoteProgress::EditsBlockNote)
        .map(|note| note.meeting_id.clone())
        .collect()
}

fn alert(job: &FailedJob) -> NoteAlert {
    NoteAlert {
        title: format!("{} failed", crate::tray::model::step_name(job.kind)),
        body: "Choose Retry failed jobs in the lifefs menu to retry it.".to_owned(),
        click_target: notifications::job_target(job.id),
    }
}

/// One poll: announces the new failures and returns the next watch. `failed` and `notes` come
/// from one tray summary, which the server reads in one snapshot. So a render the owner's edits
/// refused shows as `EditsBlockNote` in the same answer that lists its failed job, and is never
/// announced as a failure.
pub async fn announce_failed_jobs(
    app: &AppHandle,
    failed: &[FailedJob],
    notes: &[RecentNote],
    watch: JobWatch,
) -> JobWatch {
    crate::job_retry::show_count(app, failed);
    let (next, fresh) = watch.step(failed, &edits_blocked(notes));
    if app.state::<DesktopState>().notifies_note_ready() {
        for job in &fresh {
            notifications::send(app, alert(job)).await.ok();
        }
    }
    next
}
