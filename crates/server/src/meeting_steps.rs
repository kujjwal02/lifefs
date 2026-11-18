//! The step handler for the four meeting `JobKind`s (decision 34). It reads settings again for
//! every run, so a settings change reaches the next job, then hands the lease to the meeting
//! pipeline, which runs the step for the lease's kind and queues the next one (decision 33).

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use lifefs_core::{ClosedSet as _, JobKind};
use lifefs_meetings::{LeaseCheck, LeaseLost, MeetingPipeline, StepSettings, notes_folder};
use lifefs_settings::SettingsService;
use lifefs_store::Store;
use tokio_util::sync::CancellationToken;

use crate::store_port::{JobLease, ServerStore};
use crate::worker::{StepError, StepHandler, StepHandlers};

/// The kinds the meeting pipeline runs, in chain order.
pub const MEETING_STEPS: [JobKind; 4] = [
    JobKind::Transcribe,
    JobKind::MatchCalendar,
    JobKind::Extract,
    JobKind::RenderNote,
];

pub struct MeetingStep {
    pub pipeline: MeetingPipeline,
    pub settings: Arc<SettingsService<Store>>,
    /// The server config's `notes_folder`, until the settings document holds `notes.folder`.
    pub configured_notes_folder: Option<PathBuf>,
    pub store: Arc<dyn ServerStore>,
}

impl MeetingStep {
    /// One handler for each meeting step kind.
    #[must_use]
    pub fn register(self, handlers: StepHandlers) -> StepHandlers {
        let handler: Arc<dyn StepHandler> = Arc::new(self);
        MEETING_STEPS.into_iter().fold(handlers, |handlers, kind| {
            handlers.with(kind, handler.clone())
        })
    }

    async fn step_settings(&self) -> Result<StepSettings, StepError> {
        let settings = self.settings.settings().await.map_err(|error| StepError {
            failure: lifefs_core::StepFailure::Transient,
            error_text: format!("settings: {error}"),
        })?;
        let Some(notes_folder) = notes_folder(self.configured_notes_folder.as_deref()) else {
            return Err(StepError {
                failure: lifefs_core::StepFailure::NeedsUser,
                error_text: "no notes folder: the server has no home folder and the config sets \
                             no notes_folder"
                    .to_owned(),
            });
        };
        Ok(StepSettings {
            settings,
            notes_folder,
        })
    }
}

#[async_trait::async_trait]
impl StepHandler for MeetingStep {
    async fn run(
        &self,
        lease: &JobLease,
        _lease_lost: &CancellationToken,
    ) -> Result<(), StepError> {
        let step_settings = self.step_settings().await?;
        let held = LeaseHeld {
            store: self.store.clone(),
            lease: lease.clone(),
        };
        let outcome = self
            .pipeline
            .run_step(
                lease.kind,
                lease.meeting,
                lease.input_revision,
                &step_settings,
                &held,
            )
            .await
            .map_err(|fault| StepError {
                failure: fault.failure,
                error_text: fault.error_text,
            })?;
        tracing::info!(
            job.kind = lease.kind.as_str(),
            pipeline.outcome = outcome.as_str(),
            "meeting step finished"
        );
        Ok(())
    }
}

/// Confirms the lease with a renewal: a refused renewal means another worker may hold the job.
struct LeaseHeld {
    store: Arc<dyn ServerStore>,
    lease: JobLease,
}

impl LeaseCheck for LeaseHeld {
    fn confirm(&self) -> impl Future<Output = Result<(), LeaseLost>> + Send {
        let store = self.store.clone();
        let mut lease = self.lease.clone();
        async move { store.renew(&mut lease).await.map_err(|_refused| LeaseLost) }
    }
}
