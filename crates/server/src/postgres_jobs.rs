//! [`JobControl`] over the Postgres store.

use lifefs_core::JobId;
use lifefs_store::Error;

use crate::job_port::{
    ControlEvent, DebugSnapshot, JobChange, JobControl, JobControlError, JobFilter, JobSummary,
    JobTransition, Journey, JourneySubject,
};
use crate::postgres_store::PostgresStore;

fn classify(error: Error) -> JobControlError {
    match error {
        Error::JobNotFound(_) | Error::MeetingNotFound(_) | Error::CallNotFound(_) => {
            JobControlError::NotFound
        }
        Error::Transition(_) | Error::CallTransition(_) => JobControlError::TransitionRefused,
        Error::Invalid { .. } => JobControlError::Invalid,
        Error::Database(database) => {
            let is_unreachable = matches!(
                database,
                sqlx::Error::Io(_)
                    | sqlx::Error::Tls(_)
                    | sqlx::Error::PoolTimedOut
                    | sqlx::Error::PoolClosed
                    | sqlx::Error::WorkerCrashed
            );
            if is_unreachable {
                JobControlError::Unreachable
            } else {
                JobControlError::Internal
            }
        }
        Error::Migrate(_)
        | Error::LeaseLost
        | Error::StoredVariant(_)
        | Error::StoredPipelineVersion(_)
        | Error::Corrupt { .. }
        | Error::Json(_)
        | Error::TimeRange { .. }
        | Error::ImportedSecretConflict { .. }
        | Error::Settings(_) => JobControlError::Internal,
    }
}

#[async_trait::async_trait]
impl JobControl for PostgresStore {
    async fn list_jobs(&self, filter: JobFilter) -> Result<Vec<JobSummary>, JobControlError> {
        self.0.list_recent_jobs(filter).await.map_err(classify)
    }

    async fn job(&self, job: JobId) -> Result<JobSummary, JobControlError> {
        self.0.job(job).await.map_err(classify)
    }

    async fn retry_job(&self, job: JobId) -> Result<JobChange, JobControlError> {
        self.0
            .send(job, ControlEvent::ManualRetry)
            .await
            .map_err(classify)
    }

    async fn job_transitions(&self, job: JobId) -> Result<Vec<JobTransition>, JobControlError> {
        // `job_history` of an unknown id is an empty list; the lookup gives the 404.
        self.job(job).await?;
        self.0.job_history(job).await.map_err(classify)
    }

    async fn journey(&self, subject: &JourneySubject) -> Result<Journey, JobControlError> {
        self.0.journey(subject).await.map_err(classify)
    }

    async fn debug_snapshot(
        &self,
        recent_call_limit: u32,
    ) -> Result<DebugSnapshot, JobControlError> {
        self.0
            .debug_snapshot(recent_call_limit)
            .await
            .map_err(classify)
    }
}
