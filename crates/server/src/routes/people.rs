//! People: the owner lists and adds people and makes lifefs forget a voice. Every route is admin
//! only. The speakers of a meeting are in [`super::speakers`].
//!
//! No name and no voice vector is logged here; a failure logs nothing but its kind.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use lifefs_core::CallId;
use lifefs_speakers::SpeakersError;
use lifefs_speakers::assign::{forget_voice, voiced_speakers};
use lifefs_speakers::people::{Person, PersonId, VoiceEnrollment, create_person, list_people};
use lifefs_store::voice_redaction::redact_voice_vectors;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;

/// Whether lifefs holds a voice for the person.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum VoiceView {
    NotEnrolled,
    /// `samples` counts the stored voices.
    Enrolled {
        samples: u32,
    },
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PersonView {
    pub id: Uuid,
    pub display_name: String,
    pub voice: VoiceView,
    /// Calls in which a speaker is confirmed or auto-labelled as this person.
    pub meeting_count: u32,
}

impl From<&Person> for PersonView {
    fn from(person: &Person) -> Self {
        Self {
            id: person.id.0,
            display_name: person.display_name.clone(),
            meeting_count: person.meeting_count,
            voice: match person.voice {
                VoiceEnrollment::NotEnrolled => VoiceView::NotEnrolled,
                VoiceEnrollment::Enrolled { samples } => VoiceView::Enrolled { samples },
            },
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewPerson {
    /// 1 to 100 characters, no control characters.
    pub display_name: String,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
pub struct VoiceForgotten {
    /// Stored voices deleted.
    pub deleted_samples: u64,
    /// Voice vectors erased from the stored diarization lines of the person's calls.
    pub erased_call_vectors: u64,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct PersonPath {
    /// The person's id.
    pub id: Uuid,
}

pub(super) fn bad_path<T>(
    path: Result<Path<T>, PathRejection>,
    message: &str,
) -> Result<T, ApiError> {
    let Path(parsed) =
        path.map_err(|_rejected| ApiError::new(ErrorCode::InvalidParams, message))?;
    Ok(parsed)
}

pub(super) fn bad_body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    let Json(parsed) =
        body.map_err(|rejection| ApiError::new(ErrorCode::InvalidParams, rejection.body_text()))?;
    Ok(parsed)
}

/// The reply for a speakers failure. Messages hold ids and counts, never a name or a vector.
pub(super) fn speakers_failure(error: &SpeakersError) -> ApiError {
    match error {
        SpeakersError::Database(_) => database_failure(),
        SpeakersError::UnknownSpeaker { speaker, .. } => ApiError::new(
            ErrorCode::NotFound,
            format!("The meeting has no speaker {speaker}."),
        ),
        SpeakersError::UnknownPerson { .. } => {
            ApiError::new(ErrorCode::NotFound, "No person has this id.")
        }
        SpeakersError::NoDiarization { .. } => ApiError::new(
            ErrorCode::Conflict,
            "The meeting has no speaker separation yet, so no voice can be remembered.",
        ),
        SpeakersError::NoVoiceForSpeaker { speaker, .. } => ApiError::new(
            ErrorCode::Conflict,
            format!("Speaker {speaker} has no voice to remember."),
        ),
        SpeakersError::Invalid { field, reason } => {
            ApiError::new(ErrorCode::InvalidParams, format!("{field}: {reason}"))
        }
        SpeakersError::WrongVectorLength { .. }
        | SpeakersError::Stored(_)
        | SpeakersError::AgentFailed => internal_failure(),
    }
}

fn database_failure() -> ApiError {
    tracing::warn!("speakers database call failed");
    ApiError::new(ErrorCode::Unavailable, "The database call failed.")
}

fn internal_failure() -> ApiError {
    tracing::warn!("speakers call failed");
    ApiError::new(
        ErrorCode::Internal,
        "The speakers store failed. The server log has the kind.",
    )
}

/// Every person the owner added, by name.
#[utoipa::path(
    get,
    path = "/people",
    tag = "people",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "People by name", body = Vec<PersonView>),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no admin scope", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn get_people(State(app): State<AppState>) -> Result<Json<Vec<PersonView>>, ApiError> {
    let people = list_people(app.speaker_store.pool())
        .await
        .map_err(|error| speakers_failure(&error))?;
    Ok(Json(people.iter().map(PersonView::from).collect()))
}

/// Adds a person. No voice is stored for them.
#[utoipa::path(
    post,
    path = "/people",
    tag = "people",
    security(("bearer" = [])),
    request_body = NewPerson,
    responses(
        (status = 200, description = "The new person", body = PersonView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no admin scope", body = ApiError),
        (status = 422, description = "The name is empty, too long or has control characters", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn post_person(
    State(app): State<AppState>,
    body: Result<Json<NewPerson>, JsonRejection>,
) -> Result<Json<PersonView>, ApiError> {
    let new_person = bad_body(body)?;
    let person = create_person(app.speaker_store.pool(), &new_person.display_name)
        .await
        .map_err(|error| speakers_failure(&error))?;
    Ok(Json(PersonView::from(&person)))
}

/// Deletes every stored voice of a person and erases the voice vectors of their speakers from
/// the stored diarization lines. The person, the speaker turns and the speaker names stay.
#[utoipa::path(
    delete,
    path = "/people/{id}/voice",
    tag = "people",
    security(("bearer" = [])),
    params(PersonPath),
    responses(
        (status = 200, description = "How many stored voices were deleted", body = VoiceForgotten),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no admin scope", body = ApiError),
        (status = 404, description = "No person has this id", body = ApiError),
        (status = 422, description = "id is not a UUID", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn delete_person_voice(
    State(app): State<AppState>,
    path: Result<Path<PersonPath>, PathRejection>,
) -> Result<Json<VoiceForgotten>, ApiError> {
    let person = bad_path(path, "id must be a UUID.")?;
    let person_id = PersonId(person.id);
    let pool = app.speaker_store.pool();
    // The vectors leave the observations first: the enrolment rows that name them are deleted
    // by `forget_voice`, so a failure here leaves a request that can be sent again.
    let voiced: Vec<(CallId, u8)> = voiced_speakers(pool, person_id)
        .await
        .map_err(|error| speakers_failure(&error))?
        .into_iter()
        .map(|(call_id, speaker)| (CallId::from_uuid(call_id), speaker))
        .collect();
    let redaction = redact_voice_vectors(&app.speaker_store, &voiced)
        .await
        .map_err(|_| ApiError::new(ErrorCode::Unavailable, "The database call failed."))?;
    let deleted_samples = forget_voice(pool, person_id)
        .await
        .map_err(|error| speakers_failure(&error))?;
    Ok(Json(VoiceForgotten {
        deleted_samples,
        erased_call_vectors: redaction.erased_vectors,
    }))
}
