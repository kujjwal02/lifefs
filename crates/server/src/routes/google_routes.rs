//! The Google routes' router, and what its two route modules share: the use name parser and
//! the reply for a failed accounts call.

use lifefs_core::GoogleUse;
use lifefs_google_accounts::AccountsError;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::{google_accounts, google_drive_copy, google_sign_in};
use crate::access::{ApiRoute, GoogleRoute};
use crate::api_error::{ApiError, ErrorCode};
use crate::app::{AppState, guarded};
use crate::guard::store_failure;
use crate::store_port::StoreError;
use lifefs_settings::SettingsError;

/// The OAuth client, sign-in and account routes, each behind its own guard.
pub(crate) fn routes() -> OpenApiRouter<AppState> {
    let route = |route, handler| guarded(ApiRoute::Google(route), handler);
    OpenApiRouter::new()
        .merge(route(
            GoogleRoute::GetOAuthClient,
            routes!(google_sign_in::get_oauth_client),
        ))
        .merge(route(
            GoogleRoute::PutOAuthClient,
            routes!(google_sign_in::put_oauth_client),
        ))
        .merge(route(
            GoogleRoute::StartSignIn,
            routes!(google_sign_in::start_sign_in),
        ))
        .merge(route(
            GoogleRoute::SignInState,
            routes!(google_sign_in::sign_in_state),
        ))
        .merge(route(
            GoogleRoute::ListAccounts,
            routes!(google_accounts::list_accounts),
        ))
        .merge(route(
            GoogleRoute::SetAccountUse,
            routes!(google_accounts::set_account_use),
        ))
        .merge(route(
            GoogleRoute::SetMatchOrder,
            routes!(google_accounts::set_match_order),
        ))
        .merge(route(
            GoogleRoute::RemoveAccount,
            routes!(google_accounts::remove_account),
        ))
        .merge(route(
            GoogleRoute::SetDriveCopy,
            routes!(google_drive_copy::set_drive_copy),
        ))
}

/// Parses a use name, with an error that lists the valid names.
pub(crate) fn parse_use(text: &str) -> Result<GoogleUse, ApiError> {
    text.parse::<GoogleUse>()
        .map_err(|unknown| ApiError::new(ErrorCode::InvalidParams, unknown.to_string()))
}

/// The reply for a failed accounts call. The log names the kind; no reply holds an email.
pub(crate) fn accounts_failure(error: AccountsError) -> ApiError {
    tracing::warn!(error.kind = error.kind(), "google accounts call failed");
    match error {
        AccountsError::ClientNotSet => ApiError::new(
            ErrorCode::Conflict,
            "The Google OAuth client id or secret is not set.",
        ),
        AccountsError::Client(_) => ApiError::new(
            ErrorCode::Internal,
            "The Google HTTP client could not be set up.",
        ),
        AccountsError::ClientChanged => ApiError::new(
            ErrorCode::Conflict,
            "The Google OAuth client changed during the sign-in. Sign in again.",
        ),
        AccountsError::NotAnEmail => ApiError::new(
            ErrorCode::Internal,
            "Google named an account that is no email address.",
        ),
        AccountsError::Listen => ApiError::new(
            ErrorCode::Unavailable,
            "No port on 127.0.0.1 could take Google's redirect.",
        ),
        AccountsError::Store(error) => store_failure(StoreError::from(error)),
        AccountsError::Settings(error) => settings_failure(error),
    }
}

fn settings_failure(error: SettingsError) -> ApiError {
    match error {
        SettingsError::Invalid { field, reason } => {
            ApiError::new(ErrorCode::InvalidParams, format!("{field}: {reason}"))
        }
        SettingsError::StaleWrite => ApiError::new(
            ErrorCode::Conflict,
            "The settings changed while saving. Try again.",
        ),
        SettingsError::KeyFile { .. }
        | SettingsError::KeyFileMode { .. }
        | SettingsError::Seal { .. }
        | SettingsError::Open { .. }
        | SettingsError::DesktopFile { .. }
        | SettingsError::McFile { .. }
        | SettingsError::Repository(_) => ApiError::new(
            ErrorCode::Internal,
            "The settings store failed. The server log has the kind.",
        ),
    }
}
