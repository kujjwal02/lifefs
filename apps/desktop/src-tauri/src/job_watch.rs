//! Announces jobs that failed, with a click that opens the inspector on the job. Extraction
//! failures are left to the summary-failed alert of the note watcher, which already names them.

use std::collections::BTreeSet;

use lifefs_core::{ClosedSet as _, JobKind};
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::notifications::{self, NoteAlert};
use crate::server::{FailedJob, ServerClient};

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
                .filter(|job| !announced.contains(&job.id) && job.kind != JobKind::Extract)
                .cloned()
                .collect(),
        };
        let announced = failed.iter().map(|job| job.id).collect();
        (Self::Watching { announced }, fresh)
    }
}

fn alert(job: &FailedJob) -> NoteAlert {
    NoteAlert {
        title: "Job failed".to_owned(),
        body: format!(
            "The {} step of job {} failed. Choose Retry failed jobs in the lifefs menu to retry it.",
            job.kind.as_str(),
            job.id
        ),
        click_target: notifications::job_target(job.id),
    }
}

/// One poll: announces the new failures and returns the next watch.
pub async fn announce_failed_jobs(
    app: &AppHandle,
    server: &ServerClient,
    watch: JobWatch,
) -> JobWatch {
    let failed = match server.failed_jobs().await {
        Ok(failed) => failed,
        Err(error) => {
            crate::log::debug(error.kind(), "failed jobs did not load");
            return watch;
        }
    };
    crate::job_retry::show_count(app, &failed);
    let (next, fresh) = watch.step(&failed);
    if app.state::<DesktopState>().notifies_note_ready() {
        for job in &fresh {
            notifications::send(app, alert(job)).await.ok();
        }
    }
    next
}
