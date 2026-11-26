//! Tells the owner when a call job starts to wait on them: a missing device token, a server
//! with no Deepgram key, an unreadable settings file, or a language that needs the multilingual
//! model. It also tells them when a job finished without speakers because the speaker models
//! did not read, and when a job failed. One notification per alert, once per job and alert,
//! and a click opens Setup, which lists the job and its Try again. The announced alerts are kept
//! in the queue file, so an app start does not announce one again.
//!
//! A job keeps its announced alerts until it is done. The archive sweep moves a job that failed
//! in its archive step from Failed through Queued and Running back to Failed once an hour, and a
//! failure the owner requeues may come back the same way; neither announces the same failure of
//! the same call again.

use std::collections::BTreeSet;
use std::time::Duration;

use lifefs_desktop_jobs::{AnnouncedAlert, DesktopJob, ListedJob, ListedState, OwnerAlert};
use tauri::AppHandle;

use crate::call_jobs;
use crate::notifications::{self, NoteAlert};

/// The job host retries a waiting job on its own clock; ten seconds is soon enough to tell.
const POLL_INTERVAL: Duration = Duration::from_secs(10);

/// The alerts that have been announced, by job and alert. An alert stays here until its job is
/// done, so a job that fails or waits the same way again does not announce twice. A job that
/// comes back with another alert is announced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerAlertWatch {
    announced: BTreeSet<AnnouncedAlert>,
    /// Announced alerts whose notification did not reach the system. This run of the app does
    /// not send them again; they are not stored, so the next app start does.
    unsent: BTreeSet<AnnouncedAlert>,
}

impl OwnerAlertWatch {
    /// The next watch and the alerts to announce now. A job that holds an alert at the app's
    /// start is announced unless an earlier run of the app announced it: nothing else tells the
    /// owner that transcription stopped or lost its speakers.
    #[must_use]
    pub fn step(self, jobs: &[ListedJob]) -> (Self, BTreeSet<AnnouncedAlert>) {
        let mut fresh = BTreeSet::new();
        let mut announced = BTreeSet::new();
        for job in jobs {
            if let Some(alert) = call_jobs::owner_alert_of(&job.state) {
                let held = (job.job_id, alert);
                if !self.announced.contains(&held) {
                    fresh.insert(held);
                }
                announced.insert(held);
            }
            if keeps_announced(&job.state) {
                announced.extend(
                    self.announced
                        .iter()
                        .filter(|(job_id, _)| *job_id == job.job_id)
                        .copied(),
                );
            }
        }
        let unsent = self.unsent.intersection(&announced).copied().collect();
        (Self { announced, unsent }, fresh)
    }

    /// Marks the fresh alerts of `alert` as not sent.
    fn mark_unsent(&mut self, alert: OwnerAlert, fresh: &BTreeSet<AnnouncedAlert>) {
        self.unsent.extend(
            fresh
                .iter()
                .filter(|(_, fresh_alert)| *fresh_alert == alert),
        );
    }

    /// The alerts the queue file keeps for the next app start.
    fn stored(&self) -> BTreeSet<AnnouncedAlert> {
        self.announced.difference(&self.unsent).copied().collect()
    }
}

/// Every state but done: the job may come back to an alert it held. A done job keeps only the
/// alert it holds now.
const fn keeps_announced(listed: &ListedState) -> bool {
    match listed {
        ListedState::Readable(
            DesktopJob::Queued { .. }
            | DesktopJob::Running { .. }
            | DesktopJob::WaitingRetry { .. }
            | DesktopJob::AwaitingOwner { .. }
            | DesktopJob::Failed { .. },
        )
        | ListedState::Unreadable => true,
        ListedState::Readable(DesktopJob::Done { .. }) => false,
    }
}

fn note(alert: OwnerAlert) -> NoteAlert {
    let text = call_jobs::owner_alert_text(alert);
    NoteAlert {
        title: text.title.to_owned(),
        body: text.instruction.to_owned(),
        click_target: notifications::CALL_JOB_ALERT_ID.to_owned(),
    }
}

/// Whether the last poll read the queue, so a lasting read failure logs once when it starts
/// and once when it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueueRead {
    Reading,
    Failing,
}

/// The alerts earlier runs of the app announced. A queue that does not read gives none, so an
/// alert is announced again rather than never.
async fn earlier_alerts(app: &AppHandle) -> OwnerAlertWatch {
    let reader = app.clone();
    match tauri::async_runtime::spawn_blocking(move || call_jobs::announced_alerts(&reader)).await {
        Ok(Ok(announced)) => OwnerAlertWatch {
            announced,
            unsent: BTreeSet::new(),
        },
        Ok(Err(error)) => {
            crate::log::warn(
                error.kind(),
                "the announced owner alerts did not read; an alert may be announced again",
            );
            OwnerAlertWatch::default()
        }
        Err(_) => {
            log_panicked();
            OwnerAlertWatch::default()
        }
    }
}

/// Stores the announced alerts when they changed.
async fn keep_alerts(app: &AppHandle, before: &OwnerAlertWatch, after: &OwnerAlertWatch) {
    let announced = after.stored();
    if before.stored() == announced {
        return;
    }
    let writer = app.clone();
    let kept = tauri::async_runtime::spawn_blocking(move || {
        call_jobs::keep_announced_alerts(&writer, &announced)
    })
    .await;
    match kept {
        Ok(Ok(())) => {}
        Ok(Err(error)) => crate::log::warn(
            error.kind(),
            "the announced owner alerts were not stored; the next app start may announce them again",
        ),
        Err(_) => log_panicked(),
    }
}

fn log_panicked() {
    crate::log::error("jobs.owner_watch_panicked", "the owner watch panicked");
}

/// Sends a notification for each new alert, stores the announced alerts and returns the next
/// watch.
async fn announce(app: &AppHandle, watch: OwnerAlertWatch, jobs: &[ListedJob]) -> OwnerAlertWatch {
    let (mut next, fresh) = watch.clone().step(jobs);
    let alerts: BTreeSet<OwnerAlert> = fresh.iter().map(|(_, alert)| *alert).collect();
    for alert in alerts {
        if let Err(error) = notifications::send(app, note(alert)).await {
            crate::log::warn(error.kind(), "an owner alert was not announced");
            next.mark_unsent(alert, &fresh);
        }
    }
    keep_alerts(app, &watch, &next).await;
    next
}

/// Polls the job queue until the app quits.
pub async fn run(app: AppHandle) {
    let mut watch = earlier_alerts(&app).await;
    let mut queue_read = QueueRead::Reading;
    loop {
        let reader = app.clone();
        match tauri::async_runtime::spawn_blocking(move || call_jobs::listed_jobs(&reader)).await {
            Ok(Ok(jobs)) => {
                if queue_read == QueueRead::Failing {
                    tracing::info!("the job queue reads again for the owner watch");
                }
                queue_read = QueueRead::Reading;
                watch = announce(&app, watch, &jobs).await;
            }
            Ok(Err(error)) => {
                if queue_read == QueueRead::Reading {
                    crate::log::warn(
                        error.kind(),
                        "the job queue did not read; no owner alert is sent until it does",
                    );
                }
                queue_read = QueueRead::Failing;
            }
            Err(_) => log_panicked(),
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
