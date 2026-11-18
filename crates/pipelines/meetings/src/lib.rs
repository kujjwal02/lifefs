//! The meeting pipeline (mc F15, mrec 2.4): four steps over a meeting's stored input, one per
//! `JobKind`. `Transcribe` parses the input's observations, `MatchCalendar` finds the event
//! behind the call, `Extract` writes the notes through the configured `AgentRunner`, and
//! `RenderNote` writes the markdown note. A step that succeeds queues the next one on the same input revision.
//!
//! [`MeetingPipeline::run_step`] is the server worker's entry; [`MeetingPipeline::reprocess`] is
//! the CLI's. Both read the store only through `lifefs-store` and the note folder only through
//! the projector.

mod calendar;
mod extract;
mod fault;
mod note_model;
mod render;
mod reprocess;
mod short_call;
mod transcribe;

use std::future::Future;
use std::path::{Path, PathBuf};

use lifefs_core::{InputRevision, JobKind, JobState, MeetingId, PipelineVersion};
use lifefs_settings::Settings;
use lifefs_store::{Store, TranscriptVerdict, WhenDone};

pub use extract::ExtractionUse;
pub use fault::StepFault;
pub use reprocess::{ReprocessError, ReprocessReport};
pub use short_call::{MIN_CAPTION_SEGMENTS, MIN_HUDDLE_LENGTH};

/// The notes folder when settings name none (P2-9).
pub const DEFAULT_NOTES_FOLDER: &str = "Documents/lifefs/Meetings";

/// The configured notes folder, or `~/Documents/lifefs/Meetings`. `None` when no home folder
/// is known and none is configured.
#[must_use]
pub fn notes_folder(configured: Option<&Path>) -> Option<PathBuf> {
    if let Some(folder) = configured {
        return Some(folder.to_path_buf());
    }
    let home = directories::BaseDirs::new()?.home_dir().to_path_buf();
    Some(home.join(DEFAULT_NOTES_FOLDER))
}

/// What a step reads besides the store, resolved again for every run so a settings change
/// reaches the next job.
#[derive(Debug, Clone)]
pub struct StepSettings {
    pub settings: Settings,
    pub notes_folder: PathBuf,
}

/// The lease a render confirms between recording the note's hash and writing the note, so a
/// worker that lost its job never writes over the new holder's note.
pub trait LeaseCheck: Send + Sync {
    fn confirm(&self) -> impl Future<Output = Result<(), LeaseLost>> + Send;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the job lease is lost")]
pub struct LeaseLost;

/// What a finished step did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepOutcome {
    /// The step ran and queued the next one, if any.
    Done,
    /// The call is too short for a note; the chain ends here.
    TooShort,
    /// The meeting has a newer input revision. Nothing ran.
    Superseded,
}

impl StepOutcome {
    /// The `pipeline.outcome` log value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::TooShort => "too_short",
            Self::Superseded => "superseded",
        }
    }
}

/// The steps over one store.
#[derive(Debug, Clone)]
pub struct MeetingPipeline {
    store: Store,
    pipeline_version: PipelineVersion,
}

impl MeetingPipeline {
    #[must_use]
    pub fn new(store: Store, pipeline_version: PipelineVersion) -> Self {
        Self {
            store,
            pipeline_version,
        }
    }

    /// Runs the `kind` step of `meeting` on `revision`, then queues the next step on the same
    /// revision. A failed summary still queues the render, so a partial note is written
    /// (decision 18).
    ///
    /// # Errors
    /// [`StepFault`] with the failure kind the job records.
    pub async fn run_step<L: LeaseCheck>(
        &self,
        kind: JobKind,
        meeting: MeetingId,
        revision: InputRevision,
        step_settings: &StepSettings,
        lease: &L,
    ) -> Result<StepOutcome, StepFault> {
        let current = self
            .store
            .current_revision(meeting)
            .await
            .map_err(|error| StepFault::store(&error))?;
        if current != revision {
            return Ok(StepOutcome::Superseded);
        }
        match kind {
            JobKind::Transcribe => {
                let verdict =
                    transcribe::run(&self.store, &self.pipeline_version, meeting, revision).await?;
                match verdict {
                    TranscriptVerdict::TooShort => return Ok(StepOutcome::TooShort),
                    TranscriptVerdict::Kept => {}
                }
                self.advance(meeting, JobKind::MatchCalendar, revision, WhenDone::Leave)
                    .await?;
            }
            JobKind::MatchCalendar => {
                calendar::run(&self.store, meeting, revision, &step_settings.settings).await?;
                self.advance(meeting, JobKind::Extract, revision, WhenDone::Leave)
                    .await?;
            }
            JobKind::Extract => {
                let extracted =
                    extract::run(&self.store, meeting, revision, &step_settings.settings).await;
                match extracted {
                    // A newer summary must reach a note that an earlier failure already wrote.
                    Ok(_extraction_use) => {
                        self.advance(meeting, JobKind::RenderNote, revision, WhenDone::Rerun)
                            .await?;
                    }
                    Err(fault) => {
                        self.advance(meeting, JobKind::RenderNote, revision, WhenDone::Leave)
                            .await?;
                        return Err(fault);
                    }
                }
            }
            JobKind::RenderNote => {
                render::run(
                    &self.store,
                    &self.pipeline_version,
                    meeting,
                    revision,
                    step_settings,
                    lease,
                )
                .await?;
            }
        }
        Ok(StepOutcome::Done)
    }

    /// Queues the next step of every chain a crash broke between a step's success and the next
    /// step's queueing. Returns how many chains moved.
    ///
    /// # Errors
    /// [`lifefs_store::Error`] when a read or write fails.
    pub async fn repair_chains(&self, limit: u32) -> Result<u64, lifefs_store::Error> {
        let links = [
            (
                JobKind::Transcribe,
                &[JobState::Succeeded][..],
                JobKind::MatchCalendar,
            ),
            (
                JobKind::MatchCalendar,
                &[JobState::Succeeded][..],
                JobKind::Extract,
            ),
            (
                JobKind::Extract,
                &[JobState::Succeeded, JobState::Failed][..],
                JobKind::RenderNote,
            ),
        ];
        let mut moved = 0;
        for (step, states, next) in links {
            for (meeting, revision) in self.store.broken_chains(step, states, next, limit).await? {
                self.store
                    .advance(meeting, next, revision, WhenDone::Leave)
                    .await?;
                moved += 1;
            }
        }
        Ok(moved)
    }

    async fn advance(
        &self,
        meeting: MeetingId,
        next: JobKind,
        revision: InputRevision,
        when_done: WhenDone,
    ) -> Result<(), StepFault> {
        self.store
            .advance(meeting, next, revision, when_done)
            .await
            .map(|_advance| ())
            .map_err(|error| StepFault::store(&error))
    }
}
