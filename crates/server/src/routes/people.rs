//! People and a meeting's speakers: the owner lists and adds people, says which speaker is
//! which person, merges two speakers, and makes lifefs forget a voice. Every route is admin only.
//!
//! No name and no voice vector is logged here; a failure logs nothing but its kind.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use lifefs_core::{CallId, MeetingId};
use lifefs_speakers::SpeakersError;
use lifefs_speakers::assign::{RememberVoice, assign_speaker, forget_voice, voiced_speakers};
use lifefs_store::voice_redaction::redact_voice_vectors;
use lifefs_speakers::merge::merge_speakers;
use lifefs_speakers::people::{Person, PersonId, VoiceEnrollment, create_person, list_people};
use lifefs_speakers::speakers::{MeetingSpeaker, SpeakerAssignment, list_speakers};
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

/// Who a speaker is, tagged by `identity`.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(tag = "identity", rename_all = "snake_case")]
pub enum AssignmentView {
    Unassigned,
    /// A stored voice is close. The owner has not answered.
    SuggestedPerson {
        person_id: Uuid,
    },
    /// A name read from the transcript. No person is tied yet.
    SuggestedName {
        name: String,
    },
    AutoLabelled {
        person_id: Uuid,
    },
    Confirmed {
        person_id: Uuid,
    },
    MarkedUnknown,
}

impl From<&SpeakerAssignment> for AssignmentView {
    fn from(assignment: &SpeakerAssignment) -> Self {
        match assignment {
            SpeakerAssignment::Unassigned => Self::Unassigned,
            SpeakerAssignment::SuggestedPerson { person_id } => Self::SuggestedPerson {
                person_id: person_id.0,
            },
            SpeakerAssignment::SuggestedName { name } => Self::SuggestedName { name: name.clone() },
            SpeakerAssignment::AutoLabelled { person_id } => Self::AutoLabelled {
                person_id: person_id.0,
            },
            SpeakerAssignment::Confirmed { person_id } => Self::Confirmed {
                person_id: person_id.0,
            },
            SpeakerAssignment::MarkedUnknown => Self::MarkedUnknown,
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SpeakerView {
    /// The separation's number for the speaker within the call.
    pub speaker: u8,
    pub assignment: AssignmentView,
    /// The tied person's name, when the assignment carries a person.
    pub display_name: Option<String>,
}

impl From<&MeetingSpeaker> for SpeakerView {
    fn from(speaker: &MeetingSpeaker) -> Self {
        Self {
            speaker: speaker.speaker,
            assignment: AssignmentView::from(&speaker.assignment),
            display_name: speaker.display_name.clone(),
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewPerson {
    /// 1 to 100 characters, no control characters.
    pub display_name: String,
}

/// Whether to keep the speaker's voice so later calls can name the person.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RememberVoiceChoice {
    Remember,
    DoNotRemember,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SpeakerAssign {
    pub person_id: Uuid,
    pub remember_voice: RememberVoiceChoice,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SpeakerMerge {
    /// The speaker number that goes away.
    pub from: u8,
    /// The speaker number that keeps the lines of both.
    pub into: u8,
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
pub struct MeetingPath {
    /// The meeting's id.
    pub id: Uuid,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct MeetingSpeakerPath {
    /// The meeting's id.
    pub id: Uuid,
    /// The speaker's number within the call, 0 to 255.
    pub speaker: u8,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct PersonPath {
    /// The person's id.
    pub id: Uuid,
}

fn bad_path<T>(path: Result<Path<T>, PathRejection>, message: &str) -> Result<T, ApiError> {
    let Path(parsed) =
        path.map_err(|_rejected| ApiError::new(ErrorCode::InvalidParams, message))?;
    Ok(parsed)
}

fn bad_body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    let Json(parsed) =
        body.map_err(|rejection| ApiError::new(ErrorCode::InvalidParams, rejection.body_text()))?;
    Ok(parsed)
}

/// The reply for a speakers failure. Messages hold ids and counts, never a name or a vector.
fn speakers_failure(error: SpeakersError) -> ApiError {
    match error {
        SpeakersError::Database(_) => {
            tracing::warn!("speakers database call failed");
            ApiError::new(ErrorCode::Unavailable, "The database call failed.")
        }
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
        | SpeakersError::AgentFailed => {
            tracing::warn!("speakers call failed");
            ApiError::new(
                ErrorCode::Internal,
                "The speakers store failed. The server log has the kind.",
            )
        }
    }
}

/// The call a meeting was made from. Speakers belong to the call; the routes name the meeting.
async fn call_of(app: &AppState, meeting_id: Uuid) -> Result<Uuid, ApiError> {
    let call = lifefs_store::call_audio::call_of_meeting(
        &app.speaker_store,
        MeetingId::from_uuid(meeting_id),
    )
    .await
    .map_err(|_| ApiError::new(ErrorCode::Unavailable, "The database call failed."))?;
    call.map(CallId::as_uuid)
        .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "No meeting with a call has this id."))
}

/// The merged transcript prints speaker names, so a changed speaker queues the meeting's
/// transcribe step again. The speaker change is already stored when this fails; the same
/// request sent again queues the step.
async fn rerun_transcript(app: &AppState, call_id: Uuid) -> Result<(), ApiError> {
    lifefs_store::call_audio::rerun_transcript_of_call(
        &app.speaker_store,
        CallId::from_uuid(call_id),
    )
    .await
    .map(|_rerun| ())
    .map_err(|_| {
        ApiError::new(
            ErrorCode::Unavailable,
            "The speaker is saved, but the transcript could not be queued. Send the request again.",
        )
    })
}

async fn speaker_views(app: &AppState, call_id: Uuid) -> Result<Vec<SpeakerView>, ApiError> {
    let speakers = list_speakers(app.speaker_store.pool(), call_id)
        .await
        .map_err(speakers_failure)?;
    Ok(speakers.iter().map(SpeakerView::from).collect())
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
        .map_err(speakers_failure)?;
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
        .map_err(speakers_failure)?;
    Ok(Json(PersonView::from(&person)))
}

/// The speakers of one meeting, by number. Empty until the meeting's separation arrives.
#[utoipa::path(
    get,
    path = "/meetings/{id}/speakers",
    tag = "people",
    security(("bearer" = [])),
    params(MeetingPath),
    responses(
        (status = 200, description = "Speakers by number", body = Vec<SpeakerView>),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no admin scope", body = ApiError),
        (status = 422, description = "id is not a UUID", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn meeting_speakers(
    State(app): State<AppState>,
    path: Result<Path<MeetingPath>, PathRejection>,
) -> Result<Json<Vec<SpeakerView>>, ApiError> {
    let meeting = bad_path(path, "id must be a UUID.")?;
    let call_id = call_of(&app, meeting.id).await?;
    Ok(Json(speaker_views(&app, call_id).await?))
}

/// The owner says a speaker is a person. With `remember_voice: remember` the speaker's voice
/// from this meeting is stored for the person; with `do_not_remember` no voice is stored.
#[utoipa::path(
    post,
    path = "/meetings/{id}/speakers/{speaker}/assign",
    tag = "people",
    security(("bearer" = [])),
    params(MeetingSpeakerPath),
    request_body = SpeakerAssign,
    responses(
        (status = 200, description = "The meeting's speakers after the change", body = Vec<SpeakerView>),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no admin scope", body = ApiError),
        (status = 404, description = "No such speaker or person", body = ApiError),
        (status = 409, description = "The meeting holds no voice for the speaker", body = ApiError),
        (status = 422, description = "The path or body does not parse", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn assign_meeting_speaker(
    State(app): State<AppState>,
    path: Result<Path<MeetingSpeakerPath>, PathRejection>,
    body: Result<Json<SpeakerAssign>, JsonRejection>,
) -> Result<Json<Vec<SpeakerView>>, ApiError> {
    let target = bad_path(path, "id must be a UUID and speaker a number from 0 to 255.")?;
    let assign = bad_body(body)?;
    let call_id = call_of(&app, target.id).await?;
    let remember = match assign.remember_voice {
        RememberVoiceChoice::Remember => RememberVoice::Remember,
        RememberVoiceChoice::DoNotRemember => RememberVoice::DoNotRemember,
    };
    assign_speaker(
        app.speaker_store.pool(),
        call_id,
        target.speaker,
        PersonId(assign.person_id),
        remember,
    )
    .await
    .map_err(speakers_failure)?;
    rerun_transcript(&app, call_id).await?;
    Ok(Json(speaker_views(&app, call_id).await?))
}

/// Merges speaker `from` into speaker `into`: the separation split one person in two.
#[utoipa::path(
    post,
    path = "/meetings/{id}/speakers/merge",
    tag = "people",
    security(("bearer" = [])),
    params(MeetingPath),
    request_body = SpeakerMerge,
    responses(
        (status = 200, description = "The meeting's speakers after the merge", body = Vec<SpeakerView>),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no admin scope", body = ApiError),
        (status = 404, description = "The meeting has no such speaker", body = ApiError),
        (status = 422, description = "The path or body does not parse, or from equals into", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn merge_meeting_speakers(
    State(app): State<AppState>,
    path: Result<Path<MeetingPath>, PathRejection>,
    body: Result<Json<SpeakerMerge>, JsonRejection>,
) -> Result<Json<Vec<SpeakerView>>, ApiError> {
    let meeting = bad_path(path, "id must be a UUID.")?;
    let merge = bad_body(body)?;
    if merge.from == merge.into {
        return Err(ApiError::new(
            ErrorCode::InvalidParams,
            "from and into must be two different speakers.",
        ));
    }
    let call_id = call_of(&app, meeting.id).await?;
    merge_speakers(
        app.speaker_store.pool(),
        call_id,
        merge.from,
        merge.into,
    )
    .await
    .map_err(speakers_failure)?;
    rerun_transcript(&app, call_id).await?;
    Ok(Json(speaker_views(&app, call_id).await?))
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
        .map_err(speakers_failure)?
        .into_iter()
        .map(|(call_id, speaker)| (CallId::from_uuid(call_id), speaker))
        .collect();
    let redaction = redact_voice_vectors(&app.speaker_store, &voiced)
        .await
        .map_err(|_| ApiError::new(ErrorCode::Unavailable, "The database call failed."))?;
    let deleted_samples = forget_voice(pool, person_id)
        .await
        .map_err(speakers_failure)?;
    Ok(Json(VoiceForgotten {
        deleted_samples,
        erased_call_vectors: redaction.erased_vectors,
    }))
}
