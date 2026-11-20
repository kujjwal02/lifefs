//! `PUT /observations/{source}/{external_id}`: the idempotent upload. The same bytes again are a
//! no-op; other bytes under the same key are a conflict and never replace the stored ones.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use jiff::Timestamp;
use lifefs_core::{ClosedSet, ObservationId, SourceKind};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use utoipa::{IntoParams, ToSchema};

use super::{checked_key, parse_source, source_kind_schema};
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::audio_intake::put_call_audio;
use crate::call_intake::call_intake;
use crate::call_port::call_failure;
use crate::guard::store_failure;
use crate::store_port::{NewObservation, ObservationWrite};

const MAX_KEY_CHARS: usize = 512;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct ObservationKey {
    /// The source that observed it.
    #[param(schema_with = source_kind_schema, required = true)]
    pub source: String,
    /// The source's own id for it, unique within the source.
    pub external_id: String,
}

/// The request body. The exact bytes of `payload` are kept and hashed, as an import keeps a source
/// line, so an upload sent again must carry the same payload bytes to count as unchanged.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ObservationUpload {
    /// Groups observations of one stream, such as a call's log stem.
    pub stream_key: String,
    /// When the source observed it, UTC.
    pub observed_at: Timestamp,
    /// The source's raw record, a JSON object, kept byte for byte as sent.
    #[schema(value_type = Object)]
    pub payload: Box<RawValue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WriteOutcome {
    Inserted,
    Unchanged,
    /// Other bytes are stored under this key. They stay; the upload is refused.
    Conflict,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ObservationReceipt {
    #[schema(value_type = String, format = Uuid)]
    pub observation_id: ObservationId,
    pub outcome: WriteOutcome,
}

/// Store one observation. Device tokens open it.
#[utoipa::path(
    put,
    path = "/observations/{source}/{external_id}",
    tag = "observations",
    security(("bearer" = [])),
    params(ObservationKey),
    request_body(content = ObservationUpload, content_type = "application/json"),
    responses(
        (status = 201, description = "Stored", body = ObservationReceipt),
        (status = 200, description = "The same bytes are already stored", body = ObservationReceipt),
        (status = 409, description = "Other bytes are stored under this key", body = ObservationReceipt),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device scope", body = ApiError),
        (status = 422, description = "The key or body is invalid", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn put_observation(
    State(app): State<AppState>,
    path: Result<Path<ObservationKey>, PathRejection>,
    raw: Bytes,
) -> Result<(StatusCode, Json<ObservationReceipt>), ApiError> {
    let Path(key) =
        path.map_err(|rejection| ApiError::new(ErrorCode::InvalidParams, rejection.body_text()))?;
    let source = parse_source(&key.source)?;
    checked_key("external_id", &key.external_id, MAX_KEY_CHARS)?;
    let upload: ObservationUpload = serde_path_to_error::deserialize(
        &mut serde_json::Deserializer::from_slice(&raw),
    )
    .map_err(|error| {
        ApiError::new(
            ErrorCode::InvalidParams,
            format!(
                "body field `{}` is invalid: {}",
                error.path(),
                error.inner()
            ),
        )
    })?;
    checked_key("stream_key", &upload.stream_key, MAX_KEY_CHARS)?;
    if !upload.payload.get().starts_with('{') {
        return Err(ApiError::new(
            ErrorCode::InvalidParams,
            "body field `payload` must be a JSON object.",
        ));
    }
    let observation = NewObservation {
        source_kind: source,
        external_id: key.external_id,
        stream_key: upload.stream_key,
        observed_at: upload.observed_at,
        raw: upload.payload.get().as_bytes().to_vec(),
    };
    let write = store_upload(&app, &observation).await?;
    Ok(receipt(write, source))
}

fn receipt(write: ObservationWrite, source: SourceKind) -> (StatusCode, Json<ObservationReceipt>) {
    let (status, observation_id, outcome) = match write {
        ObservationWrite::Inserted(id) => (StatusCode::CREATED, id, WriteOutcome::Inserted),
        ObservationWrite::Unchanged(id) => (StatusCode::OK, id, WriteOutcome::Unchanged),
        ObservationWrite::Conflict(id) => {
            tracing::warn!(
                observation.id = %id,
                source.kind = source.as_str(),
                "observation upload conflicts with the stored bytes"
            );
            (StatusCode::CONFLICT, id, WriteOutcome::Conflict)
        }
    };
    (
        status,
        Json(ObservationReceipt {
            observation_id,
            outcome,
        }),
    )
}

/// A Meet or huddle line moves its call in the transaction that stores it. A call audio line
/// joins its call by call key.
async fn store_upload(
    app: &AppState,
    observation: &NewObservation,
) -> Result<ObservationWrite, ApiError> {
    let Some(intake) = call_intake(observation) else {
        return match observation.source_kind {
            SourceKind::CallAudio => put_call_audio(app, observation).await,
            SourceKind::Meet
            | SourceKind::SlackHuddle
            | SourceKind::GoogleCalendar
            | SourceKind::McLegacy => app
                .store
                .put_observation(observation)
                .await
                .map_err(store_failure),
        };
    };
    app.calls
        .put_call_observation(observation, &intake, &app.pipeline_version)
        .await
        .map_err(call_failure)
}
