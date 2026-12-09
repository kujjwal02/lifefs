//! lifefs domain types: ids, closed enums, the common transcript format, and the job, call and
//! source connection lifecycles. Each lifecycle's `step` lives in its module: [`step`] for jobs,
//! [`call::step`], [`connection::step`], [`call_media::step`] and [`chat_step`].
//!
//! No IO. The only code that touches the outside world is id minting (clock and random source),
//! which callers run in the shell, never inside a `step` function.

pub mod call;
mod call_audio;
pub mod call_media;
pub mod chat;
mod closed_set;
pub mod connection;
mod google_account;
mod ids;
mod job;
mod kinds;
pub mod legacy;
mod media_link;
mod media_manifest;
mod pause;
pub mod reminder;
pub mod speaker;
mod stt_proxy;
mod transcript;
mod transcript_sha;
mod transcription_source;

pub use call::{
    CALL_TRANSITIONS, Call, CallEndReason, CallEvent, CallEventKind, CallLimits, CallLine,
    CallRejection, CallSession, CallSignal, CallState, CallTransitionError, CallTransitionRule,
    EndKind, EndPrecision, IdleFloor, IdleTimeoutBelowFloor, LineClass, LineContent, LineIntake,
    SessionSpan, SourceEndReason, WithheldLine, idle_settle_end, latest_session_end,
    meeting_boundary,
};
pub use call_audio::{
    CallAudioLine, CallFolderName, CallFolderNameError, CallKey, CallKeyError, HeardAs, Stem,
    SttProvider, TRANSCRIPT_WINDOW_MS, TimedWord, WindowAudio, WindowSpan,
};
pub use call_media::{
    CallMedia, CallMediaError, CallMediaEvent, CaptureEnd, FragmentsKept, FragmentsReport,
    MediaFile, MediaManifest, MediaPath, MediaPathError, MediaRole, PurgeKept, Sha256Hex,
    Sha256HexError, VideoPresence, stem_segment_of,
};
pub use chat::{ChatTurn, ChatTurnError, ChatTurnEvent, chat_step};
pub use closed_set::{ClosedSet, UnknownVariant, VariantArray};
pub use connection::{
    AuthProblem, PullFault, SOURCE_CONNECTION_TRANSITIONS, SourceConnection, SourceConnectionEvent,
    SourceConnectionEventKind, SourceConnectionState, SourceConnectionTransitionError,
    SourceConnectionTransitionRule,
};
pub use google_account::{
    DriveCopy, GoogleEmail, GoogleEmailError, GoogleUse, GrantScopes, GrantToken, UseSwitch,
};
pub use ids::{
    CallId, ChatId, DeviceId, DriveFileId, DriveFileIdError, InputRevision, InvalidId, JobId,
    LeaseToken, MeetingId, ObservationId, TokenId,
};
pub use job::{
    FailureCause, FailureKind, JOB_TRANSITIONS, Job, JobEvent, JobEventKind, JobProgress, JobState,
    JobTransitionError, JobTransitionRule, LEASE_DURATION, LEASE_RENEW_INTERVAL,
    MAX_LEASE_EXPIRIES, MAX_RUN_TIME, NETWORK_SCHEDULE, NetworkFault, OUT_OF_RUN_TIME_SCHEDULE,
    PastSchedule, RESOURCE_HELD_SCHEDULE, Recurrence, Rejection, RetryCounts, RetrySchedule,
    RunProgress, SWEEP_INTERVAL, StepFailure, TRANSIENT_SCHEDULE, WaitKind, step,
};
pub use kinds::{
    ChainScope, InvalidPipelineVersion, JobKind, PipelineVersion, SourceKind, TokenScope,
};
pub use media_link::{MediaLink, MediaLinkError, MediaTarget};
pub use pause::{
    CallAdmission, PauseSpan, SourcePause, SourcePauseEvent, SourcePauseTransitionError,
};
pub use speaker::{Separation, SpeakerIdentity, SpeakerTurn, VOICE_EMBEDDING_DIMS, VoiceEmbedding};
pub use stt_proxy::UPSTREAM_HEADER;
pub use transcript::{
    Attendee, CaptionRefusal, CaptionVerdict, ChatMessage, HuddleHealth, Platform, Segment,
    SlackHuddle, SpeakerNaming, Transcript, TranscriptOrigin,
};
pub use transcript_sha::{TranscriptSha256, TranscriptSha256Error};
pub use transcription_source::{FallbackReason, TranscriptionSource};
