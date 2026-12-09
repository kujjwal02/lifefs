//! The job lifecycle: one stored state per (meeting, step) row, a pure [`step`], the legal moves
//! as a table, and retry delays as data.
//!
//! Rewritten from meeting-capture `crates/jobs` (`state.rs`, `lease.rs`, `retry_schedule.rs`),
//! which derived the state from eight columns of one row per meeting. Here the state is the
//! value, the retry counters sit beside it on the row (decision 19), and each pipeline step is
//! its own job (decision 24).

mod retry;
mod step;
mod table;

use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::{ClosedSet, InputRevision, LeaseToken, PipelineVersion, UnknownVariant};

pub use retry::{
    LEASE_DURATION, LEASE_RENEW_INTERVAL, MAX_LEASE_EXPIRIES, MAX_RUN_TIME, NETWORK_SCHEDULE,
    OUT_OF_RUN_TIME_SCHEDULE, PastSchedule, RESOURCE_HELD_SCHEDULE, RetryCounts, RetrySchedule,
    SWEEP_INTERVAL, TRANSIENT_SCHEDULE,
};
pub use step::{JobTransitionError, Rejection, step};
pub use table::{JOB_TRANSITIONS, JobTransitionRule};

/// Where a job is. Every change goes through [`step`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Job {
    /// Due now; the next free worker leases it.
    Queued,
    /// A worker runs it under `lease`, renewed until `leased_at + MAX_RUN_TIME`.
    Leased {
        lease: LeaseToken,
        leased_at: Timestamp,
        expires_at: Timestamp,
    },
    /// A run failed in a way that may pass; it runs again at `due_at`.
    WaitingRetry {
        wait: WaitKind,
        due_at: Timestamp,
    },
    Succeeded,
    /// It cannot finish. Partial output stays (decision 18).
    Failed {
        kind: FailureKind,
        pipeline_version: PipelineVersion,
    },
    /// A person or a meeting delete stopped it. Final.
    Cancelled,
}

impl Job {
    /// The state without its data: the stored `state` column.
    #[must_use]
    pub fn kind(&self) -> JobState {
        match self {
            Job::Queued => JobState::Queued,
            Job::Leased { .. } => JobState::Leased,
            Job::WaitingRetry { .. } => JobState::WaitingRetry,
            Job::Succeeded => JobState::Succeeded,
            Job::Failed { .. } => JobState::Failed,
            Job::Cancelled => JobState::Cancelled,
        }
    }
}

/// The name of a [`Job`] state, for the `state` column, the transition table and filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum JobState {
    Queued,
    Leased,
    WaitingRetry,
    Succeeded,
    Failed,
    Cancelled,
}

impl ClosedSet for JobState {
    const FIELD: &'static str = "job_state";
}

/// Why a job stopped (decision 18). Each kind has its own way back to `Queued`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum FailureKind {
    /// The retry schedule ran out. A manual retry (`lifefs retry --failed`) queues it again.
    Transient,
    /// The user must act first, such as sign in to a CLI. [`JobEvent::UserActed`] queues it.
    NeedsUser,
    /// A bug. A deploy with another pipeline version queues it again.
    NeedsCodeFix,
}

impl ClosedSet for FailureKind {
    const FIELD: &'static str = "failure_kind";
}

/// What a failed job's own data says about the failure, beside its [`FailureKind`]. The worker
/// sets it from the typed step outcome when it fails the job, so no reader parses `last_error`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum FailureCause {
    /// The step ran into a fault. The owner did nothing wrong, and the job counts as a failure.
    Fault,
    /// The owner's edits refused the note write (decision 141). Nothing failed: the note holds
    /// the owner's text, and "Overwrite my edits" is the way on.
    EditsRefused,
}

impl ClosedSet for FailureCause {
    const FIELD: &'static str = "failure_cause";
}

/// Why a job waits. Each kind has its own counter on the row (decision 19), so lock waits no
/// longer use up extraction retries as in meeting-capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum WaitKind {
    /// An error that may pass, such as a rate limit. Three tries, then `Failed`.
    Transient,
    /// A service could not be reached. Retries never give up.
    Network,
    /// Another process holds what the step needs, such as a call's audio lock.
    ResourceHeld,
    /// The step saved part of its work and ran out of run time. Resumes at once.
    OutOfRunTime,
}

impl ClosedSet for WaitKind {
    const FIELD: &'static str = "wait_kind";
}

/// Which side of the link failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum NetworkFault {
    /// No answer came: offline, a failed lookup, a dropped connection or a timeout.
    Link,
    /// The service answered with an error of its own, such as HTTP 5xx.
    Service,
}

impl ClosedSet for NetworkFault {
    const FIELD: &'static str = "network_fault";
}

/// Whether a failed try saved part of its work. Saved work restarts the network schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum RunProgress {
    SavedWork,
    NoWork,
}

impl ClosedSet for RunProgress {
    const FIELD: &'static str = "run_progress";
}

/// Whether a failure repeats the last one word for word. The caller compares the error text
/// with the row's last error; the text itself never enters `step`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum Recurrence {
    SameAsLast,
    New,
}

impl ClosedSet for Recurrence {
    const FIELD: &'static str = "recurrence";
}

/// What a run reported when it did not succeed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "failure", rename_all = "snake_case")]
pub enum StepFailure {
    Transient,
    Network {
        fault: NetworkFault,
        progress: RunProgress,
        recurrence: Recurrence,
    },
    ResourceHeld,
    OutOfRunTime,
    NeedsUser,
    NeedsCodeFix,
}

/// Everything that can happen to a job. Time comes in with the event, so `step` stays pure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum JobEvent {
    LeaseTaken {
        lease: LeaseToken,
        at: Timestamp,
    },
    LeaseRenewed {
        lease: LeaseToken,
        at: Timestamp,
    },
    /// The worker died or hung: nobody renewed the lease before `expires_at`. The sweeper
    /// sends its own pipeline version, recorded if the job fails for expiring too often.
    LeaseExpired {
        at: Timestamp,
        pipeline_version: PipelineVersion,
    },
    StepSucceeded {
        lease: LeaseToken,
    },
    StepFailed {
        lease: LeaseToken,
        failure: StepFailure,
        pipeline_version: PipelineVersion,
        at: Timestamp,
    },
    RetryDue {
        at: Timestamp,
    },
    /// A new capture or a rewind raised the meeting's input revision.
    InputRevised {
        revision: InputRevision,
    },
    /// The server started with this pipeline version.
    PipelineDeployed {
        version: PipelineVersion,
    },
    /// A fact the step reads beside its input changed on the same revision, such as the
    /// meeting's title, so its finished output is out of date.
    OutputStale,
    /// The user did what a `NeedsUser` failure asked for.
    UserActed,
    ManualRetry,
    CancelRequested,
}

impl JobEvent {
    #[must_use]
    pub fn kind(&self) -> JobEventKind {
        match self {
            JobEvent::LeaseTaken { .. } => JobEventKind::LeaseTaken,
            JobEvent::LeaseRenewed { .. } => JobEventKind::LeaseRenewed,
            JobEvent::LeaseExpired { .. } => JobEventKind::LeaseExpired,
            JobEvent::StepSucceeded { .. } => JobEventKind::StepSucceeded,
            JobEvent::StepFailed { .. } => JobEventKind::StepFailed,
            JobEvent::RetryDue { .. } => JobEventKind::RetryDue,
            JobEvent::InputRevised { .. } => JobEventKind::InputRevised,
            JobEvent::PipelineDeployed { .. } => JobEventKind::PipelineDeployed,
            JobEvent::OutputStale => JobEventKind::OutputStale,
            JobEvent::UserActed => JobEventKind::UserActed,
            JobEvent::ManualRetry => JobEventKind::ManualRetry,
            JobEvent::CancelRequested => JobEventKind::CancelRequested,
        }
    }
}

/// The name of a [`JobEvent`], for the transition table and the `cause` column of
/// `job_transitions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum JobEventKind {
    LeaseTaken,
    LeaseRenewed,
    LeaseExpired,
    StepSucceeded,
    StepFailed,
    RetryDue,
    InputRevised,
    PipelineDeployed,
    OutputStale,
    UserActed,
    ManualRetry,
    CancelRequested,
}

impl ClosedSet for JobEventKind {
    const FIELD: &'static str = "job_event";
}

/// What a job row holds that [`step`] reads and writes: the state, the input revision it works
/// on, and one retry counter per wait kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobProgress {
    pub state: Job,
    pub input_revision: InputRevision,
    pub retry_counts: RetryCounts,
}

impl JobProgress {
    /// A new job on `input_revision`, due now.
    #[must_use]
    pub fn queued(input_revision: InputRevision) -> Self {
        Self {
            state: Job::Queued,
            input_revision,
            retry_counts: RetryCounts::NONE,
        }
    }
}
