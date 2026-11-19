//! `POST /sources/{source}/pause` and `/resume`, and what the server said to them.

use jiff::Timestamp;
use lifefs_core::{ClosedSet as _, SourceKind};
use reqwest::StatusCode;

use super::{ErrorReply, ReplyCode, ServerClient, ServerError, status_error};

/// What the server did with a pause or resume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceSwitchOutcome {
    Switched,
    /// The source has no connection on the server, such as a calendar never signed in to, so
    /// there is nothing there to pause or resume.
    NoConnection,
}

impl ServerClient {
    /// Pauses or resumes one source. `at` is when the user switched it on this Mac, for a pause
    /// told late; `None` lets the server use its own clock.
    ///
    /// # Errors
    ///
    /// `ServerError` when the server cannot answer.
    pub async fn set_source_paused(
        &self,
        source: SourceKind,
        is_paused: bool,
        at: Option<Timestamp>,
    ) -> Result<SourceSwitchOutcome, ServerError> {
        let verb = if is_paused { "pause" } else { "resume" };
        let path = format!("/sources/{}/{verb}", source.as_str());
        let request = self.request(reqwest::Method::POST, &path)?;
        let request = match at {
            Some(at) => request.json(&serde_json::json!({ "at": at })),
            None => request,
        };
        let response = request.send().await.map_err(ServerError::Transport)?;
        match response.status() {
            status if status.is_success() => Ok(SourceSwitchOutcome::Switched),
            // Only the server's own body says the source has no connection; a 404 from a proxy
            // or another service is a setup fault.
            StatusCode::NOT_FOUND => {
                match response.json::<ErrorReply>().await.map(|reply| reply.code) {
                    Ok(ReplyCode::NotFound) => Ok(SourceSwitchOutcome::NoConnection),
                    Ok(ReplyCode::InvalidParams | ReplyCode::Other) | Err(_) => {
                        Err(status_error(StatusCode::NOT_FOUND))
                    }
                }
            }
            status => Err(status_error(status)),
        }
    }
}
