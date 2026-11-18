//! lifefs domain types: ids, closed enums, the common transcript format and the job lifecycle.
//!
//! No IO. The only code that touches the outside world is id minting (clock and random source),
//! which callers run in the shell, never inside a `step` function.

mod closed_set;
mod ids;
mod job;
mod kinds;
pub mod legacy;
mod transcript;

pub use closed_set::{ClosedSet, UnknownVariant, VariantArray};
pub use ids::{
    DeviceId, InputRevision, InvalidId, JobId, LeaseToken, MeetingId, ObservationId, TokenId,
};
pub use job::{
    FailureKind, JOB_TRANSITIONS, Job, JobEvent, JobEventKind, JobProgress, JobState,
    JobTransitionError, JobTransitionRule, LEASE_DURATION, LEASE_RENEW_INTERVAL,
    MAX_LEASE_EXPIRIES, MAX_RUN_TIME, NETWORK_SCHEDULE, NetworkFault, OUT_OF_RUN_TIME_SCHEDULE,
    PastSchedule, RESOURCE_HELD_SCHEDULE, Recurrence, Rejection, RetryCounts, RetrySchedule,
    RunProgress, SWEEP_INTERVAL, StepFailure, TRANSIENT_SCHEDULE, WaitKind, step,
};
pub use kinds::{InvalidPipelineVersion, JobKind, PipelineVersion, SourceKind, TokenScope};
pub use transcript::{
    Attendee, ChatMessage, HuddleHealth, Platform, Segment, SlackHuddle, SpeakerNaming, Transcript,
    TranscriptOrigin,
};
