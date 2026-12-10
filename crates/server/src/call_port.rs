//! What the call routes, the idle sweeper and the start-up need from the store. Separate from
//! [`crate::store_port::ServerStore`], so the job worker's port stays as it is.

use jiff::Timestamp;
pub use lifefs_core::CallId;
use lifefs_core::{CallAudioLine, CallKey, PipelineVersion, SourceConnectionEvent, SourceKind};
pub use lifefs_source_sdk::{ConnectionKey, StoredConnection};
pub use lifefs_store::call_audio::AudioLineWrite;
pub use lifefs_store::{
    CallIntake, CallRecord, CallTransitionRecord, CaptureCall, IdleSweep, IntakeOpen, NoteProgress,
    NoteState as StoredNoteState, RecentCall, SessionStop,
};

use crate::api_error::{ApiError, ErrorCode};
use crate::store_port::{NewObservation, ObservationWrite};

/// Why a call book or source call failed. Logged as `error.kind`; no store message reaches a
/// client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CallStoreError {
    #[error("the database cannot be reached")]
    Unreachable,
    #[error("no call has this id")]
    CallNotFound,
    /// The lifecycle does not take the event in its current state, such as Stop on an ended
    /// call.
    #[error("the state does not take this event")]
    TransitionRefused,
    #[error("an argument is outside its bounds")]
    Invalid,
    #[error("the store failed")]
    Internal,
}

impl CallStoreError {
    /// The `error.kind` log value.
    #[must_use]
    pub const fn kind(self) -> &'static str {
        match self {
            Self::Unreachable => "store_unreachable",
            Self::CallNotFound => "call_not_found",
            Self::TransitionRefused => "transition_refused",
            Self::Invalid => "store_invalid_argument",
            Self::Internal => "store_internal",
        }
    }
}

/// Logs the failure kind and turns it into the client's error.
pub fn call_failure(error: CallStoreError) -> ApiError {
    tracing::warn!(error.kind = error.kind(), "call store call failed");
    match error {
        CallStoreError::Unreachable => {
            ApiError::new(ErrorCode::Unavailable, "The database cannot be reached.")
        }
        CallStoreError::CallNotFound => ApiError::new(ErrorCode::NotFound, "No call has this id."),
        CallStoreError::TransitionRefused => ApiError::new(
            ErrorCode::Conflict,
            "The current state does not take this event, for example the call already ended.",
        ),
        CallStoreError::Invalid => ApiError::new(
            ErrorCode::InvalidParams,
            "An argument is outside its bounds.",
        ),
        CallStoreError::Internal => ApiError::new(
            ErrorCode::Internal,
            "The store failed. The server log has the kind.",
        ),
    }
}

#[async_trait::async_trait]
pub trait CallStore: Send + Sync + 'static {
    /// Stores the observation and moves its call in one transaction.
    async fn put_call_observation(
        &self,
        observation: &NewObservation,
        intake: &CallIntake,
        version: &PipelineVersion,
    ) -> Result<ObservationWrite, CallStoreError>;

    /// Stores a `call-audio` observation whose body is `line`. A new `transcripts_complete`
    /// line queues its meeting's transcribe step again in the same transaction.
    async fn put_call_audio(
        &self,
        observation: &NewObservation,
        line: &CallAudioLine,
    ) -> Result<AudioLineWrite, CallStoreError>;

    /// A user Stop at `pressed_at`, capped at the server's clock, or at the server's time when
    /// the caller sends none.
    async fn stop_call(
        &self,
        id: CallId,
        pressed_at: Option<Timestamp>,
        version: &PipelineVersion,
    ) -> Result<CallRecord, CallStoreError>;

    /// A user Stop at `pressed_at` of the call that held a session of `source` at the press, for
    /// a client that never saw the call listed (decision 118). A later call the session moved
    /// into stays open.
    async fn stop_session(
        &self,
        source: SourceKind,
        session_id: &str,
        pressed_at: Timestamp,
        version: &PipelineVersion,
    ) -> Result<SessionStop, CallStoreError>;

    /// Ends open calls idle for the configured idle timeout while the intake was open that long too.
    async fn end_idle_calls(
        &self,
        version: &PipelineVersion,
        intake: IntakeOpen,
    ) -> Result<IdleSweep, CallStoreError>;

    async fn live_calls(&self) -> Result<Vec<CallRecord>, CallStoreError>;

    async fn recent_calls(&self, limit: u32) -> Result<Vec<RecentCall>, CallStoreError>;

    async fn call_transitions(
        &self,
        id: CallId,
    ) -> Result<Vec<CallTransitionRecord>, CallStoreError>;

    /// The call that owns a capture of `key` whose last sample is at `capture_ended_at`, with
    /// its input lines, as it stands at `now` (decision 151).
    async fn capture_call(
        &self,
        key: &CallKey,
        capture_ended_at: Timestamp,
        now: Timestamp,
    ) -> Result<CaptureCall, CallStoreError>;

    /// Every source connection, by source kind and account.
    async fn source_connections(
        &self,
    ) -> Result<Vec<(ConnectionKey, StoredConnection)>, CallStoreError>;

    async fn put_reader_state(
        &self,
        source: SourceKind,
        reader_state: &serde_json::Value,
    ) -> Result<(), CallStoreError>;

    /// Applies a pause or resume to every connection of a cloud `source`. Returns how many
    /// connections it touched; 0 means the source has none.
    async fn apply_source_pause(
        &self,
        source: SourceKind,
        event: &SourceConnectionEvent,
    ) -> Result<usize, CallStoreError>;
}
