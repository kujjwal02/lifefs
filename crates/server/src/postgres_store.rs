//! [`ServerStore`] over the Postgres store.

use std::collections::BTreeSet;

use lifefs_core::{Job, JobKind, JobTransitionError, PipelineVersion, Rejection, StepFailure};
use lifefs_store::{Error, SecretHash, Store, UnreadableProbe};

use crate::store_port::{
    ActiveToken, JobLease, NewObservation, ObservationWrite, SearchHit, SearchQuery, ServerStore,
    StoreError,
};

pub struct PostgresStore(pub Store);

/// The server's view of a store failure. The store decided reachability once, at its edge.
impl From<Error> for StoreError {
    fn from(error: Error) -> Self {
        match error {
            Error::LeaseLost => StoreError::LeaseLost,
            Error::Transition(JobTransitionError {
                reason: Rejection::RunTimeOver,
                ..
            }) => StoreError::RunTimeOver,
            Error::Unreachable(_) => StoreError::Unreachable,
            Error::Database(_)
            | Error::Migrate(_)
            | Error::Transition(_)
            | Error::JobNotFound(_)
            | Error::MeetingNotFound(_)
            | Error::CallNotFound(_)
            | Error::CallTransition(_)
            | Error::CallMediaTransition(_)
            | Error::StoredVariant(_)
            | Error::StoredPipelineVersion(_)
            | Error::Corrupt { .. }
            | Error::UnknownLineType(_)
            | Error::Invalid { .. }
            | Error::Json(_)
            | Error::TimeRange { .. }
            | Error::ImportedSecretConflict { .. }
            | Error::Settings(_) => StoreError::Internal,
        }
    }
}

#[async_trait::async_trait]
impl ServerStore for PostgresStore {
    async fn check_reachable(&self) -> Result<(), StoreError> {
        self.0.ping().await.map_err(StoreError::from)
    }

    async fn active_token(&self, hash: &SecretHash) -> Result<Option<ActiveToken>, StoreError> {
        let token = self.0.active_token(hash).await.map_err(StoreError::from)?;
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
        self.0
            .put_observation(observation)
            .await
            .map_err(StoreError::from)
    }

    async fn search(&self, query: &SearchQuery) -> Result<Vec<SearchHit>, StoreError> {
        self.0.search(query).await.map_err(StoreError::from)
    }

    async fn lease_next(
        &self,
        kinds: &BTreeSet<JobKind>,
        version: &PipelineVersion,
    ) -> Result<Option<JobLease>, StoreError> {
        let kinds: Vec<JobKind> = kinds.iter().copied().collect();
        self.0
            .lease_next(&kinds, version)
            .await
            .map_err(StoreError::from)
    }

    async fn renew(&self, lease: &mut JobLease) -> Result<(), StoreError> {
        self.0.renew(lease).await.map_err(StoreError::from)
    }

    async fn succeed(&self, lease: &JobLease) -> Result<(), StoreError> {
        self.0.succeed(lease).await.map_err(StoreError::from)
    }

    async fn deploy(
        &self,
        version: &PipelineVersion,
        unreadable_now: &UnreadableProbe,
    ) -> Result<u64, StoreError> {
        self.0
            .deploy(version, unreadable_now)
            .await
            .map_err(StoreError::from)
    }

    async fn expire_leases(&self, version: &PipelineVersion) -> Result<u64, StoreError> {
        self.0
            .expire_leases(version)
            .await
            .map_err(StoreError::from)
    }

    async fn mark_transcript_only_notes_due(&self) -> Result<u64, StoreError> {
        self.0
            .mark_transcript_only_notes_due()
            .await
            .map_err(StoreError::from)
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
            .map_err(StoreError::from)
    }
}
