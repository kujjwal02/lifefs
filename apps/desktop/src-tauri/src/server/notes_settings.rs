//! `GET /settings/notes`, as far as the menu reads it: the notes folder.

use serde::Deserialize;

use super::{ServerClient, ServerError};

/// The reply holds the file name pattern too; the menu reads the folder.
#[derive(Deserialize)]
struct NotesSettingsReply {
    folder: String,
}

impl ServerClient {
    /// The folder the server writes notes to.
    ///
    /// # Errors
    ///
    /// `ServerError` when the server cannot answer.
    pub async fn notes_folder(&self) -> Result<String, ServerError> {
        let response = Self::send(self.request(reqwest::Method::GET, "/settings/notes")?).await?;
        let reply: NotesSettingsReply = response.json().await.map_err(ServerError::Reply)?;
        Ok(reply.folder)
    }
}
