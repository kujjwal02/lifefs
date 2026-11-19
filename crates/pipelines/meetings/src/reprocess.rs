//! `lifefs reprocess`: extraction and render again on the meeting's current input revision,
//! run in the caller's process and outside the job rows. A complete extraction of an equal
//! transcript is reused and an equal note is not written, so a second run writes 0 bytes (E8).

use lifefs_core::{InputRevision, MeetingId};
use lifefs_store::{MeetingHold, NoteStatus, NoteWriteOutcome, Store};
use tokio::sync::Mutex;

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

/// Takes the meeting row lock just before the note is written, and keeps it until the write
/// is recorded. The render's planning and the model run before it, so a call end, which waits
/// on this row under the call book lock, stalls intake only for the file write and two row
/// writes.
struct HoldBeforeWrite<'store> {
    store: &'store Store,
    meeting: MeetingId,
    revision: InputRevision,
    stage: Mutex<WriteStage>,
}

enum WriteStage {
    Planning,
    Holding(MeetingHold),
    Refused(ReprocessError),
}

impl LeaseCheck for HoldBeforeWrite<'_> {
    async fn confirm(&self) -> Result<(), LeaseLost> {
        let mut stage = self.stage.lock().await;
        match self.take_hold().await {
            Ok(hold) => {
                *stage = WriteStage::Holding(hold);
                Ok(())
            }
            Err(refusal) => {
                *stage = WriteStage::Refused(refusal);
                Err(LeaseLost)
            }
        }
    }
}

impl HoldBeforeWrite<'_> {
    async fn take_hold(&self) -> Result<MeetingHold, ReprocessError> {
        let mut hold = self.store.hold_meeting(self.meeting).await?;
        let pending_count = hold.pending_job_count(self.meeting).await?;
        if pending_count > 0 {
            return Err(ReprocessError::JobsPending(pending_count));
        }
        if hold.revision() != self.revision {
            return Err(ReprocessError::InputChanged);
        }
        Ok(hold)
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
        let guard = HoldBeforeWrite {
            store: &self.store,
            meeting,
            revision,
            stage: Mutex::new(WriteStage::Planning),
        };
        let rendered = render::run(
            &self.store,
            &self.pipeline_version,
            meeting,
            revision,
            step_settings,
            &guard,
        )
        .await;
        match guard.stage.into_inner() {
            WriteStage::Refused(refusal) => return Err(refusal),
            WriteStage::Holding(hold) => hold.release().await?,
            WriteStage::Planning => {}
        }
        let report = rendered.map_err(ReprocessError::Step)?;
        Ok(ReprocessReport {
            revision,
            extraction,
            status: report.status,
            outcome: report.outcome,
            bytes_written: report.bytes_written,
        })
    }
}
