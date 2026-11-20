//! Ask: `POST /chats`, `GET /chats`, `GET` and `DELETE /chats/{chat_id}`,
//! `POST /chats/{chat_id}/turns` (SSE) and `DELETE /chats/{chat_id}/turns/current`.
//!
//! Every route opens for the `device` and `main_window` scopes and admin, never for an agent:
//! a turn spends the owner's model budget. A chat answers only the token that created it, or
//! admin; any other token gets 404 for it.

use std::convert::Infallible;

use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::{Extension, Json};
use futures::Stream;
use lifefs_core::{ChatId, ChatTurn};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use utoipa::{IntoParams, ToSchema};

use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::ask::TurnRefusal;
use crate::ask::event::{AskEvent, UNSERIALIZABLE_EVENT_JSON};
use crate::ask::views::{ChatHistoryView, ChatStepView, ChatSummaryView};
use crate::guard::Caller;

/// A longer question is a paste, not a question.
const MAX_QUESTION_CHARS: usize = 4000;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct ChatPath {
    #[param(value_type = String, format = Uuid)]
    pub chat_id: ChatId,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ChatView {
    #[schema(value_type = String, format = Uuid)]
    pub id: ChatId,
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
        TurnRefusal::Busy => ApiError::new(
            ErrorCode::Busy,
            "Other chats are answering. Ask again when one finishes.",
        ),
        TurnRefusal::Store => ApiError::new(
            ErrorCode::Internal,
            "The store failed. The server log has the kind.",
        ),
    }
}

fn chat_id(path: Result<Path<ChatPath>, PathRejection>) -> Result<ChatId, ApiError> {
    let Path(path) = path
        .map_err(|_rejected| ApiError::new(ErrorCode::InvalidParams, "chat_id must be a UUID."))?;
    Ok(path.chat_id)
}

/// Creates an empty chat that the calling token owns.
#[utoipa::path(
    post,
    path = "/chats",
    tag = "ask",
    security(("bearer" = [])),
    responses(
        (status = 201, description = "The new chat", body = ChatView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device or main_window scope", body = ApiError),
    )
)]
pub async fn create_chat(
    State(app): State<AppState>,
    Extension(caller): Extension<Caller>,
) -> Result<(StatusCode, Json<ChatView>), ApiError> {
    let id = app.ask.create_chat(&caller).await.map_err(refusal)?;
    Ok((StatusCode::CREATED, Json(ChatView { id })))
}

/// The calling token's chats, newest first, at most 200. An admin token sees every chat.
#[utoipa::path(
    get,
    path = "/chats",
    tag = "ask",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The chats", body = [ChatSummaryView]),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device or main_window scope", body = ApiError),
    )
)]
pub async fn list_chats(
    State(app): State<AppState>,
    Extension(caller): Extension<Caller>,
) -> Result<Json<Vec<ChatSummaryView>>, ApiError> {
    let chats = app.ask.list_chats(&caller).await.map_err(refusal)?;
    Ok(Json(chats.into_iter().map(ChatSummaryView::from).collect()))
}

/// One chat's turn state and steps in order.
#[utoipa::path(
    get,
    path = "/chats/{chat_id}",
    tag = "ask",
    security(("bearer" = [])),
    params(ChatPath),
    responses(
        (status = 200, description = "The chat's history", body = ChatHistoryView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device or main_window scope", body = ApiError),
        (status = 404, description = "No chat of this token has this id", body = ApiError),
        (status = 422, description = "chat_id is not a UUID", body = ApiError),
    )
)]
pub async fn chat_history(
    State(app): State<AppState>,
    Extension(caller): Extension<Caller>,
    path: Result<Path<ChatPath>, PathRejection>,
) -> Result<Json<ChatHistoryView>, ApiError> {
    let id = chat_id(path)?;
    let (turn, steps) = app.ask.history(&caller, id).await.map_err(refusal)?;
    let steps = steps
        .iter()
        .map(ChatStepView::try_from)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_corrupt| {
            tracing::error!(
                error.kind = "chat_step_corrupt",
                "a stored chat step does not parse"
            );
            refusal(TurnRefusal::Store)
        })?;
    Ok(Json(ChatHistoryView { id, turn, steps }))
}

/// Deletes a chat and its steps. A chat whose turn runs or is stopping is kept.
#[utoipa::path(
    delete,
    path = "/chats/{chat_id}",
    tag = "ask",
    security(("bearer" = [])),
    params(ChatPath),
    responses(
        (status = 204, description = "The chat is deleted"),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device or main_window scope", body = ApiError),
        (status = 404, description = "No chat of this token has this id", body = ApiError),
        (status = 409, description = "The chat's turn runs; stop it first", body = ApiError),
        (status = 422, description = "chat_id is not a UUID", body = ApiError),
    )
)]
pub async fn delete_chat(
    State(app): State<AppState>,
    Extension(caller): Extension<Caller>,
    path: Result<Path<ChatPath>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    let id = chat_id(path)?;
    app.ask.delete_chat(&caller, id).await.map_err(refusal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Asks a question. The reply is an SSE stream of `delta`, `tool_start`, `tool_end`,
/// `message_end` and `error` events; each event's data is an `AskEvent` as JSON. Closing the
/// stream stops the turn.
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
        (status = 403, description = "The token has no device or main_window scope", body = ApiError),
        (status = 404, description = "No chat of this token has this id", body = ApiError),
        (status = 409, description = "The chat already runs a turn", body = ApiError),
        (status = 422, description = "chat_id or the question is not valid", body = ApiError),
        (status = 429, description = "Two turns already run; ask again later", body = ApiError),
    )
)]
pub async fn start_turn(
    State(app): State<AppState>,
    Extension(caller): Extension<Caller>,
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
    let events = ask
        .start_turn(app, &caller, chat, question.to_owned())
        .await
        .map_err(refusal)?;
    Ok(Sse::new(event_stream(events)).keep_alive(KeepAlive::default()))
}

fn event_stream(events: mpsc::Receiver<AskEvent>) -> impl Stream<Item = Result<Event, Infallible>> {
    futures::stream::unfold(events, |mut events| async move {
        let event = events.recv().await?;
        let sse = match serde_json::to_string(&event) {
            Ok(json) => Event::default().event(event.name()).data(json),
            // An `AskEvent` holds strings and numbers only, so this arm reports a code bug.
            Err(_) => Event::default()
                .event("error")
                .data(UNSERIALIZABLE_EVENT_JSON),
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
        (status = 403, description = "The token has no device or main_window scope", body = ApiError),
        (status = 404, description = "No chat of this token has this id", body = ApiError),
        (status = 409, description = "The chat runs no turn", body = ApiError),
        (status = 422, description = "chat_id is not a UUID", body = ApiError),
    )
)]
pub async fn stop_turn(
    State(app): State<AppState>,
    Extension(caller): Extension<Caller>,
    path: Result<Path<ChatPath>, PathRejection>,
) -> Result<Json<TurnStateView>, ApiError> {
    let chat = chat_id(path)?;
    let turn = app.ask.stop_turn(&caller, chat).await.map_err(refusal)?;
    Ok(Json(TurnStateView { turn }))
}
