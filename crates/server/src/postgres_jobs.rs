//! [`JobControl`] over the Postgres store.

use lifefs_core::JobId;
use lifefs_store::Error;

use crate::job_port::{
    ControlEvent, DebugSnapshot, JobChange, JobControl, JobControlError, JobFilter, JobSummary,
    JobTransition, Journey, JourneySubject,
};
use crate::postgres_store::PostgresStore;

/// The server's view of a store failure. The store decided reachability once, at its edge.
impl From<Error> for JobControlError {
    fn from(error: Error) -> Self {
        match error {
            Error::JobNotFound(_) | Error::MeetingNotFound(_) | Error::CallNotFound(_) => {
                JobControlError::NotFound
            }
            Error::Transition(_) | Error::CallTransition(_) | Error::CallMediaTransition(_) => {
                JobControlError::TransitionRefused
            }
            Error::Invalid { .. } => JobControlError::Invalid,
            Error::Unreachable(_) => JobControlError::Unreachable,
            Error::Database(_)
            | Error::Migrate(_)
            | Error::LeaseLost
            | Error::StoredVariant(_)
            | Error::StoredPipelineVersion(_)
            | Error::Corrupt { .. }
            | Error::UnknownLineType(_)
            | Error::Json(_)
            | Error::TimeRange { .. }
            | Error::ImportedSecretConflict { .. }
            | Error::Settings(_) => JobControlError::Internal,
        }
    }
}

#[async_trait::async_trait]
impl JobControl for PostgresStore {
    async fn list_jobs(&self, filter: JobFilter) -> Result<Vec<JobSummary>, JobControlError> {
        self.0
            .list_recent_jobs(filter)
            .await
            .map_err(JobControlError::from)
    }

    async fn job(&self, job: JobId) -> Result<JobSummary, JobControlError> {
        self.0.job(job).await.map_err(JobControlError::from)
    }

    async fn retry_job(&self, job: JobId) -> Result<JobChange, JobControlError> {
        self.0
            .send(job, ControlEvent::ManualRetry)
            .await
            .map_err(JobControlError::from)
    }

    async fn job_transitions(&self, job: JobId) -> Result<Vec<JobTransition>, JobControlError> {
        // `job_history` of an unknown id is an empty list; the lookup gives the 404.
        self.job(job).await?;
        self.0.job_history(job).await.map_err(JobControlError::from)
    }

    async fn journey(&self, subject: &JourneySubject) -> Result<Journey, JobControlError> {
        self.0.journey(subject).await.map_err(JobControlError::from)
    }

    async fn debug_snapshot(
        &self,
        recent_call_limit: u32,
    ) -> Result<DebugSnapshot, JobControlError> {
        self.0
            .debug_snapshot(recent_call_limit)
            .await
            .map_err(JobControlError::from)
    }
}
