//! [`ServerStore`] over the Postgres store.

use std::collections::BTreeSet;

use lifefs_core::{Job, JobKind, JobTransitionError, PipelineVersion, Rejection, StepFailure};
use lifefs_store::{Error, SecretHash, Store};

use crate::store_port::{
    ActiveToken, JobLease, NewObservation, ObservationWrite, SearchHit, SearchQuery, ServerStore,
    StoreError,
};

pub struct PostgresStore(pub Store);

/// Whether the database could not be reached, as opposed to refusing a statement.
pub(crate) const fn is_unreachable(database: &sqlx::Error) -> bool {
    matches!(
        database,
        sqlx::Error::Io(_)
            | sqlx::Error::Tls(_)
            | sqlx::Error::PoolTimedOut
            | sqlx::Error::PoolClosed
            | sqlx::Error::WorkerCrashed
    )
}

fn classify(error: Error) -> StoreError {
    match error {
        Error::LeaseLost => StoreError::LeaseLost,
        Error::Transition(JobTransitionError {
            reason: Rejection::RunTimeOver,
            ..
        }) => StoreError::RunTimeOver,
        Error::Database(database) => {
            if is_unreachable(&database) {
                StoreError::Unreachable
            } else {
                StoreError::Internal
            }
        }
        Error::Migrate(_)
        | Error::Transition(_)
        | Error::JobNotFound(_)
        | Error::MeetingNotFound(_)
        | Error::CallNotFound(_)
        | Error::CallTransition(_)
        | Error::SourceConnectionTransition(_)
        | Error::StoredVariant(_)
        | Error::StoredPipelineVersion(_)
        | Error::Corrupt { .. }
        | Error::Invalid { .. }
        | Error::Json(_)
        | Error::TimeRange { .. }
        | Error::ImportedSecretConflict { .. }
        | Error::Settings(_) => StoreError::Internal,
    }
}

#[async_trait::async_trait]
impl ServerStore for PostgresStore {
    async fn check_reachable(&self) -> Result<(), StoreError> {
        self.0.ping().await.map_err(classify)
    }

    async fn active_token(&self, hash: &SecretHash) -> Result<Option<ActiveToken>, StoreError> {
        let token = self.0.active_token(hash).await.map_err(classify)?;
        Ok(token.map(|token| ActiveToken {
            id: token.id,
            scopes: token.grant.scopes().clone(),
            device: token.grant.device(),
        }))
    }

    async fn put_observation(
        &self,
        observation: &NewObservation,
    ) -> Result<ObservationWrite, StoreError> {
        self.0.put_observation(observation).await.map_err(classify)
    }

    async fn search(&self, query: &SearchQuery) -> Result<Vec<SearchHit>, StoreError> {
        self.0.search(query).await.map_err(classify)
    }

    async fn lease_next(
        &self,
        kinds: &BTreeSet<JobKind>,
        version: &PipelineVersion,
    ) -> Result<Option<JobLease>, StoreError> {
        let kinds: Vec<JobKind> = kinds.iter().copied().collect();
        self.0.lease_next(&kinds, version).await.map_err(classify)
    }

    async fn renew(&self, lease: &mut JobLease) -> Result<(), StoreError> {
        self.0.renew(lease).await.map_err(classify)
    }

    async fn succeed(&self, lease: &JobLease) -> Result<(), StoreError> {
        self.0.succeed(lease).await.map_err(classify)
    }

    async fn deploy(&self, version: &PipelineVersion) -> Result<u64, StoreError> {
        self.0.deploy(version).await.map_err(classify)
    }

    async fn expire_leases(&self, version: &PipelineVersion) -> Result<u64, StoreError> {
        self.0.expire_leases(version).await.map_err(classify)
    }

    async fn fail(
        &self,
        lease: &JobLease,
        failure: StepFailure,
        last_error: &str,
        version: &PipelineVersion,
    ) -> Result<Job, StoreError> {
        self.0
            .fail(lease, failure, last_error, version)
            .await
            .map_err(classify)
    }
}
