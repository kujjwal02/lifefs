//! Ask: `POST /chats`, `POST /chats/{chat_id}/turns` (SSE) and
//! `DELETE /chats/{chat_id}/turns/current`.

use std::convert::Infallible;

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures::Stream;
use lifefs_core::ChatTurn;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::ask::TurnRefusal;
use crate::ask::event::AskEvent;

/// A longer question is a paste, not a question.
const MAX_QUESTION_CHARS: usize = 4000;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct ChatPath {
    pub chat_id: Uuid,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ChatView {
    pub id: Uuid,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewTurn {
    /// 1 to 4000 characters.
    pub question: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TurnStateView {
    /// `idle`, `running`, `cancelling` or `failed`.
    #[schema(value_type = String)]
    pub turn: ChatTurn,
}

fn refusal(refused: TurnRefusal) -> ApiError {
    match refused {
        TurnRefusal::NoChat => ApiError::new(ErrorCode::NotFound, "No chat has this id."),
        TurnRefusal::WrongState(turn) => ApiError::new(
            ErrorCode::Conflict,
            format!("The chat's turn is {turn}, which does not take this request."),
        ),
        TurnRefusal::Store => ApiError::new(
            ErrorCode::Internal,
            "The store failed. The server log has the kind.",
        ),
    }
}

fn chat_id(path: Result<Path<ChatPath>, PathRejection>) -> Result<Uuid, ApiError> {
    let Path(path) = path
        .map_err(|_rejected| ApiError::new(ErrorCode::InvalidParams, "chat_id must be a UUID."))?;
    Ok(path.chat_id)
}

/// Creates an empty chat.
#[utoipa::path(
    post,
    path = "/chats",
    tag = "ask",
    security(("bearer" = [])),
    responses(
        (status = 201, description = "The new chat", body = ChatView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
    )
)]
pub async fn create_chat(
    State(app): State<AppState>,
) -> Result<(StatusCode, Json<ChatView>), ApiError> {
    let id = app.ask.create_chat().await.map_err(refusal)?;
    Ok((StatusCode::CREATED, Json(ChatView { id })))
}

/// Asks a question. The reply is an SSE stream of `delta`, `tool_start`, `tool_end`,
/// `message_end` and `error` events; each event's data is an `AskEvent` as JSON.
#[utoipa::path(
    post,
    path = "/chats/{chat_id}/turns",
    tag = "ask",
    security(("bearer" = [])),
    params(ChatPath),
    request_body = NewTurn,
    responses(
        (status = 200, description = "The turn's events", body = AskEvent, content_type = "text/event-stream"),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "No chat has this id", body = ApiError),
        (status = 409, description = "The chat already runs a turn", body = ApiError),
        (status = 422, description = "chat_id or the question is not valid", body = ApiError),
    )
)]
pub async fn start_turn(
    State(app): State<AppState>,
    path: Result<Path<ChatPath>, PathRejection>,
    body: Result<Json<NewTurn>, JsonRejection>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let chat = chat_id(path)?;
    let Json(turn) = body.map_err(|_rejected| {
        ApiError::new(
            ErrorCode::InvalidParams,
            "The body needs a question string.",
        )
    })?;
    let question = turn.question.trim();
    let char_count = question.chars().count();
    if char_count == 0 || char_count > MAX_QUESTION_CHARS {
        return Err(ApiError::new(
            ErrorCode::InvalidParams,
            format!("question must be 1 to {MAX_QUESTION_CHARS} characters."),
        ));
    }
    let ask = app.ask.clone();
    let events = ask.start_turn(app, chat, question).await.map_err(refusal)?;
    Ok(Sse::new(event_stream(events)).keep_alive(KeepAlive::default()))
}

fn event_stream(events: mpsc::Receiver<AskEvent>) -> impl Stream<Item = Result<Event, Infallible>> {
    futures::stream::unfold(events, |mut events| async move {
        let event = events.recv().await?;
        let sse = match serde_json::to_string(&event) {
            Ok(json) => Event::default().event(event.name()).data(json),
            // An `AskEvent` holds strings and numbers only, so this arm reports a code bug.
            Err(_) => Event::default().event("error").data("{}"),
        };
        Some((Ok(sse), events))
    })
}

/// Stops the chat's running turn. The stream then ends with an `error` event whose code is
/// `cancelled`.
#[utoipa::path(
    delete,
    path = "/chats/{chat_id}/turns/current",
    tag = "ask",
    security(("bearer" = [])),
    params(ChatPath),
    responses(
        (status = 200, description = "The turn is stopping", body = TurnStateView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "No chat has this id", body = ApiError),
        (status = 409, description = "The chat runs no turn", body = ApiError),
        (status = 422, description = "chat_id is not a UUID", body = ApiError),
    )
)]
pub async fn stop_turn(
    State(app): State<AppState>,
    path: Result<Path<ChatPath>, PathRejection>,
) -> Result<Json<TurnStateView>, ApiError> {
    let chat = chat_id(path)?;
    let turn = app.ask.stop_turn(chat).await.map_err(refusal)?;
    Ok(Json(TurnStateView { turn }))
}
