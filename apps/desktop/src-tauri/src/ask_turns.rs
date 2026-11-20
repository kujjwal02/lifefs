//! Closing the main window stops its Ask turns (decision 86). The answer is stored only when a
//! turn ends, and a closed window has no reader. The window's HTTP stream lives in the HTTP
//! plugin, not in the page, so closing the page does not end it: the app asks the server to stop
//! each running turn of the window's chats instead.

use lifefs_core::chat::ChatTurn;
use tauri::{AppHandle, Manager as _};
use tracing::Instrument as _;

use crate::DesktopState;
use crate::server::{ServerClient, ServerError, TokenFile};
use crate::server_replies::ChatSummaryView;

/// Stops every running turn of the main window's chats. Runs in the background; the window
/// closes at once.
pub fn stop_on_close(app: &AppHandle) {
    let server = app.state::<DesktopState>().server();
    tauri::async_runtime::spawn(
        async move {
            match stop_running_turns(&server).await {
                Ok(0) => {}
                Ok(_) => tracing::info!("the main window closed, so its Ask turns were stopped"),
                Err(error) => crate::log::warn(
                    error.kind(),
                    "the main window closed, but its Ask turns could not be stopped",
                ),
            }
        }
        .instrument(tracing::info_span!("main_window.stop_ask_turns")),
    );
}

/// The window's chats come from its own token: a chat belongs to the token that made it.
async fn stop_running_turns(server: &ServerClient) -> Result<usize, ServerError> {
    let request = server.request_as(TokenFile::MainWindow, reqwest::Method::GET, "/chats")?;
    let chats: Vec<ChatSummaryView> = ServerClient::send(request)
        .await?
        .json()
        .await
        .map_err(ServerError::Reply)?;
    let mut stopped = 0;
    let mut first_failure = None;
    for chat in chats {
        match chat.turn.parse::<ChatTurn>() {
            Ok(ChatTurn::Running) => match stop_turn(server, &chat.id).await {
                Ok(()) => stopped += 1,
                // The other turns still stop; the first failure is the one reported.
                Err(error) => {
                    first_failure.get_or_insert(error);
                }
            },
            Ok(ChatTurn::Idle | ChatTurn::Cancelling | ChatTurn::Failed) => {}
            Err(_) => crate::log::warn(
                "ask.turn_state_unknown",
                "the server sent a chat turn state this app does not know",
            ),
        }
    }
    first_failure.map_or(Ok(stopped), Err)
}

async fn stop_turn(server: &ServerClient, chat_id: &str) -> Result<(), ServerError> {
    let path = format!("/chats/{chat_id}/turns/current");
    let request = server.request_as(TokenFile::MainWindow, reqwest::Method::DELETE, &path)?;
    match ServerClient::send(request).await {
        // 409: the turn ended between the list and the stop.
        Ok(_) | Err(ServerError::Status(reqwest::StatusCode::CONFLICT)) => Ok(()),
        Err(error) => Err(error),
    }
}
