//! [`CallStore`] over the Postgres store.

use jiff::Timestamp;
use lifefs_core::{
    CallAudioLine, CallTransitionError, ClosedSet as _, PipelineVersion, SourceConnectionEvent,
    SourceKind, VariantArray as _,
};
use lifefs_source_sdk::SourceRepository as _;
use lifefs_store::Error;

use crate::call_port::{
    AudioLineWrite, CallId, CallIntake, CallRecord, CallStore, CallStoreError,
    CallTransitionRecord, ConnectionKey, IdleSweep, IntakeOpen, RecentCall, StoredConnection,
};
use crate::postgres_store::PostgresStore;
use crate::store_port::{NewObservation, ObservationWrite};

/// The server's view of a store failure. The store decided reachability once, at its edge.
impl From<Error> for CallStoreError {
    fn from(error: Error) -> Self {
        match error {
            Error::CallNotFound(_) => CallStoreError::CallNotFound,
            Error::CallTransition(_) | Error::CallMediaTransition(_) => {
                CallStoreError::TransitionRefused
            }
            Error::Invalid { .. } => CallStoreError::Invalid,
            Error::Unreachable(_) => CallStoreError::Unreachable,
            Error::Database(_)
            | Error::Migrate(_)
            | Error::LeaseLost
            | Error::Transition(_)
            | Error::JobNotFound(_)
            | Error::MeetingNotFound(_)
            | Error::StoredVariant(_)
            | Error::StoredPipelineVersion(_)
            | Error::Corrupt { .. }
            | Error::Json(_)
            | Error::TimeRange { .. }
            | Error::ImportedSecretConflict { .. }
            | Error::Settings(_) => CallStoreError::Internal,
        }
    }
}

#[async_trait::async_trait]
impl CallStore for PostgresStore {
    async fn put_call_observation(
        &self,
        observation: &NewObservation,
        intake: &CallIntake,
        version: &PipelineVersion,
    ) -> Result<ObservationWrite, CallStoreError> {
        let written = self
            .0
            .put_call_observation(observation, intake, version)
            .await
            .map_err(CallStoreError::from)?;
        if let Some(refused) = &written.refused_settle {
            log_refused_settle(refused.call, &refused.error);
        }
        Ok(written.observation)
    }

    async fn put_call_audio(
        &self,
        observation: &NewObservation,
        line: &CallAudioLine,
    ) -> Result<AudioLineWrite, CallStoreError> {
        lifefs_store::call_audio::put_line(&self.0, observation, line)
            .await
            .map_err(CallStoreError::from)
    }

    async fn stop_call(
        &self,
        id: CallId,
        version: &PipelineVersion,
    ) -> Result<CallRecord, CallStoreError> {
        self.0
            .stop_call(id, version)
            .await
            .map_err(CallStoreError::from)
    }

    async fn end_idle_calls(
        &self,
        version: &PipelineVersion,
        intake: IntakeOpen,
    ) -> Result<IdleSweep, CallStoreError> {
        let sweep = self
            .0
            .end_idle_calls(version, intake)
            .await
            .map_err(CallStoreError::from)?;
        for refused in &sweep.refused_settles {
            log_refused_settle(refused.call, &refused.error);
        }
        Ok(sweep)
    }

    async fn live_calls(&self) -> Result<Vec<CallRecord>, CallStoreError> {
        self.0.live_calls().await.map_err(CallStoreError::from)
    }

    async fn recent_calls(&self, limit: u32) -> Result<Vec<RecentCall>, CallStoreError> {
        self.0
            .recent_calls(limit)
            .await
            .map_err(CallStoreError::from)
    }

    async fn call_transitions(
        &self,
        id: CallId,
    ) -> Result<Vec<CallTransitionRecord>, CallStoreError> {
        self.0
            .call_transitions(id)
            .await
            .map_err(CallStoreError::from)
    }

    async fn source_connections(
        &self,
    ) -> Result<Vec<(ConnectionKey, StoredConnection)>, CallStoreError> {
        let mut connections = self.0.connections().await.map_err(CallStoreError::from)?;
        // A desktop source gets a stored row only from a pause or a reader cursor, so Meet had
        // none and "Pause all" and the settings pane skipped it. Every desktop source is listed,
        // healthy since the epoch (never switched), so a desktop never reads it as a resume
        // newer than its own pause. `switch_source` creates the row on its first switch.
        let never_switched = Timestamp::UNIX_EPOCH;
        for source in SourceKind::VARIANTS.iter().copied() {
            if is_desktop_source(source) && !connections.iter().any(|(key, _)| key.kind == source) {
                connections.push((
                    ConnectionKey {
                        kind: source,
                        account: String::new(),
                    },
                    StoredConnection::new(never_switched),
                ));
            }
        }
        Ok(connections)
    }

    async fn put_reader_state(
        &self,
        source: SourceKind,
        reader_state: &serde_json::Value,
    ) -> Result<(), CallStoreError> {
        self.0
            .put_reader_state(source, reader_state)
            .await
            .map_err(CallStoreError::from)
    }

    async fn reader_state(
        &self,
        source: SourceKind,
    ) -> Result<Option<serde_json::Value>, CallStoreError> {
        self.0
            .reader_state(source)
            .await
            .map_err(CallStoreError::from)
    }

    async fn switch_source(
        &self,
        source: SourceKind,
        event: &SourceConnectionEvent,
    ) -> Result<usize, CallStoreError> {
        let mut keys: Vec<ConnectionKey> = self
            .0
            .connections()
            .await
            .map_err(CallStoreError::from)?
            .into_iter()
            .map(|(key, _)| key)
            .filter(|key| key.kind == source)
            .collect();
        if keys.is_empty() && is_desktop_source(source) {
            // Desktop sources keep one connection with an empty account, as the reader state does.
            keys.push(ConnectionKey {
                kind: source,
                account: String::new(),
            });
        }
        for key in &keys {
            lifefs_source_sdk::record(&self.0, key, event)
                .await
                .map_err(CallStoreError::from)?;
        }
        Ok(keys.len())
    }

    async fn was_source_paused_at(
        &self,
        source: SourceKind,
        at: Timestamp,
    ) -> Result<bool, CallStoreError> {
        self.0
            .was_source_paused_at(source, at)
            .await
            .map_err(CallStoreError::from)
    }
}

/// Sources whose reader runs in the desktop app rather than on the server. Call audio has no
/// switch of its own: capture follows the pause of the source that opened the call.
const fn is_desktop_source(source: SourceKind) -> bool {
    match source {
        SourceKind::Meet | SourceKind::SlackHuddle => true,
        SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => false,
    }
}

/// A refused settle writes no transition row, so this line is its only trace. The stored end
/// stands.
fn log_refused_settle(call: CallId, refusal: &CallTransitionError) {
    tracing::info!(
        call.id = %call,
        lifecycle.name = "call",
        lifecycle.from = refusal.from.as_str(),
        lifecycle.event = refusal.event.as_str(),
        error.kind = refusal.reason.code(),
        "a call end did not settle; the stored end stands"
    );
}
