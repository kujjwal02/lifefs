//! The server's side of the Setup checklist: the AI chosen for notes and its runner's health.

use super::{ServerClient, ServerError};
use crate::server_replies::{AgentHealthView, AgentStatus, LlmProviderName, OwnerSettingsView};

impl ServerClient {
    /// `GET /settings`: the provider chosen for notes, `None` while the owner chose none.
    ///
    /// # Errors
    ///
    /// `ServerError` when the server cannot answer.
    pub async fn llm_provider(&self) -> Result<Option<LlmProviderName>, ServerError> {
        let response = Self::send(self.request(reqwest::Method::GET, "/settings")?).await?;
        let reply: OwnerSettingsView = response.json().await.map_err(ServerError::Reply)?;
        Ok(reply.llm.provider)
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
}
