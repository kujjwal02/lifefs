//! The server's side of the Setup checklist: the AI chosen for notes, its runner's health and the
//! Google accounts. Also the server's time zone, which the Mac shows times in.

use super::{ServerClient, ServerError};
use crate::server_replies::{
    AgentHealthView, AgentStatus, GoogleAccountView, GoogleAccountsView, OwnerSettingsView,
};

impl ServerClient {
    /// `GET /settings`: the owner's settings. Setup reads the provider chosen for notes, and
    /// each server poll reads `time_zone_in_effect`, the zone the Mac shows times in
    /// (decision 127).
    ///
    /// # Errors
    ///
    /// `ServerError` when the server cannot answer.
    pub async fn owner_settings(&self) -> Result<OwnerSettingsView, ServerError> {
        let response = Self::send(self.request(reqwest::Method::GET, "/settings")?).await?;
        response.json().await.map_err(ServerError::Reply)
    }

    /// `GET /agents/health`: whether the runner that writes notes answers.
    ///
    /// # Errors
    ///
    /// `ServerError` when the server cannot answer.
    pub async fn agent_status(&self) -> Result<AgentStatus, ServerError> {
        let response = Self::send(self.request(reqwest::Method::GET, "/agents/health")?).await?;
        let reply: AgentHealthView = response.json().await.map_err(ServerError::Reply)?;
        Ok(reply.status)
    }

    /// `GET /google/accounts`: the signed-in Google accounts, in calendar match order.
    ///
    /// # Errors
    ///
    /// `ServerError` when the server cannot answer.
    pub async fn google_accounts(&self) -> Result<Vec<GoogleAccountView>, ServerError> {
        let response = Self::send(self.request(reqwest::Method::GET, "/google/accounts")?).await?;
        let reply: GoogleAccountsView = response.json().await.map_err(ServerError::Reply)?;
        Ok(reply.accounts)
    }
}
