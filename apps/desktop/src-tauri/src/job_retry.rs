//! The menu's Retry failed: queues every failed job again through `POST /jobs/{id}/retry`, the
//! retry the inspector's jobs table sends one job at a time, then shows the jobs still failed.

use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::server::{FailedJob, ServerClient, ServerError};
use crate::tray::{self, Rebuild};

/// Retries each failed job once. A job another client retried meanwhile answers 409 and counts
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
    for job in &failed {
        match retry(&server, job).await {
            Ok(()) => retried += 1,
            Err(error) => crate::log::warn(error.kind(), "a failed job was not retried"),
        }
    }
    tracing::info!(job.count = retried, "the menu retried failed jobs");
    show_failed(app, &server).await;
}

/// Shows the count of failed jobs in the menu. A failed read keeps the last count.
pub async fn show_failed(app: &AppHandle, server: &ServerClient) {
    if let Ok(failed) = server.failed_jobs().await {
        show_count(app, &failed);
    }
}

pub fn show_count(app: &AppHandle, failed: &[FailedJob]) {
    let count = u32::try_from(failed.len()).unwrap_or(u32::MAX);
    tray::update(app, Rebuild::WhenChanged, |state| {
        state.show_failed_jobs(count);
    });
}

async fn retry(server: &ServerClient, job: &FailedJob) -> Result<(), ServerError> {
    let path = format!("/jobs/{}/retry", job.id);
    ServerClient::send(server.request(reqwest::Method::POST, &path)?).await?;
    Ok(())
}
