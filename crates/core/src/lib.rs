//! lifefs domain types: ids, closed enums, the common transcript format, and the job, call and
//! source connection lifecycles. Each lifecycle's `step` lives in its module: [`step`] for jobs,
//! [`call::step`] and [`connection::step`].
//!
//! No IO. The only code that touches the outside world is id minting (clock and random source),
//! which callers run in the shell, never inside a `step` function.

pub mod call;
mod call_audio;
mod closed_set;
pub mod connection;
mod ids;
mod job;
mod kinds;
pub mod legacy;
mod media_link;
pub mod reminder;
mod transcript;

pub use call::{
    CALL_TRANSITIONS, Call, CallEndReason, CallEvent, CallEventKind, CallLimits, CallLine,
    CallRejection, CallSignal, CallState, CallTransitionError, CallTransitionRule, EndKind,
    EndPrecision, LineClass, LineIntake, SourceEndReason, latest_session_end,
};
pub use call_audio::{
    CallAudioLine, CallKey, CallKeyError, Stem, SttProvider, TRANSCRIPT_WINDOW_MS, TimedWord,
};
pub use closed_set::{ClosedSet, UnknownVariant, VariantArray};
pub use connection::{
    AuthProblem, PullFault, SOURCE_CONNECTION_TRANSITIONS, SourceConnection, SourceConnectionEvent,
    SourceConnectionEventKind, SourceConnectionState, SourceConnectionTransitionError,
    SourceConnectionTransitionRule,
};
pub use ids::{
    CallId, DeviceId, InputRevision, InvalidId, JobId, LeaseToken, MeetingId, ObservationId,
    TokenId,
};
pub use job::{
    FailureKind, JOB_TRANSITIONS, Job, JobEvent, JobEventKind, JobProgress, JobState,
    JobTransitionError, JobTransitionRule, LEASE_DURATION, LEASE_RENEW_INTERVAL,
    MAX_LEASE_EXPIRIES, MAX_RUN_TIME, NETWORK_SCHEDULE, NetworkFault, OUT_OF_RUN_TIME_SCHEDULE,
    PastSchedule, RESOURCE_HELD_SCHEDULE, Recurrence, Rejection, RetryCounts, RetrySchedule,
    RunProgress, SWEEP_INTERVAL, StepFailure, TRANSIENT_SCHEDULE, WaitKind, step,
};
pub use kinds::{InvalidPipelineVersion, JobKind, PipelineVersion, SourceKind, TokenScope};
pub use media_link::{
    MediaLink, MediaLinkError, MediaLinkScheme, MediaTarget, VIDEO_FILE_NAME, stem_file_name,
};
pub use transcript::{
    Attendee, ChatMessage, HuddleHealth, Platform, Segment, SlackHuddle, SpeakerNaming, Transcript,
    TranscriptOrigin,
};
