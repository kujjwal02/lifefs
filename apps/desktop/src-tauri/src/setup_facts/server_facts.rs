//! The server's facts of the Setup checklist, read with the device token. The main window's
//! token cannot read `/settings` or `/agents/health`, so both windows ask here and derive the
//! checklist from the same facts (decision 110). The types below mirror the server's generated
//! enums on purpose: they carry only the closed facts to the webview, never a raw reply, and a
//! new server variant fails this build until it is mapped.

#![allow(
    clippy::needless_pass_by_value,
    reason = "Tauri hands commands their `AppHandle` by value"
)]

use lifefs_core::SourceKind;
use serde::Serialize;
use tauri::{AppHandle, Manager as _};

use crate::server::{ServerClient, ServerError};
use crate::server_replies::{AgentStatus, ConnectionName, LlmProviderName};
use crate::state::DesktopState;

/// The AI the owner chose to write notes.
#[derive(Debug, Clone, Copy, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ChosenAi {
    None,
    ClaudeCode,
    Anthropic,
    OpenaiCompatible,
}

/// The note runner's last check, as `GET /agents/health` reports it.
#[derive(Debug, Clone, Copy, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum RunnerHealth {
    Ready,
    SignedOut,
    Missing,
    Failing,
    Checking,
}

/// A source's connection, as `GET /sources/health` names it.
#[derive(Debug, Clone, Copy, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SourceConnection {
    Healthy,
    Degraded,
    NeedsAuth,
    Paused,
}

/// What the server knows of Google. The server lists a source only once it holds a grant.
#[derive(Debug, Clone, Copy, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GoogleFact {
    NotConnected,
    Connected { calendar: SourceConnection },
}

#[derive(Debug, Clone, Copy, Serialize, specta::Type)]
pub struct NotesAiFact {
    pub chosen: ChosenAi,
    pub runner: RunnerHealth,
}

/// Why the server's facts could not be read, as a sentence the checklist shows.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SetupServerFacts {
    Read {
        notes_ai: NotesAiFact,
        google: GoogleFact,
    },
    Unread {
        message: String,
    },
}

const fn chosen_of(provider: Option<LlmProviderName>) -> ChosenAi {
    match provider {
        None => ChosenAi::None,
        Some(LlmProviderName::ClaudeCode) => ChosenAi::ClaudeCode,
        Some(LlmProviderName::Anthropic) => ChosenAi::Anthropic,
        Some(LlmProviderName::OpenaiCompatible) => ChosenAi::OpenaiCompatible,
    }
}

const fn runner_of(status: AgentStatus) -> RunnerHealth {
    match status {
        AgentStatus::Ready => RunnerHealth::Ready,
        AgentStatus::SignedOut => RunnerHealth::SignedOut,
        AgentStatus::Missing => RunnerHealth::Missing,
        AgentStatus::Failing => RunnerHealth::Failing,
        AgentStatus::Checking => RunnerHealth::Checking,
    }
}

const fn connection_of(connection: ConnectionName) -> SourceConnection {
    match connection {
        ConnectionName::Healthy => SourceConnection::Healthy,
        ConnectionName::Degraded => SourceConnection::Degraded,
        ConnectionName::NeedsAuth => SourceConnection::NeedsAuth,
        ConnectionName::Paused => SourceConnection::Paused,
    }
}

/// Google as Setup sees it. The Google accounts work replaces this read with its account list.
async fn google_fact(server: &ServerClient) -> Result<GoogleFact, ServerError> {
    let sources = server.sources_health().await?;
    Ok(sources
        .into_iter()
        .find(|health| health.source == SourceKind::GoogleCalendar)
        .map_or(GoogleFact::NotConnected, |health| GoogleFact::Connected {
            calendar: connection_of(health.connection),
        }))
}

async fn read_facts(server: &ServerClient) -> Result<SetupServerFacts, ServerError> {
    let (provider, status, google) = tokio::try_join!(
        server.llm_provider(),
        server.agent_status(),
        google_fact(server)
    )?;
    Ok(SetupServerFacts::Read {
        notes_ai: NotesAiFact {
            chosen: chosen_of(provider),
            runner: runner_of(status),
        },
        google,
    })
}

const fn unread_message(error: &ServerError) -> &'static str {
    match error {
        ServerError::Transport(_) => {
            "The server did not answer, so Google and the notes AI cannot be checked yet."
        }
        ServerError::Status(_) | ServerError::Reply(_) => {
            "The server's answer could not be read, so Google and the notes AI cannot be checked."
        }
        ServerError::NoToken | ServerError::TokenFileExposed | ServerError::Refused(_) => {
            "This Mac has no working server token, so Google and the notes AI cannot be checked."
        }
    }
}

/// The server's facts of the Setup checklist. A failed read is a fact too: the checklist shows
/// it on the steps that need the server.
#[tauri::command]
#[specta::specta]
pub async fn setup_server_facts(app: AppHandle) -> SetupServerFacts {
    let server = app.state::<DesktopState>().server();
    match read_facts(&server).await {
        Ok(facts) => facts,
        Err(error) => {
            tracing::debug!(error.kind = error.kind(), "setup could not read the server");
            SetupServerFacts::Unread {
                message: unread_message(&error).to_owned(),
            }
        }
    }
}
