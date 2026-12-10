//! [`CallStore`] over the Postgres store.

use jiff::Timestamp;
use lifefs_core::{
    CallAudioLine, CallKey, CallTransitionError, ClosedSet as _, PipelineVersion,
    SourceConnectionEvent, SourceKind, VariantArray as _,
};
use lifefs_source_sdk::SourceRepository as _;
use lifefs_store::Error;

use crate::call_port::{
    AudioLineWrite, CallId, CallIntake, CallRecord, CallStore, CallStoreError,
    CallTransitionRecord, CaptureCall, ConnectionKey, IdleSweep, IntakeOpen, RecentCall,
    SessionStop, StoredConnection,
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
            | Error::UnknownLineType(_)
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
        // A diarization line stored before the call opened found no call, so its speakers wait
        // for this. The line is stored either way; a failure leaves the rows to the call's
        // transcribe step.
        if let Some(call) = written.joined_call
            && let Err(error) = lifefs_speakers::intake::catch_up_call(self.0.pool(), call).await
        {
            tracing::warn!(
                call.id = %call,
                error.kind = error.code(),
                "speakers of a call that opened after its diarization not written"
            );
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
        pressed_at: Option<Timestamp>,
        version: &PipelineVersion,
    ) -> Result<CallRecord, CallStoreError> {
        self.0
            .stop_call(id, pressed_at, version)
            .await
            .map_err(CallStoreError::from)
    }

    async fn stop_session(
        &self,
        source: SourceKind,
        session_id: &str,
        pressed_at: Timestamp,
        version: &PipelineVersion,
    ) -> Result<SessionStop, CallStoreError> {
        self.0
            .stop_session((source, session_id), pressed_at, version)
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

    async fn capture_call(
        &self,
        key: &CallKey,
        capture_ended_at: Timestamp,
        now: Timestamp,
    ) -> Result<CaptureCall, CallStoreError> {
        self.0
            .capture_call(key, capture_ended_at, now)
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
        let connections = self.0.connections().await.map_err(CallStoreError::from)?;
        Ok(with_desktop_sources(connections))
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

    async fn apply_source_pause(
        &self,
        source: SourceKind,
        event: &SourceConnectionEvent,
    ) -> Result<usize, CallStoreError> {
        let keys: Vec<ConnectionKey> = self
            .0
            .connections()
            .await
            .map_err(CallStoreError::from)?
            .into_iter()
            .map(|(key, _)| key)
            .filter(|key| key.kind == source)
            .collect();
        for key in &keys {
            lifefs_source_sdk::record(&self.0, key, event)
                .await
                .map_err(CallStoreError::from)?;
        }
        Ok(keys.len())
    }
}

/// Lists every desktop source beside the stored connections. A desktop source gets a stored row
/// only from a reader cursor, so Meet has none. Each is listed healthy since the epoch, so the
/// settings pane shows its row; the desktop overlays its own pause on it.
pub(crate) fn with_desktop_sources(
    mut connections: Vec<(ConnectionKey, StoredConnection)>,
) -> Vec<(ConnectionKey, StoredConnection)> {
    let listed_since = Timestamp::UNIX_EPOCH;
    for source in SourceKind::VARIANTS.iter().copied() {
        if is_desktop_source(source) && !connections.iter().any(|(key, _)| key.kind == source) {
            connections.push((
                ConnectionKey {
                    kind: source,
                    account: String::new(),
                },
                StoredConnection::new(listed_since),
            ));
        }
    }
    connections
}

/// Sources whose reader runs in the desktop app rather than on the server. The desktop owns the
/// pause of Meet and huddles (decision 72); call audio follows the calls the desktop records.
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
