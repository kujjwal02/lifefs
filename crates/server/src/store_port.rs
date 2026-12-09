//! What the server needs from the store, and nothing more. The handlers and the worker see only
//! this trait; [`crate::postgres_store`] implements it over `lifefs_store::Store`. Plain data
//! types come from `lifefs-store` as they are.

use std::collections::BTreeSet;

use lifefs_core::{DeviceId, Job, JobKind, PipelineVersion, StepFailure, TokenId, TokenScope};
use lifefs_store::SecretHash;
pub use lifefs_store::{
    JobLease, NewObservation, ObservationWrite, SearchHit, SearchQuery, SearchTarget,
    UnreadableProbe,
};

/// Why a store call failed. The server maps it to an [`crate::api_error::ErrorCode`] and logs
/// the variant as `error.kind`; no store message reaches a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    #[error("the database cannot be reached")]
    Unreachable,
    /// A worker's lease expired or another worker took the job; its events are refused.
    #[error("the job lease is lost")]
    LeaseLost,
    /// The run passed `MAX_RUN_TIME`, so the lease is not renewed. The lease still holds until
    /// it expires, so the worker records the run as a step failure.
    #[error("the run passed its maximum run time")]
    RunTimeOver,
    #[error("the store failed")]
    Internal,
}

impl StoreError {
    /// The `error.kind` log value.
    #[must_use]
    pub const fn kind(self) -> &'static str {
        match self {
            Self::Unreachable => "store_unreachable",
            Self::LeaseLost => "lease_lost",
            Self::RunTimeOver => "run_time_over",
            Self::Internal => "store_internal",
        }
    }
}

/// An active token. Revoked tokens are never returned.
#[derive(Debug, Clone)]
pub struct ActiveToken {
    pub id: TokenId,
    pub scopes: BTreeSet<TokenScope>,
    /// The device a `Device` token belongs to.
    pub device: Option<DeviceId>,
}

#[async_trait::async_trait]
pub trait ServerStore: Send + Sync + 'static {
    /// One round trip to the database.
    async fn check_reachable(&self) -> Result<(), StoreError>;

    async fn active_token(&self, hash: &SecretHash) -> Result<Option<ActiveToken>, StoreError>;

    async fn put_observation(
        &self,
        observation: &NewObservation,
    ) -> Result<ObservationWrite, StoreError>;

    async fn search(&self, query: &SearchQuery) -> Result<Vec<SearchHit>, StoreError>;

    /// The next due job of one of `kinds`, leased to the caller, or `None` when none is due.
    /// Jobs of other kinds stay queued. `version` is recorded if an expired lease fails a job.
    async fn lease_next(
        &self,
        kinds: &BTreeSet<JobKind>,
        version: &PipelineVersion,
    ) -> Result<Option<JobLease>, StoreError>;

    /// Extends the lease and updates `expires_at`. [`StoreError::RunTimeOver`] once the run
    /// passed `MAX_RUN_TIME`.
    async fn renew(&self, lease: &mut JobLease) -> Result<(), StoreError>;

    async fn succeed(&self, lease: &JobLease) -> Result<(), StoreError>;

    /// Queues again every `NeedsCodeFix` job that failed on another pipeline version, and every
    /// transcript whose unreadable bodies `unreadable_now` counts fewer of. Returns how many.
    async fn deploy(
        &self,
        version: &PipelineVersion,
        unreadable_now: &UnreadableProbe,
    ) -> Result<u64, StoreError>;

    /// Steps every lease that ran out, so job lists show the truth. Returns how many.
    async fn expire_leases(&self, version: &PipelineVersion) -> Result<u64, StoreError>;

    /// Queues the extract job of every transcript-only note. A held meeting stays due for the
    /// pipeline sweep. Returns how many jobs it queued.
    async fn queue_transcript_only_notes(&self) -> Result<u64, StoreError>;

    /// Records the failure; `last_error` is compared with the previous one and never logged.
    async fn fail(
        &self,
        lease: &JobLease,
        failure: StepFailure,
        last_error: &str,
        version: &PipelineVersion,
    ) -> Result<Job, StoreError>;
}
