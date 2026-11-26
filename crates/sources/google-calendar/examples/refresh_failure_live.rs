//! Pulls with a fake token endpoint that answers `invalid_grant`, a 503, and a dead port, and
//! prints the connection state each leaves. Only a refused grant may reach `needs_auth`.

use std::collections::HashMap;
use std::io::Write as _;

use axum::Router;
use axum::http::StatusCode;
use axum::routing::post;
use jiff::Timestamp;
use lifefs_core::{SourceConnection, SourceConnectionEvent, SourceKind};
use lifefs_google_oauth::OAuthClient;
use lifefs_source_google_calendar::GoogleCalendar;
use lifefs_source_sdk::{
    ConnectionKey, CursorChange, ObservationOutcome, PullRecord, SourceObservation,
    SourceRepository, StoredConnection, event_at, moved, pull_once,
};
use tokio::sync::Mutex;

#[derive(Default)]
struct MemoryRepository {
    connections: Mutex<HashMap<String, StoredConnection>>,
}

impl SourceRepository for MemoryRepository {
    type Error = std::convert::Infallible;

    async fn connection(
        &self,
        key: &ConnectionKey,
    ) -> Result<Option<StoredConnection>, Self::Error> {
        Ok(self.connections.lock().await.get(&key.account).cloned())
    }

    async fn apply_event(
        &self,
        key: &ConnectionKey,
        event: &SourceConnectionEvent,
    ) -> Result<SourceConnection, Self::Error> {
        let mut connections = self.connections.lock().await;
        let stored = connections
            .entry(key.account.clone())
            .or_insert_with(|| StoredConnection::new(event_at(event)));
        stored.state = moved(stored.state, event);
        Ok(stored.state)
    }

    async fn record_pull(
        &self,
        key: &ConnectionKey,
        pull: &PullRecord,
    ) -> Result<SourceConnection, Self::Error> {
        let mut connections = self.connections.lock().await;
        let stored = connections
            .entry(key.account.clone())
            .or_insert_with(|| StoredConnection::new(pull.at));
        if let Some(event) = &pull.event {
            stored.state = moved(stored.state, event);
        }
        match &pull.cursor {
            CursorChange::Keep => {}
            CursorChange::Set(cursor) => stored.cursor = Some(cursor.clone()),
            CursorChange::Clear => stored.cursor = None,
        }
        stored.last_attempt_at = pull.last_attempt_at;
        stored.last_success_at = pull.last_success_at.or(stored.last_success_at);
        Ok(stored.state)
    }

    async fn connections(&self) -> Result<Vec<(ConnectionKey, StoredConnection)>, Self::Error> {
        Ok(self
            .connections
            .lock()
            .await
            .iter()
            .map(|(account, stored)| {
                (
                    ConnectionKey {
                        kind: SourceKind::GoogleCalendar,
                        account: account.clone(),
                    },
                    stored.clone(),
                )
            })
            .collect())
    }

    fn put_observation(
        &self,
        _kind: SourceKind,
        _observation: &SourceObservation,
    ) -> impl Future<Output = Result<ObservationOutcome, Self::Error>> + Send {
        std::future::ready(Ok(ObservationOutcome::Inserted))
    }
}

async fn token_endpoint_returning(
    status: StatusCode,
    body: &'static str,
) -> anyhow::Result<String> {
    let app = Router::new().route("/token", post(move || async move { (status, body) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move { axum::serve(listener, app).await });
    Ok(format!("http://{address}/token"))
}

async fn state_after_pull(token_url: &str) -> anyhow::Result<String> {
    let client = OAuthClient::with_token_url("id".into(), "secret".into(), token_url)?;
    let source = GoogleCalendar::new(client, "a@example.com".into(), "refresh".into());
    let repository = MemoryRepository::default();
    pull_once(&source, "a@example.com", &repository, Timestamp::now()).await?;
    let stored = repository
        .connections
        .lock()
        .await
        .get("a@example.com")
        .cloned();
    Ok(format!("{:?}", stored.map(|stored| stored.state)))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let revoked = token_endpoint_returning(
        StatusCode::BAD_REQUEST,
        r#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#,
    )
    .await?;
    let outage = token_endpoint_returning(StatusCode::SERVICE_UNAVAILABLE, "upstream down").await?;
    // A port nothing listens on: the connection is refused, as with a dropped network.
    let dead_port = {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        format!("http://{}/token", listener.local_addr()?)
    };
    let mut out = std::io::stdout();
    for (name, url) in [
        ("invalid_grant", revoked),
        ("503", outage),
        ("no network", dead_port),
    ] {
        writeln!(out, "{name:14} {}", state_after_pull(&url).await?)?;
    }
    Ok(())
}
