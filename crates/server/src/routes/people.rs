//! People: the owner lists, adds, renames and deletes people and makes lifefs forget a voice.
//! The speakers of a meeting are in [`super::speakers`].
//!
//! No name and no voice vector is logged here; a failure logs nothing but its kind.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use lifefs_core::CallId;
use lifefs_speakers::SpeakersError;
use lifefs_speakers::forget::{delete_person, forget_voice};
use lifefs_speakers::people::{
    Person, PersonId, VoiceEnrollment, create_person, list_people, rename_person,
};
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

#[derive(Clone, Serialize, ToSchema)]
pub struct PersonView {
    pub id: Uuid,
    pub display_name: String,
    pub voice: VoiceView,
    /// Calls in which a speaker is confirmed as this person.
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

/// The body of an add and of a rename.
#[derive(Deserialize, ToSchema)]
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

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
pub struct DeletedPersonView {
    pub voice: VoiceForgotten,
    /// Speakers the owner had confirmed as the person. They are unassigned now.
    pub released_speakers: u64,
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

/// The body as `T`. The error names the field path and the rule only, never a value: a body
/// holds names.
pub(super) fn parsed_body<T: serde::de::DeserializeOwned>(body: &Bytes) -> Result<T, ApiError> {
    serde_path_to_error::deserialize(&mut serde_json::Deserializer::from_slice(body)).map_err(
        |error| {
            ApiError::new(
                ErrorCode::InvalidParams,
                format!(
                    "body field `{}` is missing, unknown or of the wrong type.",
                    error.path()
                ),
            )
        },
    )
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
            format!(
                "Speaker {speaker} has no voice to remember: the separation gave none, or a \
                 forgotten voice in this meeting's call removed it."
            ),
        ),
        SpeakersError::NamingLineChanged { .. } => ApiError::new(
            ErrorCode::Conflict,
            "The meeting's speaker numbers changed since the list was read. Check the speaker \
             and confirm again.",
        ),
        SpeakersError::Invalid { field, reason } => {
            ApiError::new(ErrorCode::InvalidParams, format!("{field}: {reason}"))
        }
        SpeakersError::WrongVectorLength { .. }
        | SpeakersError::Stored(_)
        | SpeakersError::AgentFailed => internal_failure(),
    }
}

/// The merged transcript prints speaker names, so a changed speaker or name queues the
/// meeting's transcribe step again. The change is already stored when this fails; the same
/// request sent again queues the step.
pub(super) async fn rerun_transcript(app: &AppState, call_id: Uuid) -> Result<(), ApiError> {
    lifefs_store::call_audio::rerun_transcript_of_call(
        &app.speaker_store,
        CallId::from_uuid(call_id),
    )
    .await
    .map(|_rerun| ())
    .map_err(|_| {
        tracing::warn!(error.kind = "store_failed", "transcript rerun not queued");
        ApiError::new(
            ErrorCode::Unavailable,
            "The change is saved, but a transcript could not be queued. Send the request again.",
        )
    })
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
    body: Bytes,
) -> Result<Json<PersonView>, ApiError> {
    let new_person: NewPerson = parsed_body(&body)?;
    let person = create_person(app.speaker_store.pool(), &new_person.display_name)
        .await
        .map_err(|error| speakers_failure(&error))?;
    Ok(Json(PersonView::from(&person)))
}

/// Deletes every stored voice of a person, withdraws the voice matches to them, and erases the
/// voice vectors of their speakers from the stored diarization lines. The person, the speaker
/// turns and the speakers the owner confirmed as them stay.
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
    let forgotten = forget_voice(app.speaker_store.pool(), person_id)
        .await
        .map_err(|error| speakers_failure(&error))?;
    Ok(Json(VoiceForgotten {
        deleted_samples: forgotten.deleted_voices,
        erased_call_vectors: forgotten.erased_vectors,
    }))
}

/// Gives a person a new name. The transcripts that print the name are queued again.
#[utoipa::path(
    patch,
    path = "/people/{id}",
    tag = "people",
    security(("bearer" = [])),
    params(PersonPath),
    request_body = NewPerson,
    responses(
        (status = 200, description = "The renamed person", body = PersonView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no main window scope", body = ApiError),
        (status = 404, description = "No person has this id", body = ApiError),
        (status = 422, description = "id is not a UUID, or the name is empty, too long or has control characters", body = ApiError),
        (status = 503, description = "The database cannot be reached, or a transcript could not be queued", body = ApiError),
    )
)]
pub async fn patch_person(
    State(app): State<AppState>,
    path: Result<Path<PersonPath>, PathRejection>,
    body: Bytes,
) -> Result<Json<PersonView>, ApiError> {
    let person = bad_path(path, "id must be a UUID.")?;
    let rename: NewPerson = parsed_body(&body)?;
    let renamed = rename_person(
        app.speaker_store.pool(),
        PersonId(person.id),
        &rename.display_name,
    )
    .await
    .map_err(|error| speakers_failure(&error))?;
    for call_id in &renamed.calls_named {
        rerun_transcript(&app, *call_id).await?;
    }
    Ok(Json(PersonView::from(&renamed.person)))
}

/// Deletes a person. Their voice is forgotten as `DELETE /people/{id}/voice` does, and every
/// speaker tied to them is unassigned, the confirmed ones included. The transcripts that
/// printed the name are queued again.
#[utoipa::path(
    delete,
    path = "/people/{id}",
    tag = "people",
    security(("bearer" = [])),
    params(PersonPath),
    responses(
        (status = 200, description = "What the delete removed", body = DeletedPersonView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no main window scope", body = ApiError),
        (status = 404, description = "No person has this id", body = ApiError),
        (status = 422, description = "id is not a UUID", body = ApiError),
        (status = 503, description = "The database cannot be reached, or a transcript could not be queued", body = ApiError),
    )
)]
pub async fn delete_person_route(
    State(app): State<AppState>,
    path: Result<Path<PersonPath>, PathRejection>,
) -> Result<Json<DeletedPersonView>, ApiError> {
    let person = bad_path(path, "id must be a UUID.")?;
    let deleted = delete_person(app.speaker_store.pool(), PersonId(person.id))
        .await
        .map_err(|error| speakers_failure(&error))?;
    // A repeat of the delete finds no person, so every call is tried before a failure is told.
    let mut unqueued = 0_usize;
    for call_id in &deleted.calls_named {
        if rerun_transcript(&app, *call_id).await.is_err() {
            unqueued += 1;
        }
    }
    if unqueued > 0 {
        return Err(ApiError::new(
            ErrorCode::Unavailable,
            format!(
                "The person is deleted, but {unqueued} transcripts that printed the name could \
                 not be queued. They show the name until their meetings are transcribed again."
            ),
        ));
    }
    Ok(Json(DeletedPersonView {
        voice: VoiceForgotten {
            deleted_samples: deleted.voice.deleted_voices,
            erased_call_vectors: deleted.voice.erased_vectors,
        },
        released_speakers: deleted.released_speakers,
    }))
}
