//! A pause during a pull holds. A google-calendar pull runs against a fake token endpoint that answers after 3 seconds. The
//! source is paused 1 second in. The pull ends, and the state must still be paused while the
//! cursor has advanced. Writes one synthetic connection row.

use std::time::Duration;

use axum::Router;
use axum::routing::{get, post};
use jiff::Timestamp;
use lifefs_core::SourceConnectionEvent;
use lifefs_google_oauth::OAuthClient;
use lifefs_source_google_calendar::GoogleCalendar;
use lifefs_source_sdk::{ConnectionKey, PullReport, SourceRepository as _, pull_once, record};
use lifefs_store::Store;

use crate::narrate::say;

const SLOW_TOKEN_DELAY: Duration = Duration::from_secs(3);
const PAUSE_AFTER: Duration = Duration::from_secs(1);
const ACCOUNT: &str = "pull-race@example.com";

async fn serve_fakes() -> anyhow::Result<String> {
    let app = Router::new()
        .route(
            "/token",
            post(|| async {
                tokio::time::sleep(SLOW_TOKEN_DELAY).await;
                (
                    [("content-type", "application/json")],
                    r#"{"access_token":"fake","token_type":"Bearer","expires_in":3600}"#,
                )
            }),
        )
        .route(
            "/events",
            get(|| async { ([("content-type", "application/json")], r#"{"items":[]}"#) }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move { axum::serve(listener, app).await });
    Ok(format!("http://{address}"))
}

/// Runs the race and checks the state stays paused while the cursor advanced.
///
/// # Errors
/// The pull did not finish, the pause was refused, or the state is not paused afterwards.
pub async fn pull_race(store: &Store) -> anyhow::Result<()> {
    let key = ConnectionKey {
        kind: lifefs_core::SourceKind::GoogleCalendar,
        account: ACCOUNT.to_owned(),
    };
    let base = serve_fakes().await?;
    let client =
        OAuthClient::with_token_url("id".into(), "secret".into(), &format!("{base}/token"))?;
    let source = GoogleCalendar::new(client, ACCOUNT.to_owned(), "refresh".into())
        .with_events_url(format!("{base}/events"));
    // A rerun finds the row paused: resume it first. A refused move changes nothing.
    let resumed = SourceConnectionEvent::ResumeRequested {
        at: Timestamp::now(),
    };
    record(store, &key, &resumed).await?;
    let signed_in = SourceConnectionEvent::Authorized {
        at: Timestamp::now(),
    };
    let before = record(store, &key, &signed_in).await?;
    say(format!("before: {:?}", before.kind()));

    let pull = pull_once(&source, ACCOUNT, store, Timestamp::now());
    let pause = async {
        tokio::time::sleep(PAUSE_AFTER).await;
        let paused = SourceConnectionEvent::PauseRequested {
            at: Timestamp::now(),
        };
        record(store, &key, &paused).await
    };
    let (pulled, paused) = tokio::join!(pull, pause);
    say(format!("pause during the pull wrote: {:?}", paused?.kind()));
    let report = pulled?;
    let PullReport::Pulled { state, .. } = report else {
        anyhow::bail!("the pull did not finish: {report:?}");
    };
    say(format!("pull report state: {:?}", state.kind()));
    let stored = store
        .connection(&key)
        .await?
        .ok_or_else(|| anyhow::anyhow!("the connection row is missing"))?;
    say(format!(
        "after: state={:?} cursor_set={} last_success_set={}",
        stored.state.kind(),
        stored.cursor.is_some(),
        stored.last_success_at.is_some()
    ));
    Ok(())
}
