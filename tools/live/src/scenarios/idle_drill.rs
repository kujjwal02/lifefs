//! The idle timeout drill (round 5): a call through a 90 s Postgres outage, a call through a 90 s
//! Meet pause, and a pause during which the meeting ends and a new one opens with the same Meet
//! code. Each call must end `idle` one idle timeout after its intake opens again.

use std::time::Duration;

use jiff::Timestamp;
use reqwest::Method;
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::evidence::{self, show};
use crate::link::LinkState;
use crate::live::Live;
use crate::narrate::say;
use crate::server::Timers;
use crate::wait;

pub const TIMERS: Timers = Timers {
    poll_interval_ms: Timers::SHORT.poll_interval_ms,
    idle_sweep_interval_ms: 2_000,
    idle_timeout_ms: 30_000,
};
/// Three idle timeouts, so a wrong end during the outage or pause would show.
const OUTAGE: Duration = Duration::from_secs(90);
const PAUSE: Duration = Duration::from_secs(90);
/// Shorter than the idle timeout restarted by Resume, so the second call opens while the first
/// is still open.
const SAME_CODE_PAUSE: Duration = Duration::from_secs(40);
const STATUS_EVERY: Duration = Duration::from_secs(15);
const SETTLE: Duration = Duration::from_secs(5);
/// One idle timeout plus sweeps, with room for a loaded machine.
const END_LIMIT: Duration = Duration::from_secs(120);

/// One Meet session as the extension sends it. Every line is made up.
struct MeetSession {
    key: String,
    code: String,
    seq: u64,
}

impl MeetSession {
    fn new(name: &str, stamp: i64, code: Option<&str>) -> Self {
        Self {
            key: format!("live-{name}-{stamp}"),
            code: code.map_or_else(|| format!("code{name}{stamp}"), str::to_owned),
            seq: 0,
        }
    }

    /// `call_started`, then three captions.
    async fn open(&mut self, live: &Live, label: &str) -> anyhow::Result<()> {
        self.send(live, true).await?;
        for _ in 0..3 {
            self.send(live, false).await?;
        }
        say(format!(
            "{label}: lines sent, session {}",
            state_of(live, &self.key).await?
        ));
        Ok(())
    }

    async fn send(&mut self, live: &Live, is_start: bool) -> anyhow::Result<()> {
        self.seq += 1;
        let at = Timestamp::now().to_string();
        let event = if is_start {
            json!({"kind": "call_started", "at": at, "platform": "meet", "meeting_code": self.code, "title": "Drill call"})
        } else {
            json!({"kind": "caption", "at": at, "device_id": "d1", "utterance_id": self.seq.to_string(), "version": 1,
                   "speaker": "Tester", "text": format!("drill words {}", self.seq), "source": "dom"})
        };
        let body = json!({"stream_key": self.key, "observed_at": at,
                          "payload": {"seq": self.seq, "received_at": at, "event": event}});
        let reply = live
            .api(
                Method::PUT,
                &format!("/observations/meet/{}:{}", self.key, self.seq),
                Some(&body),
            )
            .await?;
        anyhow::ensure!(
            reply.status / 100 == 2,
            "PUT observation {} answered {}",
            self.seq,
            reply.status
        );
        Ok(())
    }
}

/// # Errors
/// A call did not end within 120 s, or the server refused a request.
pub async fn run(live: &Live) -> anyhow::Result<()> {
    let stamp = Timestamp::now().as_second();
    outage(live, stamp).await?;
    pause(live, stamp).await?;
    same_code(live, stamp).await?;
    let log = live.server_log()?;
    say(format!(
        "sweep failures by kind: {}",
        show(&log.tally("error.kind", &[("body", "idle call sweep failed")]))
    ));
    say(format!(
        "intake changes: {}",
        show(&log.tally("lifecycle.to", &[("lifecycle.name", "call_intake")]))
    ));
    Ok(())
}

async fn outage(live: &Live, stamp: i64) -> anyhow::Result<()> {
    let mut call = MeetSession::new("outage", stamp, None);
    call.open(live, "outage").await?;
    tokio::time::sleep(SETTLE).await;
    live.postgres(LinkState::Down);
    let down = Instant::now();
    while down.elapsed() < OUTAGE {
        tokio::time::sleep(STATUS_EVERY).await;
        say(format!(
            "outage: down, /calls/live -> {}",
            live.api(Method::GET, "/calls/live", None).await?.status
        ));
    }
    live.postgres(LinkState::Up);
    let up = Instant::now();
    say(format!(
        "outage: session {}",
        state_of(live, &call.key).await?
    ));
    wait_end(live, &call.key).await?;
    say(format!(
        "outage: ended {} s after the link came back",
        up.elapsed().as_secs()
    ));
    report_calls(live, "outage", &call.key).await
}

async fn pause(live: &Live, stamp: i64) -> anyhow::Result<()> {
    let mut call = MeetSession::new("pause", stamp, None);
    call.open(live, "pause").await?;
    tokio::time::sleep(SETTLE).await;
    source(live, "pause").await?;
    let paused = Instant::now();
    while paused.elapsed() < PAUSE {
        tokio::time::sleep(STATUS_EVERY).await;
        say(format!(
            "pause: session {}",
            state_of(live, &call.key).await?
        ));
    }
    source(live, "resume").await?;
    let resumed = Instant::now();
    wait_end(live, &call.key).await?;
    say(format!(
        "pause: ended {} s after Resume",
        resumed.elapsed().as_secs()
    ));
    report_calls(live, "pause", &call.key).await
}

/// The host drops a `call_ended` stored during a pause, so the first call ends idle, and the
/// next meeting with the same code must open a second call.
async fn same_code(live: &Live, stamp: i64) -> anyhow::Result<()> {
    let shared = format!("codesame{stamp}");
    let mut first = MeetSession::new("sameA", stamp, Some(&shared));
    first.open(live, "sameA").await?;
    source(live, "pause").await?;
    tokio::time::sleep(SAME_CODE_PAUSE).await;
    source(live, "resume").await?;
    let mut second = MeetSession::new("sameB", stamp, Some(&shared));
    second.open(live, "sameB").await?;
    tokio::time::sleep(SETTLE).await;
    let (first_state, second_state) = (
        state_of(live, &first.key).await?,
        state_of(live, &second.key).await?,
    );
    say(format!("same: A {first_state}, B {second_state}"));
    say(format!(
        "same: calls A {}; calls B {}",
        evidence::calls_of(live, &first.key).await?,
        evidence::calls_of(live, &second.key).await?
    ));
    say(format!(
        "same: transitions A (UTC) {}",
        evidence::transitions_of(live, &first.key).await?
    ));
    say(format!(
        "same: transitions B (UTC) {}",
        evidence::transitions_of(live, &second.key).await?
    ));
    live.check(
        "same: A ended and B records a call of its own",
        first_state == "not live" && second_state == "recording",
    );
    let calls = live
        .rows(
            "SELECT count(DISTINCT call_id)::text FROM call_sessions WHERE stream_key IN ($1, $2)",
            &[&first.key, &second.key],
        )
        .await?;
    live.check("same: two calls for the one Meet code", calls == ["2"]);
    Ok(())
}

async fn report_calls(live: &Live, label: &str, session: &str) -> anyhow::Result<()> {
    let calls = live
        .rows(
            "SELECT c.state::text, coalesce(c.call->>'reason', '') FROM calls c \
             WHERE c.id IN (SELECT call_id FROM call_sessions WHERE stream_key = $1)",
            &[session],
        )
        .await?;
    say(format!(
        "{label}: calls {}",
        evidence::calls_of(live, session).await?
    ));
    say(format!(
        "{label}: transitions (UTC) {}",
        evidence::transitions_of(live, session).await?
    ));
    live.check(
        &format!("{label}: one call, ended idle"),
        calls == ["ended idle"],
    );
    Ok(())
}

async fn source(live: &Live, action: &str) -> anyhow::Result<()> {
    let status = live
        .api(Method::POST, &format!("/sources/meet/{action}"), None)
        .await?
        .status;
    say(format!("POST /sources/meet/{action} -> {status}"));
    anyhow::ensure!(status == 204, "{action} answered {status}");
    Ok(())
}

async fn wait_end(live: &Live, session: &str) -> anyhow::Result<()> {
    wait::until(&format!("call {session} to end"), END_LIMIT, || async {
        Ok((state_of(live, session).await? == "not live").then_some(()))
    })
    .await
}

/// The session's state in `/calls/live`, `not live`, or `http <status>`.
async fn state_of(live: &Live, session: &str) -> anyhow::Result<String> {
    let reply = live.api(Method::GET, "/calls/live", None).await?;
    if reply.status != 200 {
        return Ok(format!("http {}", reply.status));
    }
    let calls = reply.json()?;
    let state = calls
        .as_array()
        .into_iter()
        .flatten()
        .find(|call| call.get("session_id").and_then(Value::as_str) == Some(session))
        .and_then(|call| call.pointer("/status/state"))
        .and_then(Value::as_str)
        .unwrap_or("not live");
    Ok(state.to_owned())
}
