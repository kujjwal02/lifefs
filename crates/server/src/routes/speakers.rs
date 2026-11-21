//! A meeting's speakers: the owner lists them, says which speaker is which person or that a
//! speaker is nobody to name, and merges two speakers.
//!
//! No name and no voice vector is logged here; a failure logs nothing but its kind.

use std::collections::BTreeMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use lifefs_core::{MeetingId, ObservationId};
use lifefs_speakers::align::spoken_ms_by_speaker;
use lifefs_speakers::assign::{RememberVoice, assign_speaker, mark_speaker_unknown};
use lifefs_speakers::merge::merge_speakers;
use lifefs_speakers::naming_line_of;
use lifefs_speakers::people::PersonId;
use lifefs_speakers::speakers::{MeetingSpeaker, SpeakerAssignment, list_speakers};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::people::{bad_path, parsed_body, rerun_transcript, speakers_failure};
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;

/// Who a speaker is, tagged by `identity`.
#[derive(Clone, Serialize, ToSchema)]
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
            SpeakerAssignment::Confirmed { person_id } => Self::Confirmed {
                person_id: person_id.0,
            },
            SpeakerAssignment::MarkedUnknown => Self::MarkedUnknown,
        }
    }
}

#[derive(Clone, Serialize, ToSchema)]
pub struct SpeakerView {
    /// The separation's number for the speaker within the call.
    pub speaker: u8,
    pub assignment: AssignmentView,
    /// The tied person's name, when the assignment carries a person.
    pub display_name: Option<String>,
    /// How long the speaker spoke in the meeting, merged speakers included. 0 when the meeting
    /// has no speaker separation.
    pub spoken_ms: u32,
    /// The diarization line the speaker numbers come from, the same for every speaker of the
    /// meeting. An assign sends it back, and the server refuses with 409 when the meeting's
    /// numbers come from another line by then. `null` when no line numbers the meeting.
    pub naming_line: Option<Uuid>,
}

impl SpeakerView {
    fn of(
        speaker: &MeetingSpeaker,
        spoken_ms: &BTreeMap<u8, u32>,
        naming_line: Option<ObservationId>,
    ) -> Self {
        Self {
            speaker: speaker.speaker,
            assignment: AssignmentView::from(&speaker.assignment),
            display_name: speaker.display_name.clone(),
            spoken_ms: spoken_ms.get(&speaker.speaker).copied().unwrap_or(0),
            naming_line: naming_line.map(ObservationId::as_uuid),
        }
    }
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
    /// The `naming_line` of the speaker list the owner chose from, `null` when the list had
    /// none. Required, so a client that does not send it is told so instead of refused with 409.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub naming_line: Option<Uuid>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SpeakerMerge {
    /// The speaker number that goes away.
    pub from: u8,
    /// The speaker number that keeps the lines of both.
    pub into: u8,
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

/// The call a meeting was made from. Speakers belong to the call; the routes name the meeting.
async fn call_of(app: &AppState, meeting_id: Uuid) -> Result<Uuid, ApiError> {
    let call = lifefs_store::call_audio::call_of_meeting(
        &app.speaker_store,
        MeetingId::from_uuid(meeting_id),
    )
    .await
    .map_err(|_| {
        tracing::warn!(error.kind = "store_failed", "meeting call not read");
        ApiError::new(ErrorCode::Unavailable, "The database call failed.")
    })?
    .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "No meeting with a call has this id."))?;
    Ok(call.as_uuid())
}

async fn speaker_views(app: &AppState, call_id: Uuid) -> Result<Vec<SpeakerView>, ApiError> {
    let pool = app.speaker_store.pool();
    // The line first: a line that becomes the pick during the reads below leaves the list with
    // the older id, so an assign from it is refused rather than landing on numbers not shown.
    let naming_line = naming_line_of(pool, call_id)
        .await
        .map_err(|error| speakers_failure(&error))?;
    let speakers = list_speakers(pool, call_id)
        .await
        .map_err(|error| speakers_failure(&error))?;
    let spoken_ms = spoken_ms_by_speaker(pool, call_id)
        .await
        .map_err(|error| speakers_failure(&error))?;
    Ok(speakers
        .iter()
        .map(|speaker| SpeakerView::of(speaker, &spoken_ms, naming_line))
        .collect())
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
        (status = 409, description = "The meeting holds no voice for the speaker, or its speaker numbers come from another line than `naming_line`: read the speakers again", body = ApiError),
        (status = 422, description = "The path or body does not parse, or another speaker of the meeting is confirmed as the person", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn assign_meeting_speaker(
    State(app): State<AppState>,
    path: Result<Path<MeetingSpeakerPath>, PathRejection>,
    body: Bytes,
) -> Result<Json<Vec<SpeakerView>>, ApiError> {
    let target = bad_path(
        path,
        "id must be a UUID and speaker a number from 0 to 255.",
    )?;
    let assign: SpeakerAssign = parsed_body(&body)?;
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
        assign.naming_line.map(ObservationId::from_uuid),
    )
    .await
    .map_err(|error| speakers_failure(&error))?;
    rerun_transcript(&app, call_id).await?;
    Ok(Json(speaker_views(&app, call_id).await?))
}

/// The owner says a speaker is nobody they want named. A voice stored from the speaker for a
/// person is deleted.
#[utoipa::path(
    post,
    path = "/meetings/{id}/speakers/{speaker}/mark-unknown",
    tag = "people",
    security(("bearer" = [])),
    params(MeetingSpeakerPath),
    responses(
        (status = 200, description = "The meeting's speakers after the change", body = Vec<SpeakerView>),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no main window scope", body = ApiError),
        (status = 404, description = "No such meeting or speaker", body = ApiError),
        (status = 422, description = "The path does not parse", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn mark_meeting_speaker_unknown(
    State(app): State<AppState>,
    path: Result<Path<MeetingSpeakerPath>, PathRejection>,
) -> Result<Json<Vec<SpeakerView>>, ApiError> {
    let target = bad_path(
        path,
        "id must be a UUID and speaker a number from 0 to 255.",
    )?;
    let call_id = call_of(&app, target.id).await?;
    mark_speaker_unknown(app.speaker_store.pool(), call_id, target.speaker)
        .await
        .map_err(|error| speakers_failure(&error))?;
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
        (status = 422, description = "The path or body does not parse, from equals into, or the two are confirmed as two different people", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn merge_meeting_speakers(
    State(app): State<AppState>,
    path: Result<Path<MeetingPath>, PathRejection>,
    body: Bytes,
) -> Result<Json<Vec<SpeakerView>>, ApiError> {
    let meeting = bad_path(path, "id must be a UUID.")?;
    let merge: SpeakerMerge = parsed_body(&body)?;
    if merge.from == merge.into {
        return Err(ApiError::new(
            ErrorCode::InvalidParams,
            "from and into must be two different speakers.",
        ));
    }
    let call_id = call_of(&app, meeting.id).await?;
    merge_speakers(app.speaker_store.pool(), call_id, merge.from, merge.into)
        .await
        .map_err(|error| speakers_failure(&error))?;
    rerun_transcript(&app, call_id).await?;
    Ok(Json(speaker_views(&app, call_id).await?))
}
