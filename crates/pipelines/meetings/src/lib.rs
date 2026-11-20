//! The meeting pipeline (mc F15, mrec 2.4): four steps over a meeting's stored input, one per
//! `JobKind`. `Transcribe` parses the input's observations, `MatchCalendar` finds the event
//! behind the call, `Extract` writes the notes through the configured `AgentRunner`, and
//! `RenderNote` writes the markdown note. A step that succeeds queues the next one on the same input revision.
//!
//! [`MeetingPipeline::run_step`] is the server worker's entry; [`MeetingPipeline::reprocess`] is
//! the CLI's. Both read the store only through `lifefs-store` and the note folder only through
//! the projector.

mod calendar;
mod echo;
mod extract;
mod fault;
mod note_model;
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
    InputRevision, JobKind, JobState, MeetingId, PipelineVersion, SourceKind, VariantArray as _,
};
use lifefs_settings::Settings;
use lifefs_store::{Advance, StepTarget, Store, TranscriptVerdict, WhenDone};

pub use extract::ExtractionUse;
pub use fault::StepFault;
pub use reprocess::{ReprocessError, ReprocessReport};
pub use short_call::{MIN_CAPTION_SEGMENTS, MIN_HUDDLE_LENGTH};
pub use title::{TitleUse, generate_title};
pub use transcribe::unreadable_count;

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
                let verdict = transcribe::run(
                    &self.store,
                    &self.pipeline_version,
                    meeting,
                    revision,
                    &step_settings.settings,
                )
                .await?;
                match verdict {
                    TranscriptVerdict::TooShort => return Ok(StepOutcome::TooShort),
                    TranscriptVerdict::Kept => {}
                }
                self.advance(meeting, JobKind::MatchCalendar, revision, WhenDone::Leave)
                    .await?;
                // Beside the chain: the note does not wait for the judgement (decision 90).
                self.advance(meeting, JobKind::EchoPass, revision, WhenDone::Leave)
                    .await?;
            }
            JobKind::EchoPass => {
                transcribe::echo_pass(&self.store, meeting, revision, &step_settings.settings)
                    .await?;
            }
            JobKind::MatchCalendar => {
                calendar::run(&self.store, meeting, revision, &step_settings.settings).await?;
                self.advance(meeting, JobKind::Extract, revision, WhenDone::Leave)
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
                    lease,
                )
                .await?;
            }
        }
        Ok(StepOutcome::Done)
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
                self.advance(meeting, JobKind::RenderNote, revision, WhenDone::Rerun)
                    .await?;
                self.title_after_extract(extraction_use, meeting, revision, settings)
                    .await;
                Ok(())
            }
            Err(fault) => {
                // The extraction fault picks the retry schedule, so a store fault here is
                // only logged: `repair_chains` queues the render later.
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
        if let Err(fault) = generate_title(&self.store, meeting, revision, settings).await {
            tracing::warn!(
                error.kind = title::fault_code(fault.failure),
                "meeting title not generated"
            );
        }
    }

    /// Queues the next step of every chain a crash broke between a step's success and the next
    /// step's queueing. Returns how many chains moved.
    ///
    /// # Errors
    /// [`lifefs_store::Error`] when a read or write fails.
    pub async fn repair_chains(&self, limit: u32) -> Result<u64, lifefs_store::Error> {
        // mc had no echo pass and an import queues none, so that link holds for the sources
        // this pipeline transcribes only.
        let live_sources = [SourceKind::Meet, SourceKind::SlackHuddle];
        let links = [
            (
                (
                    JobKind::Transcribe,
                    &[JobState::Succeeded][..],
                    JobKind::MatchCalendar,
                ),
                SourceKind::VARIANTS,
            ),
            (
                (
                    JobKind::Transcribe,
                    &[JobState::Succeeded][..],
                    JobKind::EchoPass,
                ),
                &live_sources[..],
            ),
            (
                (
                    JobKind::MatchCalendar,
                    &[JobState::Succeeded][..],
                    JobKind::Extract,
                ),
                SourceKind::VARIANTS,
            ),
            (
                (
                    JobKind::Extract,
                    &[JobState::Succeeded, JobState::Failed][..],
                    JobKind::RenderNote,
                ),
                SourceKind::VARIANTS,
            ),
        ];
        let mut moved = 0;
        for (link, sources) in links {
            let (_, _, next) = link;
            for (meeting, revision) in self.store.broken_chains(link, sources, limit).await? {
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
