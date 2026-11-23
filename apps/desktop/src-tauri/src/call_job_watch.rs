//! Tells the owner when a call job starts to wait on them: a missing device token, a server
//! with no Deepgram key, an unreadable settings file, or a language that needs the multilingual
//! model. One notification per action, once per job and action, and a click opens Settings on
//! the Local models pane, where the job's row offers Try again. The announced waits are kept in
//! the queue file, so an app start does not announce a wait again.

use std::collections::BTreeSet;
use std::time::Duration;

use lifefs_desktop_jobs::{AnnouncedWait, DesktopJob, ListedJob, ListedState, OwnerAction};
use tauri::AppHandle;

use crate::call_jobs;
use crate::notifications::{self, NoteAlert};

/// The job host retries a waiting job on its own clock; ten seconds is soon enough to tell.
const POLL_INTERVAL: Duration = Duration::from_secs(10);

/// The waits that have been announced, by job and action. A wait stays here while the job
/// waits on that action, or runs again after a requeue, so a requeue that fails the same way
/// does not announce twice. A job that comes back waiting on another action is announced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerWaitWatch {
    announced: BTreeSet<AnnouncedWait>,
    /// Announced waits whose notification did not reach the system. This run of the app does
    /// not send them again; they are not stored, so the next app start does.
    unsent: BTreeSet<AnnouncedWait>,
}

impl OwnerWaitWatch {
    /// The next watch and the actions to announce now. A job that waits at the app's start is
    /// announced unless an earlier run of the app announced it: nothing else tells the owner
    /// that transcription stopped.
    #[must_use]
    pub fn step(self, jobs: &[ListedJob]) -> (Self, BTreeSet<AnnouncedWait>) {
        let mut fresh = BTreeSet::new();
        let mut announced = BTreeSet::new();
        for job in jobs {
            match call_jobs::owner_action_of(&job.state) {
                Some(action) => {
                    let wait = (job.job_id, action);
                    if !self.announced.contains(&wait) {
                        fresh.insert(wait);
                    }
                    announced.insert(wait);
                }
                None if is_between_runs(&job.state) => announced.extend(
                    self.announced
                        .iter()
                        .filter(|(job_id, _)| *job_id == job.job_id)
                        .copied(),
                ),
                None => {}
            }
        }
        let unsent = self.unsent.intersection(&announced).copied().collect();
        (Self { announced, unsent }, fresh)
    }

    /// Marks the fresh waits of `action` as not sent.
    fn mark_unsent(&mut self, action: OwnerAction, fresh: &BTreeSet<AnnouncedWait>) {
        self.unsent.extend(
            fresh
                .iter()
                .filter(|(_, fresh_action)| *fresh_action == action),
        );
    }

    /// The waits the queue file keeps for the next app start.
    fn stored(&self) -> BTreeSet<AnnouncedWait> {
        self.announced.difference(&self.unsent).copied().collect()
    }
}

/// Queued, running or waiting for a retry: on its way back to the wait, or out of it.
const fn is_between_runs(listed: &ListedState) -> bool {
    match listed {
        ListedState::Readable(
            DesktopJob::Queued { .. }
            | DesktopJob::Running { .. }
            | DesktopJob::WaitingRetry { .. },
        ) => true,
        ListedState::Readable(
            DesktopJob::AwaitingOwner { .. } | DesktopJob::Done { .. } | DesktopJob::Failed { .. },
        )
        | ListedState::Unreadable => false,
    }
}

fn alert(action: OwnerAction) -> NoteAlert {
    let text = call_jobs::owner_text(action);
    NoteAlert {
        title: text.title.to_owned(),
        body: text.instruction.to_owned(),
        click_target: notifications::LOCAL_MODELS_ALERT_ID.to_owned(),
    }
}

/// Whether the last poll read the queue, so a lasting read failure logs once when it starts
/// and once when it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueueRead {
    Reading,
    Failing,
}

/// The waits earlier runs of the app announced. A queue that does not read gives none, so a
/// wait is announced again rather than never.
async fn earlier_waits(app: &AppHandle) -> OwnerWaitWatch {
    let reader = app.clone();
    match tauri::async_runtime::spawn_blocking(move || call_jobs::announced_waits(&reader)).await {
        Ok(Ok(announced)) => OwnerWaitWatch {
            announced,
            unsent: BTreeSet::new(),
        },
        Ok(Err(error)) => {
            crate::log::warn(
                error.kind(),
                "the announced owner waits did not read; a wait may be announced again",
            );
            OwnerWaitWatch::default()
        }
        Err(_) => {
            log_panicked();
            OwnerWaitWatch::default()
        }
    }
}

/// Stores the announced waits when they changed.
async fn keep_waits(app: &AppHandle, before: &OwnerWaitWatch, after: &OwnerWaitWatch) {
    let announced = after.stored();
    if before.stored() == announced {
        return;
    }
    let writer = app.clone();
    let kept = tauri::async_runtime::spawn_blocking(move || {
        call_jobs::keep_announced_waits(&writer, &announced)
    })
    .await;
    match kept {
        Ok(Ok(())) => {}
        Ok(Err(error)) => crate::log::warn(
            error.kind(),
            "the announced owner waits were not stored; the next app start may announce them again",
        ),
        Err(_) => log_panicked(),
    }
}

fn log_panicked() {
    crate::log::error("jobs.owner_watch_panicked", "the owner watch panicked");
}

/// Sends a notification for each new wait, stores the announced waits and returns the next
/// watch.
async fn announce(app: &AppHandle, watch: OwnerWaitWatch, jobs: &[ListedJob]) -> OwnerWaitWatch {
    let (mut next, fresh) = watch.clone().step(jobs);
    let actions: BTreeSet<OwnerAction> = fresh.iter().map(|(_, action)| *action).collect();
    for action in actions {
        if let Err(error) = notifications::send(app, alert(action)).await {
            crate::log::warn(error.kind(), "an owner wait was not announced");
            next.mark_unsent(action, &fresh);
        }
    }
    keep_waits(app, &watch, &next).await;
    next
}

/// Polls the job queue until the app quits.
pub async fn run(app: AppHandle) {
    let mut watch = earlier_waits(&app).await;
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
