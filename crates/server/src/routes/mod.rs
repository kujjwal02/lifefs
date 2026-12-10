//! One module per route. Handlers validate their input once, call the store, and shape the
//! reply; authorization already happened in [`crate::guard`].

pub mod api_keys;
pub mod ask;
pub mod backups;
pub mod call_captions;
pub mod calls;
pub mod debug_bundle;
pub mod drive_token;
pub mod export;
pub mod google_accounts;
pub mod google_drive_copy;
pub mod google_routes;
pub mod google_sign_in;
pub mod health;
pub mod imported_recording;
pub mod jobs;
pub mod journey;
pub mod meeting_notes;
pub mod meeting_reprocess;
pub mod meeting_views;
pub mod meeting_writes;
pub mod meetings;
pub mod notes;
pub mod observations;
pub mod owner_notes;
pub mod owner_settings;
pub mod people;
pub mod pipeline_sweep;
pub mod reminders;
pub mod search;
pub mod session_stop;
pub mod settings;
pub mod source_pause;
pub mod sources;
pub mod speakers;
pub mod stt_proxy;
pub mod tray_summary;

use lifefs_core::{ClosedSet, SourceKind};
use utoipa::openapi::schema::{ObjectBuilder, Type};
use utoipa::openapi::{RefOr, Schema};

use crate::api_error::{ApiError, ErrorCode};

/// A closed set as an `OpenAPI` string enum, from core's own list of names.
pub(crate) fn closed_set_schema<T: ClosedSet>() -> RefOr<Schema> {
    ObjectBuilder::new()
        .schema_type(Type::String)
        .enum_values(Some(T::VARIANTS.iter().map(|variant| variant.as_str())))
        .build()
        .into()
}

pub(crate) fn source_kind_schema() -> RefOr<Schema> {
    closed_set_schema::<SourceKind>()
}

/// Parses a source name, with an error that lists the valid names.
pub(crate) fn parse_source(text: &str) -> Result<SourceKind, ApiError> {
    text.parse::<SourceKind>()
        .map_err(|unknown| ApiError::new(ErrorCode::InvalidParams, unknown.to_string()))
}

/// A key such as an external id: 1 to `max_chars` characters, no control characters.
pub(crate) fn checked_key(
    field: &'static str,
    text: &str,
    max_chars: usize,
) -> Result<(), ApiError> {
    let char_count = text.chars().count();
    if char_count == 0 || char_count > max_chars || text.chars().any(char::is_control) {
        return Err(ApiError::new(
            ErrorCode::InvalidParams,
            format!("{field} must be 1 to {max_chars} characters with no control characters."),
        ));
    }
    Ok(())
}
