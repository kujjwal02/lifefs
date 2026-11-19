//! What the job routes need from the store: the jobs table the inspector reads and the retry
//! button. Separate from [`crate::store_port::ServerStore`], so the worker's port stays as it is.

use lifefs_core::JobId;
pub use lifefs_store::{BundledCall, BundledJob, DebugSnapshot, Journey, JourneySubject};
pub use lifefs_store::{ControlEvent, JobChange, JobFilter, JobSummary, JobTransition};

use crate::api_error::{ApiError, ErrorCode};

/// Why a job call failed. Logged as `error.kind`; no store message reaches a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum JobControlError {
    #[error("the database cannot be reached")]
    Unreachable,
    #[error("no job or meeting has this id")]
    NotFound,
    /// The job's state does not take the event, such as a retry of a job that has not failed.
    #[error("the job state does not take this event")]
    TransitionRefused,
    #[error("an argument is outside its bounds")]
    Invalid,
    #[error("the store failed")]
    Internal,
}

impl JobControlError {
    /// The `error.kind` log value.
    #[must_use]
    pub const fn kind(self) -> &'static str {
        match self {
            Self::Unreachable => "store_unreachable",
            Self::NotFound => "job_not_found",
            Self::TransitionRefused => "transition_refused",
            Self::Invalid => "store_invalid_argument",
            Self::Internal => "store_internal",
        }
    }
}

/// Logs the failure kind and turns it into the client's error.
pub fn job_failure(error: JobControlError) -> ApiError {
    tracing::warn!(error.kind = error.kind(), "job store call failed");
    match error {
        JobControlError::Unreachable => {
            ApiError::new(ErrorCode::Unavailable, "The database cannot be reached.")
        }
        JobControlError::NotFound => {
            ApiError::new(ErrorCode::NotFound, "No job or meeting has this id.")
        }
        JobControlError::TransitionRefused => ApiError::new(
            ErrorCode::Conflict,
            "The job is not in a state that takes a retry. Only a failed job does.",
        ),
        JobControlError::Invalid => ApiError::new(
            ErrorCode::InvalidParams,
            "An argument is outside its bounds.",
        ),
        JobControlError::Internal => ApiError::new(
            ErrorCode::Internal,
            "The store failed. The server log has the kind.",
        ),
    }
}

#[async_trait::async_trait]
pub trait JobControl: Send + Sync + 'static {
    /// Jobs matching `filter`, the most recently changed first.
    async fn list_jobs(&self, filter: JobFilter) -> Result<Vec<JobSummary>, JobControlError>;

    /// One job.
    async fn job(&self, job: JobId) -> Result<JobSummary, JobControlError>;

    /// Sends `ManualRetry`. [`JobControlError::TransitionRefused`] unless the job failed.
    async fn retry_job(&self, job: JobId) -> Result<JobChange, JobControlError>;

    /// Every transition of one job, oldest first.
    async fn job_transitions(&self, job: JobId) -> Result<Vec<JobTransition>, JobControlError>;

    /// A call's meetings, observation counts and each job with its transitions.
    async fn journey(&self, subject: &JourneySubject) -> Result<Journey, JobControlError>;

    /// Every open call and the `recent_call_limit` newest, the jobs still moving or failed and
    /// the listed calls' jobs, each with its transitions, and every source state. One snapshot.
    async fn debug_snapshot(
        &self,
        recent_call_limit: u32,
    ) -> Result<DebugSnapshot, JobControlError>;
}
