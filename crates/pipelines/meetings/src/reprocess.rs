//! `lifefs reprocess`: extraction and render again on the meeting's current input revision,
//! run in the caller's process and outside the job rows. A complete extraction of an equal
//! transcript is reused and an equal note is not written, so a second run writes 0 bytes (E8).

use std::future::Future;

use lifefs_core::{InputRevision, MeetingId};
use lifefs_store::{NoteStatus, NoteWriteOutcome};

use crate::extract::{self, ExtractionUse};
use crate::fault::StepFault;
use crate::{LeaseCheck, LeaseLost, MeetingPipeline, StepSettings, render};

/// What a reprocess did.
#[derive(Debug, Clone)]
pub struct ReprocessReport {
    pub revision: InputRevision,
    pub extraction: Result<ExtractionUse, StepFault>,
    pub status: NoteStatus,
    pub outcome: NoteWriteOutcome,
    pub bytes_written: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum ReprocessError {
    /// A worker may be running a step of the meeting; two writers would race on its note.
    #[error(
        "the meeting has {0} queued, leased or waiting jobs; wait for them to finish, then run \
         reprocess again"
    )]
    JobsPending(u64),
    /// A call ended while the model ran, so the notes belong to an older input revision.
    #[error("the meeting's input changed during reprocess; run reprocess again")]
    InputChanged,
    #[error(transparent)]
    Store(#[from] lifefs_store::Error),
    #[error("{0}")]
    Step(StepFault),
}

/// No job holds the meeting while a reprocess runs; [`MeetingPipeline::reprocess`] checks it.
struct NoJobLease;

impl LeaseCheck for NoJobLease {
    fn confirm(&self) -> impl Future<Output = Result<(), LeaseLost>> + Send {
        std::future::ready(Ok(()))
    }
}

impl MeetingPipeline {
    /// Runs extraction and render again for `meeting`. A failed extraction still writes a
    /// partial note, as the job would (decision 18).
    ///
    /// # Errors
    /// [`ReprocessError::JobsPending`] while a job of the meeting may run,
    /// [`ReprocessError::InputChanged`] when a call ended during the model run, and
    /// [`ReprocessError::Step`] when the transcript is missing or the render fails.
    pub async fn reprocess(
        &self,
        meeting: MeetingId,
        step_settings: &StepSettings,
    ) -> Result<ReprocessReport, ReprocessError> {
        let pending_count = self.store.pending_job_count(meeting).await?;
        if pending_count > 0 {
            return Err(ReprocessError::JobsPending(pending_count));
        }
        let revision = self.store.current_revision(meeting).await?;
        let extraction =
            extract::run(&self.store, meeting, revision, &step_settings.settings).await;
        // The row lock keeps a call end from queueing a worker render while this one writes. The
        // model call above runs outside it, so a long extraction never blocks intake.
        let mut hold = self.store.hold_meeting(meeting).await?;
        let pending_count = hold.pending_job_count(meeting).await?;
        if pending_count > 0 {
            return Err(ReprocessError::JobsPending(pending_count));
        }
        if hold.revision() != revision {
            return Err(ReprocessError::InputChanged);
        }
        let report = render::run(
            &self.store,
            &self.pipeline_version,
            meeting,
            revision,
            step_settings,
            &NoJobLease,
        )
        .await
        .map_err(ReprocessError::Step);
        hold.release().await?;
        let report = report?;
        Ok(ReprocessReport {
            revision,
            extraction,
            status: report.status,
            outcome: report.outcome,
            bytes_written: report.bytes_written,
        })
    }
}
