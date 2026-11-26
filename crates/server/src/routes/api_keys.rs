//! The API keys the owner types into Settings: write-only. A reply says whether each key is set
//! and never carries a value, and no log line or error names one.

use std::fmt;

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use lifefs_settings::{ApiKey, SecretState};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use zeroize::Zeroizing;

use super::settings::settings_failure;
use crate::access::{ApiRoute, SettingsRoute};
use crate::api_error::{ApiError, ClosedInput, body_refused, path_refused_among};
use crate::app::{AppState, guarded};

pub(crate) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::Settings(SettingsRoute::GetApiKeys),
            routes!(get_api_keys),
        ))
        .merge(guarded(
            ApiRoute::Settings(SettingsRoute::SetApiKey),
            routes!(set_api_key),
        ))
        .merge(guarded(
            ApiRoute::Settings(SettingsRoute::ClearApiKey),
            routes!(clear_api_key),
        ))
}

#[derive(Debug, Clone, Copy, Deserialize, ToSchema, strum::VariantNames)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum ApiKeyName {
    /// Deepgram's key, for calls in Hindi or several languages.
    TranscriptionApiKey,
}

fn api_key_path() -> [ClosedInput; 1] {
    [ClosedInput::one_of(
        "api_key",
        <ApiKeyName as strum::VariantNames>::VARIANTS,
    )]
}

impl ApiKeyName {
    const fn key(self) -> ApiKey {
        match self {
            Self::TranscriptionApiKey => ApiKey::Transcription,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct ApiKeyPath {
    #[param(inline)]
    pub api_key: ApiKeyName,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApiKeyState {
    Set,
    NotSet,
    /// A key is stored but does not open with the server's secrets key file. Set it again.
    Unreadable,
}

const fn key_state(state: SecretState) -> ApiKeyState {
    match state {
        SecretState::Set => ApiKeyState::Set,
        SecretState::NotSet => ApiKeyState::NotSet,
        SecretState::Unreadable => ApiKeyState::Unreadable,
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ApiKeysView {
    pub transcription_api_key: ApiKeyState,
}

/// The key as typed or pasted. Surrounding whitespace is dropped.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ApiKeyEntry {
    /// Zeroized when the request ends, so the key text does not stay in freed memory.
    #[schema(value_type = String)]
    pub value: Zeroizing<String>,
}

// A derived `Debug` would print the key.
impl fmt::Debug for ApiKeyEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ApiKeyEntry(<key>)")
    }
}

async fn keys_view(app: &AppState) -> Result<ApiKeysView, ApiError> {
    let state = |key| async move {
        app.settings
            .api_key_state(key)
            .await
            .map(key_state)
            .map_err(|error| settings_failure(&error))
    };
    Ok(ApiKeysView {
        transcription_api_key: state(ApiKey::Transcription).await?,
    })
}

/// Whether each API key is set. Never the value.
#[utoipa::path(
    get,
    path = "/settings/api-keys",
    tag = "settings",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Each key's state", body = ApiKeysView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device scope", body = ApiError),
    )
)]
pub async fn get_api_keys(State(app): State<AppState>) -> Result<Json<ApiKeysView>, ApiError> {
    Ok(Json(keys_view(&app).await?))
}

/// Stores a key, sealed with the server's secrets key. Replaces a stored one.
#[utoipa::path(
    put,
    path = "/settings/api-keys/{api_key}",
    tag = "settings",
    security(("bearer" = [])),
    params(ApiKeyPath),
    request_body = ApiKeyEntry,
    responses(
        (status = 200, description = "Each key's state after the write", body = ApiKeysView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device scope", body = ApiError),
        (status = 422, description = "Not a known key name, or the key is blank, over 4096 bytes, or has whitespace or a control character inside", body = ApiError),
    )
)]
pub async fn set_api_key(
    State(app): State<AppState>,
    path: Result<Path<ApiKeyPath>, PathRejection>,
    body: Result<Json<ApiKeyEntry>, JsonRejection>,
) -> Result<Json<ApiKeysView>, ApiError> {
    let Path(ApiKeyPath { api_key }) =
        path.map_err(|rejection| path_refused_among(&rejection, &api_key_path()))?;
    let Json(entry) = body.map_err(|rejection| body_refused(&rejection))?;
    app.settings
        .set_api_key(api_key.key(), &entry.value)
        .await
        .map_err(|error| settings_failure(&error))?;
    Ok(Json(keys_view(&app).await?))
}

/// Deletes a stored key. Clearing a key that is not set succeeds.
#[utoipa::path(
    delete,
    path = "/settings/api-keys/{api_key}",
    tag = "settings",
    security(("bearer" = [])),
    params(ApiKeyPath),
    responses(
        (status = 200, description = "Each key's state after the delete", body = ApiKeysView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device scope", body = ApiError),
        (status = 422, description = "Not a known key name", body = ApiError),
    )
)]
pub async fn clear_api_key(
    State(app): State<AppState>,
    path: Result<Path<ApiKeyPath>, PathRejection>,
) -> Result<Json<ApiKeysView>, ApiError> {
    let Path(ApiKeyPath { api_key }) =
        path.map_err(|rejection| path_refused_among(&rejection, &api_key_path()))?;
    app.settings
        .clear_api_key(api_key.key())
        .await
        .map_err(|error| settings_failure(&error))?;
    Ok(Json(keys_view(&app).await?))
}
