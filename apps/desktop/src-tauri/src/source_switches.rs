//! Which sources the user paused, as the server stores it. The tray's Pause posts to the server;
//! this poll brings the switch to the huddle reader (it stops reading) and the drainer (it holds
//! that source's rows `Pending` until Resume).

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use lifefs_core::SourceKind;
use serde::Deserialize;

use crate::server::{ServerClient, ServerError};

const POLL: Duration = Duration::from_secs(10);

/// The paused sources, refreshed every `POLL`. An outage keeps the last known list, so a server
/// restart neither pauses nor resumes anything.
#[derive(Debug, Default)]
pub struct SourceSwitches {
    paused: Mutex<Vec<SourceKind>>,
}

impl SourceSwitches {
    #[must_use]
    pub fn paused(&self) -> Vec<SourceKind> {
        self.paused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[must_use]
    pub fn is_paused(&self, source: SourceKind) -> bool {
        self.paused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&source)
    }

    /// Reads the switches once.
    pub async fn refresh(&self, server: &ServerClient) {
        let rows = match source_connections(server).await {
            Ok(rows) => rows,
            Err(error) => {
                crate::log::debug(error.kind(), "could not read which sources are paused");
                return;
            }
        };
        let paused = paused_sources(&rows);
        let mut stored = self.paused.lock().unwrap_or_else(PoisonError::into_inner);
        log_changes(&stored, &paused);
        *stored = paused;
    }

    /// Refreshes until the app quits.
    pub async fn follow(&self, server: impl Fn() -> ServerClient) {
        loop {
            self.refresh(&server()).await;
            tokio::time::sleep(POLL).await;
        }
    }
}

fn paused_sources(rows: &[ConnectionRow]) -> Vec<SourceKind> {
    let mut paused: Vec<SourceKind> = Vec::new();
    for row in rows {
        if matches!(row.status, ConnectionState::Paused {}) && !paused.contains(&row.source) {
            paused.push(row.source);
        }
    }
    paused
}

fn log_changes(before: &[SourceKind], after: &[SourceKind]) {
    after
        .iter()
        .filter(|source| !before.contains(source))
        .for_each(|source| log_paused(*source));
    before
        .iter()
        .filter(|source| !after.contains(source))
        .for_each(|source| log_resumed(*source));
}

fn log_paused(source: SourceKind) {
    tracing::info!(source.kind = source.to_string(), "the user paused a source");
}

fn log_resumed(source: SourceKind) {
    tracing::info!(
        source.kind = source.to_string(),
        "the user resumed a source"
    );
}

/// One row of `GET /sources`. Only the state's name is read.
#[derive(Deserialize)]
struct ConnectionRow {
    source: SourceKind,
    status: ConnectionState,
}

#[derive(Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum ConnectionState {
    NeedsAuth {},
    Healthy {},
    Degraded {},
    Paused {},
}

async fn source_connections(server: &ServerClient) -> Result<Vec<ConnectionRow>, ServerError> {
    let response = ServerClient::send(server.request(reqwest::Method::GET, "/sources")?).await?;
    response.json().await.map_err(ServerError::Reply)
}
