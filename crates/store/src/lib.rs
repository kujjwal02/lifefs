//! The Postgres layer: observations, the call book, meetings, jobs with fenced leases, source
//! connections, API tokens and full-text search. The migrations also hold the settings, secrets
//! and import tables. The `SettingsRepository` impl lives in this crate; each importer writes
//! through [`import`].
//!
//! Every query is checked against the schema at compile time (`sqlx::query!`, offline cache in
//! `.sqlx/`). Times cross this crate's edge as `jiff::Timestamp` and are stored as `timestamptz`
//! in UTC. Error messages never hold stored content.

mod access;
pub mod backup_runs;
pub mod call_audio;
pub mod call_media;
mod calls;
mod caption_verdicts;
mod chats;
mod clock;
mod debug_bundle;
mod echo_judgements;
mod error;
mod extractions;
pub mod google_accounts;
pub mod import;
mod jobs;
mod journey;
mod library;
mod meeting_pipeline;
mod meeting_titles;
mod meetings;
mod note_revisions;
mod observations;
mod owner_notes;
mod projection_files;
mod reader_state;
mod reminder_deliveries;
mod search;
mod settings;
mod sources;
mod token;
mod token_files;
mod transcript_pages;
mod tray_reads;
pub mod voice_redaction;

use std::time::Duration;

use lifefs_core::CallLimits;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

pub use access::{
    ActiveToken, IssuedToken, NewToken, Revocation, TokenGrant, TokenListing, TokenStatus,
};
pub use calls::{
    CallIntake, CallRecord, CallTransitionRecord, CaptureCall, IdleSweep, IntakeOpen, NoteProgress,
    RecentCall, SessionStop,
};
pub use caption_verdicts::{CaptionVerdictKey, CaptionVerdictWrite, NewCaptionVerdict};
pub use chats::{
    ChatDeletion, ChatListScope, ChatOwner, ChatStep, ChatStepKind, ChatSummary, ChatTurnChange,
    EndedTurn, NewChatStep,
};
pub use debug_bundle::{BundledCall, BundledJob, DebugSnapshot};
pub use echo_judgements::{EchoJudgementKey, NewEchoJudgement};
pub use error::{Error, Result};
pub use extractions::{ExtractionBody, ExtractionRecord, NewExtraction};
pub use jobs::retry_schedule::{RETRY_DELAY_VARIABLE, RetryDelayOverride};
pub use jobs::{ControlEvent, JobChange, JobFilter, JobLease, JobSummary, JobTransition};
pub use journey::{JobJourney, Journey, JourneySubject, MeetingRecord, SourceObservations};
pub use library::{
    ContentErasure, DueMeetingPurge, ImportedDriveCopy, ImportedFile, ImportedFileKind,
    ImportedMedia, ImportedPlace, ImportedRecording, MediaGone, MeetingDeletion, MeetingDetail,
    MeetingListPage, MeetingListQuery, MeetingMedia, MeetingPurge, MeetingPurgeStep,
    MeetingRestoreOutcome, MeetingSummary, MeetingTitleSource, StepWait, StrayStemsErase,
};
pub use meeting_pipeline::{
    Advance, CalendarMatchRecord, ChainLink, ImportedNoteSource, InputObservation, InputOrigin,
    MeetingHold, NewNoteWrite, NewTranscript, NoMatchReason, NoteHashes, NoteState, NoteStatus,
    NoteWriteOutcome, RefusedNoteWrite, ReprocessRun, Resubmit, RetryChange, StepTarget,
    StoredNoteProjection, StoredTranscript, Submission, TranscriptVerdict, UnreadableProbe,
    WhenDone,
};
pub use meeting_titles::{GeneratedTitleOutcome, MeetingTitle, TitleFailure, UserTitleOutcome};
pub use meetings::{NewMeeting, SpeechMark};
pub use note_revisions::{
    CorrectionFault, KeepsNoteShape, MAX_CORRECTION_TEXT_CHARS, NoteCorrection,
    NoteCorrectionOutcome, NoteRevision, NoteRevisionOrigin, RenderedNote, RenderedNoteOutcome,
    StaleCorrection, StaleReason, StoredCorrection, reapply_corrections,
};
pub use observations::{NewObservation, ObservationWrite};
pub use owner_notes::{
    MAX_OWNER_NOTES_CHARS, OwnerNotes, OwnerNotesFault, OwnerNotesSave, OwnerNotesSaveOutcome,
};
pub use projection_files::{NewProjectionFile, ProjectionFile};
pub use reader_state::ObservationStats;
pub use reminder_deliveries::{OpenCall, OpenCallPause, ReminderClaim, ReminderOutcome};
pub use search::{NoteHit, SearchHit, SearchQuery, SearchTarget};
pub use sources::StoredObservation;
pub use token::{MintError, MintedToken, SecretHash, TOKEN_PREFIX};
pub use token_files::IssueToFileError;
pub use transcript_pages::{TranscriptLine, TranscriptPage};
pub use tray_reads::{GoogleRows, TrayRead, TrayReadLimits, TrayRows};

/// How long a caller waits for a free connection before the call fails.
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONNECTIONS: u32 = 8;

/// A row write that is a no-op when the row exists: re-running an import adds nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded<T> {
    Inserted(T),
    Existing(T),
}

/// A pool of Postgres connections. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Store {
    pool: PgPool,
    call_limits: CallLimits,
    retry_delay: Option<RetryDelayOverride>,
}

impl Store {
    /// Connects to `database_url`. Does not migrate.
    ///
    /// # Errors
    /// Returns [`Error::Unreachable`] when no connection can be opened.
    pub async fn connect(database_url: &str) -> Result<Self> {
        let pool = PgPoolOptions::new()
            .max_connections(MAX_CONNECTIONS)
            .acquire_timeout(ACQUIRE_TIMEOUT)
            .connect(database_url)
            .await?;
        Ok(Self {
            pool,
            call_limits: CallLimits::default(),
            retry_delay: None,
        })
    }

    /// Sets the idle and rejoin limits the call book gives `step`. The server passes its config
    /// here once at start; a store left alone uses [`CallLimits::default`].
    #[must_use]
    pub fn with_call_limits(mut self, call_limits: CallLimits) -> Self {
        self.call_limits = call_limits;
        self
    }

    /// Sets the dev-run delay that replaces each new job retry wait. The server reads it once at
    /// start; a store left alone keeps the retry schedule.
    #[must_use]
    pub fn with_retry_delay(mut self, retry_delay: Option<RetryDelayOverride>) -> Self {
        self.retry_delay = retry_delay;
        self
    }

    /// Applies every migration in `crates/store/migrations` that the database lacks, then pins
    /// the naming line of each call confirmed before pins existed (decision 98). The server
    /// runs this before any intake, so no new line can take a confirmed call's numbers. Returns
    /// the calls left open because a stored line does not parse, for the caller to log.
    ///
    /// # Errors
    /// Returns [`Error::Migrate`] when a migration fails or an applied one changed, and
    /// [`Error::Database`] when a pin fails.
    pub async fn migrate(&self) -> Result<Vec<call_audio::UnreadablePinLine>> {
        sqlx::migrate!().run(&self.pool).await?;
        call_audio::pin_confirmed_calls(&self.pool).await
    }

    /// Moves the `vector` extension to the version of the library Postgres loads. The desktop app
    /// ships its own pgvector, so an app update can bring a newer library than the database's
    /// extension scripts ran for. A database at that version already is left as it is.
    ///
    /// # Errors
    /// Returns [`Error::Database`] when the update fails.
    pub async fn update_vector_extension(&self) -> Result<()> {
        // DDL with no parameters and no rows: the checked `query!` macros add nothing here.
        sqlx::raw_sql("ALTER EXTENSION vector UPDATE")
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// The connection pool, for the pipeline crates that take a `PgPool` (speakers).
    #[must_use]
    pub const fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// One `SELECT 1` round trip: whether the database answers.
    ///
    /// # Errors
    /// Returns [`Error::Database`] when no connection is free or the query fails.
    pub async fn ping(&self) -> Result<()> {
        sqlx::query_scalar!("SELECT 1 AS answer")
            .fetch_one(&self.pool)
            .await?;
        Ok(())
    }
}
