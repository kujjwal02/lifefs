//! The meeting pipeline (mc F15, mrec 2.4): one step per `JobKind` over a meeting's stored input.
//! `Transcribe` parses the input's observations, `MatchCalendar` finds the event behind the
//! call, `Extract` writes the notes through the configured `AgentRunner`, and `RenderNote` writes
//! the markdown note. Beside that chain, `CaptionCheck` asks the model whether the captions make
//! sense and `EchoPass` judges which mic lines repeat remote speech. A step that ends queues the
//! kinds that start after it ([`JobKind::starts_after`]) on the same input revision.
//!
//! [`MeetingPipeline::run_step`] is the server worker's entry; [`MeetingPipeline::reprocess`] is
//! the CLI's and the server's reprocess route's, and the only one that takes the owner's
//! [`EditPolicy`]. Both read the store only
//! through `lifefs-store` and the note folder only through the projector.

mod calendar;
mod caption_check;
mod caption_parse;
mod coherence;
mod echo;
mod extract;
mod fault;
mod imported;
mod note_model;
mod note_plan;
mod note_record;
mod note_template;
mod recording;
mod render;
mod reprocess;
mod short_call;
mod speaker_labels;
mod title;
mod transcribe;
mod windows;

use std::future::Future;
use std::path::PathBuf;

use lifefs_core::{
    ChainScope, InputRevision, JobKind, JobState, MeetingId, PipelineVersion, VariantArray as _,
};
use lifefs_settings::Settings;
use lifefs_store::{Advance, ChainLink, StepTarget, Store, WhenDone};

use crate::transcribe::Transcribed;

pub use caption_parse::{CaptionPresence, caption_presence, unreadable_count};
pub use extract::ExtractionUse;
pub use fault::StepFault;
pub use lifefs_projector::EditPolicy;
pub use lifefs_store::ReprocessRun;
pub use reprocess::{ReprocessError, ReprocessReport, ReprocessScope};
pub use short_call::MIN_CAPTION_SEGMENTS;
pub use title::generate_title;

/// The settings' `notes.folder`, or `~/Documents/lifefs/Meetings`. `None` when the settings name
/// no folder and no home folder is known.
#[must_use]
pub fn notes_folder(settings: &Settings) -> Option<PathBuf> {
    if let Some(folder) = &settings.notes.folder {
        return Some(folder.clone());
    }
    let home = directories::BaseDirs::new()?.home_dir().to_path_buf();
    Some(settings.notes.folder_or_default(&home))
}

/// What a step reads besides the store, resolved again for every run so a settings change
/// reaches the next job.
#[derive(Debug, Clone)]
pub struct StepSettings {
    pub settings: Settings,
    pub notes_folder: PathBuf,
}

impl StepSettings {
    /// The settings with their [`notes_folder`]. `None` when the settings name no folder and no
    /// home folder is known.
    #[must_use]
    pub fn of(settings: Settings) -> Option<Self> {
        let notes_folder = notes_folder(&settings)?;
        Some(Self {
            settings,
            notes_folder,
        })
    }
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
    /// The owner deleted the meeting. Nothing ran.
    Deleted,
}

impl StepOutcome {
    /// The `pipeline.outcome` log value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::TooShort => "too_short",
            Self::Superseded => "superseded",
            Self::Deleted => "deleted",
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
        let target = self
            .store
            .step_target(meeting)
            .await
            .map_err(|error| StepFault::store(&error))?;
        match target {
            StepTarget::Deleted => return Ok(StepOutcome::Deleted),
            StepTarget::Current(current) if current != revision => {
                return Ok(StepOutcome::Superseded);
            }
            StepTarget::Current(_) => {}
        }
        match kind {
            JobKind::Transcribe => {
                return self
                    .run_transcribe(meeting, revision, &step_settings.settings)
                    .await;
            }
            JobKind::CaptionCheck => {
                self.run_caption_check(meeting, revision, &step_settings.settings)
                    .await?;
            }
            JobKind::EchoPass => {
                transcribe::echo_pass(&self.store, meeting, revision, &step_settings.settings)
                    .await?;
            }
            JobKind::MatchCalendar => {
                calendar::run(&self.store, meeting, revision).await?;
                self.queue_after(meeting, kind, revision, WhenDone::Leave)
                    .await?;
            }
            JobKind::Extract => {
                self.run_extract(meeting, revision, &step_settings.settings)
                    .await?;
            }
            JobKind::RenderNote => {
                render::run(
                    &self.store,
                    &self.pipeline_version,
                    meeting,
                    revision,
                    step_settings,
                    // A job never discards the owner's edits; only their own reprocess does.
                    EditPolicy::Keep,
                    lease,
                )
                .await?;
            }
        }
        Ok(StepOutcome::Done)
    }

    /// Runs the transcribe step, then queues the calendar match and, beside the chain, the
    /// caption check when the revision holds call audio. A call too short for a note queues
    /// nothing.
    async fn run_transcribe(
        &self,
        meeting: MeetingId,
        revision: InputRevision,
        settings: &Settings,
    ) -> Result<StepOutcome, StepFault> {
        let transcribed = transcribe::run(
            &self.store,
            &self.pipeline_version,
            meeting,
            revision,
            settings,
        )
        .await?;
        let held = match transcribed {
            Transcribed::TooShort => return Ok(StepOutcome::TooShort),
            Transcribed::Kept { held } => held,
        };
        // Beside the chain: the note waits for neither judgement (decisions 90, 122).
        self.queue_successors(
            meeting,
            JobKind::Transcribe,
            revision,
            held,
            WhenDone::Leave,
        )
        .await?;
        Ok(StepOutcome::Done)
    }

    /// Runs the caption check, then queues the echo pass on the same revision. A verdict that
    /// opened a new revision queues none: that revision's transcribe step starts its own checks.
    /// A failed check queues nothing: the echo pass starts after the verdict (decision 122), and
    /// `repair_chains` queues it once the check has failed for good.
    async fn run_caption_check(
        &self,
        meeting: MeetingId,
        revision: InputRevision,
        settings: &Settings,
    ) -> Result<(), StepFault> {
        let outcome = caption_check::run(
            &self.store,
            meeting,
            revision,
            settings,
            &self.pipeline_version,
        )
        .await?;
        if outcome.changes_merge() {
            return Ok(());
        }
        self.queue_after(meeting, JobKind::CaptionCheck, revision, WhenDone::Leave)
            .await
    }

    async fn run_extract(
        &self,
        meeting: MeetingId,
        revision: InputRevision,
        settings: &Settings,
    ) -> Result<(), StepFault> {
        match extract::run(&self.store, meeting, revision, settings).await {
            // A newer summary must reach a note that an earlier failure already wrote.
            Ok(extraction_use) => {
                self.queue_after(meeting, JobKind::Extract, revision, WhenDone::Rerun)
                    .await?;
                self.title_after_extract(extraction_use, meeting, revision, settings)
                    .await;
                Ok(())
            }
            Err(fault) => {
                // Ahead of `starts_after` on purpose: the partial note is written while the
                // extraction retries (decision 18). The extraction fault picks the retry
                // schedule, so a store fault here is only logged: `repair_chains` queues the
                // render later.
                if self
                    .advance(meeting, JobKind::RenderNote, revision, WhenDone::Leave)
                    .await
                    .is_err()
                {
                    tracing::warn!(error.kind = "store_failed", "partial render not queued");
                }
                Err(fault)
            }
        }
    }

    /// Titles an untitled meeting once its notes are new. A reused or absent extraction means
    /// an earlier run already asked, or no model is set, so no second call is made. The note
    /// does not need the title, so a fault here is logged and the extract step still succeeds.
    async fn title_after_extract(
        &self,
        extraction_use: ExtractionUse,
        meeting: MeetingId,
        revision: InputRevision,
        settings: &Settings,
    ) {
        match extraction_use {
            ExtractionUse::Ran => {}
            ExtractionUse::Reused | ExtractionUse::Empty | ExtractionUse::Off => return,
        }
        generate_title(&self.store, meeting, revision, settings).await;
    }

    /// Queues the next step of every chain a crash broke between a step's success and the next
    /// step's queueing. Returns how many chains moved.
    ///
    /// # Errors
    /// [`lifefs_store::Error`] when a read or write fails.
    pub async fn repair_chains(&self, limit: u32) -> Result<u64, lifefs_store::Error> {
        let links = JobKind::VARIANTS.iter().filter_map(|&next| {
            let (step, step_states) = next.starts_after()?;
            Some(ChainLink {
                step,
                step_states,
                next,
                scope: next.scope(),
            })
        });
        let mut moved = 0;
        for link in links {
            let next = link.next;
            for (meeting, revision) in self.store.broken_chains(&link, limit).await? {
                let advance = self
                    .store
                    .advance(meeting, next, revision, WhenDone::Leave)
                    .await?;
                // A cancelled or superseded chain did not move; counting it would hide real ones.
                if advance == Advance::Queued {
                    moved += 1;
                }
            }
        }
        Ok(moved)
    }

    /// Queues the kinds that `done`'s success starts on `revision`. A step after the transcribe
    /// runs only on the meetings its own scope holds, so that scope holds for what it starts.
    async fn queue_after(
        &self,
        meeting: MeetingId,
        done: JobKind,
        revision: InputRevision,
        when_done: WhenDone,
    ) -> Result<(), StepFault> {
        self.queue_successors(meeting, done, revision, done.scope(), when_done)
            .await
    }

    /// Queues the kinds that `done`'s success starts on `revision` (`JobKind::started_by`), for
    /// a revision that holds `held`.
    async fn queue_successors(
        &self,
        meeting: MeetingId,
        done: JobKind,
        revision: InputRevision,
        held: ChainScope,
        when_done: WhenDone,
    ) -> Result<(), StepFault> {
        for next in JobKind::started_by(done, JobState::Succeeded, held) {
            self.advance(meeting, next, revision, when_done).await?;
        }
        Ok(())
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
