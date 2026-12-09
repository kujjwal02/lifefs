//! The menu's Retry failed: queues every faulted job again through `POST /jobs/{id}/retry`, the
//! retry the inspector's jobs table sends one job at a time, then shows the jobs still failed.
//! A render the owner's edits refused is left out: a retry would refuse again, and Overwrite my
//! edits is its action.

use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::server::{FailedJob, ServerClient, ServerError};
use crate::server_replies::JobViewFailureCause;
use crate::tray::{self, Rebuild};

/// Retries each faulted job once. A job another client retried meanwhile answers 409 and counts
/// as not retried; the log has the counts, and the menu row the jobs still failed.
pub async fn retry_failed(app: &AppHandle) {
    let server = app.state::<DesktopState>().server();
    let failed = match server.failed_jobs().await {
        Ok(failed) => failed,
        Err(error) => {
            crate::log::warn(
                error.kind(),
                "the failed jobs did not load, so none was retried",
            );
            return;
        }
    };
    let mut retried: u32 = 0;
    for job in failed
        .iter()
        .filter(|job| cause_of(job) == JobViewFailureCause::Fault)
    {
        match retry(&server, job).await {
            Ok(()) => retried += 1,
            Err(error) => crate::log::warn(error.kind(), "a failed job was not retried"),
        }
    }
    tracing::info!(job.count = retried, "the menu retried failed jobs");
    show_failed(app, &server).await;
}

/// Shows the count of faulted jobs in the menu. A failed read keeps the last count.
pub async fn show_failed(app: &AppHandle, server: &ServerClient) {
    if let Ok(failed) = server.failed_jobs().await {
        show_count(app, &failed);
    }
}

/// The job's `failure_cause`. A database check makes the server set one on every failed job, so
/// a job without one counts as a fault, and Retry stays offered for it.
#[must_use]
pub const fn cause_of(job: &FailedJob) -> JobViewFailureCause {
    match job.failure_cause {
        Some(cause) => cause,
        None => JobViewFailureCause::Fault,
    }
}

pub fn show_count(app: &AppHandle, failed: &[FailedJob]) {
    tray::update(app, Rebuild::WhenChanged, |state| {
        state.show_failed_jobs(failed);
    });
}

async fn retry(server: &ServerClient, job: &FailedJob) -> Result<(), ServerError> {
    let path = format!("/jobs/{}/retry", job.id);
    ServerClient::send(server.request(reqwest::Method::POST, &path)?).await?;
    Ok(())
}
