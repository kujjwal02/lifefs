//! Announces jobs that failed, with a click that opens the inspector on the job. Extraction
//! failures are left to the summary-failed alert of the note watcher, which already names them.
//! So is a job whose `failure_cause` is `edits_refused`: the note watcher announces it as "Note
//! not updated", and the old note is intact, so it is no failure.

use std::collections::BTreeSet;

use lifefs_core::JobKind;
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::job_retry::cause_of;
use crate::notifications::{self, NoteAlert};
use crate::server::FailedJob;
use crate::server_replies::JobViewFailureCause;

/// Which failed jobs have been announced. `Unprimed` until the first answer, so a start does not
/// announce every job that failed before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobWatch {
    Unprimed,
    Watching { announced: BTreeSet<i64> },
}

impl JobWatch {
    /// The next watch and the jobs to announce now. Only jobs still failed are kept, so a retried
    /// job that fails again announces again.
    #[must_use]
    pub fn step(self, failed: &[FailedJob]) -> (Self, Vec<FailedJob>) {
        let fresh = match &self {
            Self::Unprimed => Vec::new(),
            Self::Watching { announced } => failed
                .iter()
                .filter(|job| !announced.contains(&job.id) && !is_announced_by_notes(job))
                .cloned()
                .collect(),
        };
        let announced = failed.iter().map(|job| job.id).collect();
        (Self::Watching { announced }, fresh)
    }
}

/// Whether the note watcher already announces the job's failure.
const fn is_announced_by_notes(job: &FailedJob) -> bool {
    match cause_of(job) {
        JobViewFailureCause::EditsRefused => true,
        JobViewFailureCause::Fault => match job.kind {
            JobKind::Extract => true,
            JobKind::Transcribe
            | JobKind::MatchCalendar
            | JobKind::RenderNote
            | JobKind::EchoPass
            | JobKind::CaptionCheck => false,
        },
    }
}

fn alert(job: &FailedJob) -> NoteAlert {
    NoteAlert {
        title: format!("{} failed", crate::tray::model::step_name(job.kind)),
        body: "Choose Retry failed jobs in the lifefs menu to retry it.".to_owned(),
        click_target: notifications::job_target(job.id),
    }
}

/// One poll: shows the Retry failed count and announces the new failures, then returns the next
/// watch. Each job's own `failure_cause` says whether the owner's edits refused it, so a refusal
/// is never announced as a failure, whichever meeting it belongs to.
pub async fn announce_failed_jobs(
    app: &AppHandle,
    failed: &[FailedJob],
    watch: JobWatch,
) -> JobWatch {
    crate::job_retry::show_count(app, failed);
    let (next, fresh) = watch.step(failed);
    if app.state::<DesktopState>().notifies_note_ready() {
        for job in &fresh {
            notifications::send(app, alert(job)).await.ok();
        }
    }
    next
}
