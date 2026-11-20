//! Tells the owner when a call job starts to wait on them: a missing device token, a server
//! with no Deepgram key, an unreadable settings file, or a language that needs the multilingual
//! model. One notification per action, once per job and action, and a click opens Settings on the Speech
//! pane, where the job's row offers Try again.

use std::collections::BTreeSet;
use std::time::Duration;

use lifefs_desktop_jobs::{DesktopJob, ListedJob, ListedState};
use tauri::AppHandle;

use crate::call_jobs::{self, CallJobOwnerAction};
use crate::notifications::{self, NoteAlert};

/// The job host retries a waiting job on its own clock; ten seconds is soon enough to tell.
const POLL_INTERVAL: Duration = Duration::from_secs(10);

/// The waits that have been announced, by job and action. A wait stays here while the job
/// waits on that action, or runs again after a requeue, so a requeue that fails the same way
/// does not announce twice. A job that comes back waiting on another action is announced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerWaitWatch {
    announced: BTreeSet<(i64, CallJobOwnerAction)>,
}

impl OwnerWaitWatch {
    /// The next watch and the actions to announce now. Jobs that wait at the app's start are
    /// announced too: nothing else tells the owner that transcription stopped.
    #[must_use]
    pub fn step(self, jobs: &[ListedJob]) -> (Self, BTreeSet<CallJobOwnerAction>) {
        let mut fresh = BTreeSet::new();
        let mut announced = BTreeSet::new();
        for job in jobs {
            match call_jobs::owner_action_of(&job.state) {
                Some(action) => {
                    let wait = (job.job_id, action);
                    if !self.announced.contains(&wait) {
                        fresh.insert(action);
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
        (Self { announced }, fresh)
    }
}

/// Queued or running: on its way back to the wait, or out of it.
const fn is_between_runs(listed: &ListedState) -> bool {
    match listed {
        ListedState::Readable(DesktopJob::Queued { .. } | DesktopJob::Running { .. }) => true,
        ListedState::Readable(
            DesktopJob::WaitingRetry { .. }
            | DesktopJob::AwaitingOwner { .. }
            | DesktopJob::Done { .. }
            | DesktopJob::Failed { .. },
        )
        | ListedState::Unreadable => false,
    }
}

fn alert(action: CallJobOwnerAction) -> NoteAlert {
    let (title, body) = match action {
        CallJobOwnerAction::PairDevice => (
            "Pair this Mac to transcribe calls",
            "A call waits for the device token. Pair this Mac, then choose Try again.",
        ),
        CallJobOwnerAction::SetServerKey => (
            "Transcription waits for the server",
            "The server has no working Deepgram key. Set the key on the server, then choose Try again.",
        ),
        CallJobOwnerAction::FixSettingsFile => (
            "Transcription waits for the settings file",
            "The lifefs settings file does not read. Choose Try again to write it from the app's settings.",
        ),
        CallJobOwnerAction::InstallMultilingualModel => (
            "Install the speech model",
            "This call's language needs the multilingual speech model. Install it, quit lifefs from the menu bar and open it again, then choose Try again.",
        ),
    };
    NoteAlert {
        title: title.to_owned(),
        body: body.to_owned(),
        click_target: notifications::SPEECH_SETTINGS_ALERT_ID.to_owned(),
    }
}

/// Whether the last poll read the queue, so a lasting read failure logs once when it starts
/// and once when it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueueRead {
    Reading,
    Failing,
}

/// Polls the job queue until the app quits.
pub async fn run(app: AppHandle) {
    let mut watch = OwnerWaitWatch::default();
    let mut queue_read = QueueRead::Reading;
    loop {
        let reader = app.clone();
        match tauri::async_runtime::spawn_blocking(move || call_jobs::listed_jobs(&reader)).await {
            Ok(Ok(jobs)) => {
                if queue_read == QueueRead::Failing {
                    tracing::info!("the job queue reads again for the owner watch");
                }
                queue_read = QueueRead::Reading;
                let (next, fresh) = watch.step(&jobs);
                watch = next;
                for action in fresh {
                    notifications::send(&app, alert(action)).await.ok();
                }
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
            Err(_) => crate::log::error("jobs.owner_watch_panicked", "the owner watch panicked"),
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
