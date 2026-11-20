//! `GET /settings/notes`, as far as the menu reads it: the notes folder.

use super::{ServerClient, ServerError};
use crate::server_replies::NotesSettingsView;

impl ServerClient {
    /// The folder the server writes notes to.
    ///
    /// # Errors
    ///
    /// `ServerError` when the server cannot answer.
    pub async fn notes_folder(&self) -> Result<String, ServerError> {
        let response = Self::send(self.request(reqwest::Method::GET, "/settings/notes")?).await?;
        let reply: NotesSettingsView = response.json().await.map_err(ServerError::Reply)?;
        Ok(reply.folder)
    }
}
