//! `lifefs reprocess` and `POST /meetings/{id}/reprocess`: extraction and render again on the
//! meeting's current input revision, run in the caller's process and outside the job rows. A complete extraction of an equal
//! transcript is reused and an equal note is not written, so a second run writes 0 bytes (E8).

use lifefs_core::{InputRevision, MeetingId};
use lifefs_settings::Settings;
use lifefs_store::{MeetingHold, NoteStatus, NoteWriteOutcome, StepTarget, Store};

use crate::extract::{self, ExtractionUse};
use crate::fault::StepFault;
use crate::{EditPolicy, LeaseCheck, LeaseLost, MeetingPipeline, StepSettings, render};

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
    /// Nothing to extract or render. A captured meeting gets its transcript from its transcribe
    /// job; an mc-imported one from `lifefs import mc`, when its note has a transcript section.
    #[error(
        "the meeting has no stored transcript at input revision {}; a captured meeting gets one \
         when its transcribe job succeeds, an mc-imported meeting when `lifefs import mc` reads \
         its note's `## Transcript` section",
        .0.as_i64()
    )]
    NoTranscript(InputRevision),
    /// The owner deleted the meeting: its content is hidden, then erased.
    #[error("the meeting is deleted")]
    Deleted,
    #[error("no home folder is known; set notes.folder in the settings")]
    NoNotesFolder,
    #[error(transparent)]
    Store(#[from] lifefs_store::Error),
    #[error("{0}")]
    Step(StepFault),
}

/// The render runs inside the meeting hold, planning included: a worker render that finished
/// after the checks would otherwise pass them and leave a plan built on the older file. The
/// model run stays outside, so a call end, which waits on this row under the call book lock,
/// stalls intake only for the plan, the file write and the note record.
struct HeldMeeting;

impl LeaseCheck for HeldMeeting {
    fn confirm(&self) -> impl Future<Output = Result<(), LeaseLost>> + Send {
        std::future::ready(Ok(()))
    }
}

/// The meeting's current revision, or `Deleted`.
async fn current_target(
    store: &Store,
    meeting: MeetingId,
) -> Result<InputRevision, ReprocessError> {
    match store.step_target(meeting).await? {
        StepTarget::Current(revision) => Ok(revision),
        StepTarget::Deleted => Err(ReprocessError::Deleted),
    }
}

/// Locks the meeting row and refuses while a job may run, the input moved on, or the meeting
/// is deleted.
async fn take_hold(
    store: &Store,
    meeting: MeetingId,
    revision: InputRevision,
) -> Result<MeetingHold, ReprocessError> {
    let mut hold = store.hold_meeting(meeting).await?;
    let pending_count = hold.pending_job_count(meeting).await?;
    if pending_count > 0 {
        return Err(ReprocessError::JobsPending(pending_count));
    }
    if hold.revision() != revision {
        return Err(ReprocessError::InputChanged);
    }
    // The hold's row lock makes a delete wait, so a meeting not deleted now stays so until the
    // note is written.
    current_target(store, meeting).await?;
    Ok(hold)
}

impl MeetingPipeline {
    /// [`MeetingPipeline::reprocess`] with the notes folder `settings` name, for the CLI and the
    /// server route alike.
    ///
    /// # Errors
    /// [`ReprocessError::NoNotesFolder`] when no notes folder is known, else as
    /// [`MeetingPipeline::reprocess`].
    pub async fn reprocess_with_settings(
        &self,
        meeting: MeetingId,
        settings: Settings,
        edit_policy: EditPolicy,
    ) -> Result<ReprocessReport, ReprocessError> {
        let step_settings = StepSettings::of(settings).ok_or(ReprocessError::NoNotesFolder)?;
        self.reprocess(meeting, &step_settings, edit_policy).await
    }

    /// Runs extraction and render again for `meeting`. A failed extraction still writes a
    /// partial note, as the job would (decision 18). `EditPolicy::Overwrite` replaces the note
    /// file with the render where `Keep` refuses an edited section; the stored corrections are
    /// replayed under both (decision 76).
    ///
    /// # Errors
    /// [`ReprocessError::NoTranscript`] when the current revision has no stored transcript,
    /// [`ReprocessError::JobsPending`] while a job of the meeting may run,
    /// [`ReprocessError::InputChanged`] when a call ended during the model run, and
    /// [`ReprocessError::Step`] when the render fails.
    pub async fn reprocess(
        &self,
        meeting: MeetingId,
        step_settings: &StepSettings,
        edit_policy: EditPolicy,
    ) -> Result<ReprocessReport, ReprocessError> {
        let pending_count = self.store.pending_job_count(meeting).await?;
        if pending_count > 0 {
            return Err(ReprocessError::JobsPending(pending_count));
        }
        let revision = current_target(&self.store, meeting).await?;
        if self
            .store
            .transcript_sha256(meeting, revision)
            .await?
            .is_none()
        {
            return Err(ReprocessError::NoTranscript(revision));
        }
        let extraction =
            extract::run(&self.store, meeting, revision, &step_settings.settings).await;
        let hold = take_hold(&self.store, meeting, revision).await?;
        let rendered = render::run(
            &self.store,
            &self.pipeline_version,
            meeting,
            revision,
            step_settings,
            edit_policy,
            &HeldMeeting,
        )
        .await;
        hold.release().await?;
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
