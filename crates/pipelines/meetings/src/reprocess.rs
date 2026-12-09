//! `lifefs reprocess` and `POST /meetings/{id}/reprocess`: transcribe and calendar match (when
//! the scope asks), extraction and render again on the meeting's current input revision, run in
//! the caller's process and outside the job rows. A complete extraction of an equal
//! transcript is reused and an equal note is not written, so a second run writes 0 bytes (E8).

use std::panic::AssertUnwindSafe;
use std::time::Duration;

use futures::FutureExt as _;

use lifefs_core::{InputRevision, MeetingId};
use lifefs_settings::Settings;
use lifefs_store::{MeetingHold, NoteStatus, NoteWriteOutcome, ReprocessRun, StepTarget, Store};

use crate::extract::{self, ExtractionUse};
use crate::fault::StepFault;
use crate::{
    EditPolicy, LeaseCheck, LeaseLost, MeetingPipeline, StepSettings, calendar, render, transcribe,
};

/// How long a reprocess claim lasts without renewal. Each check between steps renews it, and one
/// step runs at most the 15 min job cap (`MAX_RUN_TIME`) or a transcribe of similar length. A run
/// whose process died blocks the meeting at most this long.
const REPROCESS_LEASE: Duration = Duration::from_mins(30);

/// Where a reprocess starts. The steps after it always run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReprocessScope {
    /// Transcribe and calendar match first, then extraction and render.
    FromTranscribe,
    /// Extraction and render on the stored transcript.
    FromExtract,
}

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
    /// Another reprocess of the meeting runs; two would both call the model.
    #[error("another reprocess of the meeting runs; wait for it to finish")]
    AlreadyRunning,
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
    /// Decision 141: "Overwrite my edits" replaces only a note whose newest render on the
    /// current revision the owner's edits refused. A later edit or write needs a new refusal.
    #[error(
        "the note's newest render was not refused for edits; run reprocess without discarding \
         edits first, and discard them only if that render is refused"
    )]
    OverwriteNotRefused,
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

/// What one reprocess run asks for, carried to each check.
#[derive(Debug, Clone, Copy)]
struct RunClaim {
    run: ReprocessRun,
    edit_policy: EditPolicy,
}

/// Locks the meeting row and refuses while a job may run, another reprocess holds the meeting,
/// the input moved on, the meeting is deleted, or `Overwrite` targets a note the owner's edits
/// did not refuse. Claims the meeting for this run, or renews the claim.
async fn take_hold(
    store: &Store,
    meeting: MeetingId,
    revision: InputRevision,
    claim: RunClaim,
) -> Result<MeetingHold, ReprocessError> {
    let mut hold = store.hold_meeting(meeting).await?;
    let pending_count = hold.pending_job_count(meeting).await?;
    if pending_count > 0 {
        return Err(ReprocessError::JobsPending(pending_count));
    }
    if !hold
        .claim_reprocess(meeting, claim.run, REPROCESS_LEASE)
        .await?
    {
        return Err(ReprocessError::AlreadyRunning);
    }
    if hold.revision() != revision {
        return Err(ReprocessError::InputChanged);
    }
    // The hold's row lock makes a delete wait, so a meeting not deleted now stays so until the
    // note is written.
    current_target(store, meeting).await?;
    match claim.edit_policy {
        EditPolicy::Keep => {}
        EditPolicy::Overwrite => {
            // Under the hold no render can write, so the refusal read here is still the newest
            // when this run replaces the note.
            if !hold.is_newest_write_refused_for_edits(meeting).await? {
                return Err(ReprocessError::OverwriteNotRefused);
            }
        }
    }
    Ok(hold)
}

/// Takes the meeting hold and lets it go at once: the meeting has no pending job and still
/// has `revision` as its input. A step runs for minutes, so no row lock spans it; the check runs
/// before each step and again after the last. It sees only the state at those edges: a job that
/// is queued and finishes between two checks goes unseen, and no store read yet names a
/// meeting's newest job transition to compare across a step.
async fn confirm_meeting_idle(
    store: &Store,
    meeting: MeetingId,
    revision: InputRevision,
    claim: RunClaim,
) -> Result<(), ReprocessError> {
    take_hold(store, meeting, revision, claim)
        .await?
        .release()
        .await?;
    Ok(())
}

impl MeetingPipeline {
    /// Runs the transcribe step and the calendar match in this process. Neither queues a
    /// successor: `JobsPending` would fail the same run, and the caller runs the later steps.
    async fn rerun_transcribe_and_match(
        &self,
        meeting: MeetingId,
        revision: InputRevision,
        step_settings: &StepSettings,
        claim: RunClaim,
    ) -> Result<(), ReprocessError> {
        confirm_meeting_idle(&self.store, meeting, revision, claim).await?;
        transcribe::run(
            &self.store,
            &self.pipeline_version,
            meeting,
            revision,
            &step_settings.settings,
        )
        .await
        .map_err(ReprocessError::Step)?;
        confirm_meeting_idle(&self.store, meeting, revision, claim).await?;
        calendar::run(&self.store, meeting, revision)
            .await
            .map_err(ReprocessError::Step)?;
        confirm_meeting_idle(&self.store, meeting, revision, claim).await
    }

    /// Runs `scope`'s steps, then extraction and render again for `meeting`, with the notes
    /// folder `settings` name. The CLI and the server route both call it. A failed extraction
    /// still writes a partial note, as the job would (decision 18). `EditPolicy::Overwrite` replaces the note
    /// file with the render where `Keep` refuses an edited section; the stored corrections are
    /// replayed under both (decision 76). `Overwrite` runs only while the newest render on the
    /// current revision is one the owner's edits refused (decision 141).
    ///
    /// # Errors
    /// [`ReprocessError::NoNotesFolder`] when no notes folder is known,
    /// [`ReprocessError::NoTranscript`] when the current revision has no stored transcript,
    /// [`ReprocessError::JobsPending`] while a job of the meeting may run,
    /// [`ReprocessError::AlreadyRunning`] while another reprocess of the meeting runs,
    /// [`ReprocessError::InputChanged`] when a call ended during the model run,
    /// [`ReprocessError::OverwriteNotRefused`] for `Overwrite` on a note no render was refused
    /// for, and
    /// [`ReprocessError::Step`] when the render fails.
    pub async fn reprocess(
        &self,
        meeting: MeetingId,
        run: ReprocessRun,
        settings: Settings,
        edit_policy: EditPolicy,
        scope: ReprocessScope,
    ) -> Result<ReprocessReport, ReprocessError> {
        let claim = RunClaim { run, edit_policy };
        // A panic must still end the claim: else the meeting answers `AlreadyRunning` until
        // `REPROCESS_LEASE` lapses.
        let outcome = AssertUnwindSafe(self.run_claimed(meeting, settings, claim, scope))
            .catch_unwind()
            .await;
        // A failed delete leaves the claim to lapse after `REPROCESS_LEASE`; the run's own
        // outcome is the answer either way.
        let ended = self.store.end_reprocess(meeting, claim.run).await;
        match outcome {
            Ok(outcome) => {
                let report = outcome?;
                ended?;
                Ok(report)
            }
            Err(panic) => {
                if ended.is_err() {
                    log_claim_not_ended();
                }
                std::panic::resume_unwind(panic)
            }
        }
    }

    /// Ends `run`'s claim on `meeting`, for a caller whose run stopped before [`Self::reprocess`]
    /// could end it, as when its task was cancelled. A claim already ended deletes nothing. A
    /// failed delete is logged, and the claim then lapses after `REPROCESS_LEASE`.
    pub async fn end_reprocess_claim(&self, meeting: MeetingId, run: ReprocessRun) {
        if self.store.end_reprocess(meeting, run).await.is_err() {
            log_claim_not_ended();
        }
    }

    async fn run_claimed(
        &self,
        meeting: MeetingId,
        settings: Settings,
        claim: RunClaim,
        scope: ReprocessScope,
    ) -> Result<ReprocessReport, ReprocessError> {
        let step_settings = StepSettings::of(settings).ok_or(ReprocessError::NoNotesFolder)?;
        let revision = current_target(&self.store, meeting).await?;
        // Every check, the claim included, runs before the model call, so a refused run spends
        // nothing and a second run on the meeting stops here.
        confirm_meeting_idle(&self.store, meeting, revision, claim).await?;
        match scope {
            ReprocessScope::FromTranscribe => {
                self.rerun_transcribe_and_match(meeting, revision, &step_settings, claim)
                    .await?;
            }
            ReprocessScope::FromExtract => {}
        }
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
        let hold = take_hold(&self.store, meeting, revision, claim).await?;
        let rendered = render::run(
            &self.store,
            &self.pipeline_version,
            meeting,
            revision,
            &step_settings,
            claim.edit_policy,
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

fn log_claim_not_ended() {
    tracing::warn!(
        error.kind = "reprocess.claim_end_failed",
        "reprocess claim not ended after its run stopped; it lapses with its lease"
    );
}
