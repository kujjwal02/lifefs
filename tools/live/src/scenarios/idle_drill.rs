//! The idle timeout drill, on a 30 s idle timeout. A call through a 90 s Postgres outage ends
//! `idle` one idle timeout after its intake opens again. Under decision 54 a Meet pause stops
//! content, not the call's life: heartbeats keep a paused call open as one call, a meeting that
//! ends during a pause ends at once, and a second tab on the same code joins the open call. A
//! same-code meeting after a deliberate end opens a call of its own; after a dropped call it
//! rejoins. A drop end is provisional: a `left` that arrives after the idle end settles it, and a
//! sibling tab that went silent does not hold the call against the last tab's `left`.

use std::time::Duration;

use jiff::Timestamp;
use reqwest::Method;
use tokio::time::Instant;

use crate::evidence::{self, show};
use crate::link::LinkState;
use crate::live::Live;
use crate::narrate::say;
use crate::server::Timers;
use crate::wait;

use super::meet_session::{MeetSession, state_of};

pub const TIMERS: Timers = Timers {
    poll_interval_ms: Timers::SHORT.poll_interval_ms,
    idle_sweep_interval_ms: 2_000,
    idle_timeout_ms: 30_000,
};
/// Three idle timeouts, so a wrong end during the outage or pause would show.
const OUTAGE: Duration = Duration::from_secs(90);
const PAUSE: Duration = Duration::from_secs(90);
/// More than one idle timeout, so only heartbeats keep the second tab's call open.
const TWO_TAB_PAUSE: Duration = Duration::from_secs(40);
const STATUS_EVERY: Duration = Duration::from_secs(15);
/// The tab's real heartbeat is one a minute; the drill sends them faster than its 30 s timeout.
const HEARTBEAT_EVERY: Duration = Duration::from_secs(10);
const SETTLE: Duration = Duration::from_secs(5);
/// Over core's sibling live window (two 60 s heartbeats), so the silent tab no longer holds.
const SIBLING_SILENCE: Duration = Duration::from_secs(130);
/// One idle timeout plus sweeps, with room for a loaded machine.
const END_LIMIT: Duration = Duration::from_secs(120);
/// A `call_ended` line ends its call at once; the sweep interval is 2 s.
const PROMPT_END_LIMIT: Duration = Duration::from_secs(10);

/// # Errors
/// A call did not end within its limit, or the server refused a request.
pub async fn run(live: &Live) -> anyhow::Result<()> {
    let stamp = Timestamp::now().as_second();
    outage(live, stamp).await?;
    pause(live, stamp).await?;
    end_in_pause(live, stamp).await?;
    second_tab(live, stamp).await?;
    same_code_after_end(live, stamp).await?;
    same_code_after_drop(live, stamp).await?;
    idle_then_left(live, stamp).await?;
    dead_sibling(live, stamp).await?;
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
    wait_end(live, &call.key, END_LIMIT).await?;
    say(format!(
        "outage: ended {} s after the link came back",
        up.elapsed().as_secs()
    ));
    report_calls(live, "outage", &call.key, "ended idle").await
}

/// A paused call stays open as one call through three idle timeouts on heartbeats alone, then
/// ends with its real reason.
async fn pause(live: &Live, stamp: i64) -> anyhow::Result<()> {
    let mut call = MeetSession::new("pause", stamp, None);
    call.open(live, "pause").await?;
    tokio::time::sleep(SETTLE).await;
    source(live, "pause").await?;
    let paused = Instant::now();
    let mut stayed_open = true;
    let mut next_status = Duration::ZERO;
    while paused.elapsed() < PAUSE {
        call.heartbeat(live).await?;
        tokio::time::sleep(HEARTBEAT_EVERY).await;
        let state = state_of(live, &call.key).await?;
        stayed_open &= state != "not live";
        if paused.elapsed() >= next_status {
            say(format!("pause: session {state}"));
            next_status += STATUS_EVERY;
        }
    }
    live.check(
        "pause: the call stayed open for three idle timeouts on heartbeats",
        stayed_open,
    );
    source(live, "resume").await?;
    call.caption(live).await?;
    call.end(live, "left").await?;
    wait_end(live, &call.key, PROMPT_END_LIMIT).await?;
    report_calls(live, "pause", &call.key, "ended left").await?;
    count_calls(live, "pause", &[&call.key], 1).await
}

/// A meeting that ends during a pause ends at once with its real reason, not at Resume.
async fn end_in_pause(live: &Live, stamp: i64) -> anyhow::Result<()> {
    let mut call = MeetSession::new("endpause", stamp, None);
    call.open(live, "endpause").await?;
    source(live, "pause").await?;
    call.heartbeat(live).await?;
    call.end(live, "left").await?;
    let ended = Instant::now();
    wait_end(live, &call.key, PROMPT_END_LIMIT).await?;
    say(format!(
        "endpause: ended {} ms after call_ended, still paused",
        ended.elapsed().as_millis()
    ));
    source(live, "resume").await?;
    report_calls(live, "endpause", &call.key, "ended left").await
}

/// A second tab on the same code during a pause joins the open call, and the call ends when the
/// last tab does.
async fn second_tab(live: &Live, stamp: i64) -> anyhow::Result<()> {
    let shared = format!("codetabs{stamp}");
    let mut first = MeetSession::new("tabA", stamp, Some(&shared));
    first.open(live, "tabA").await?;
    source(live, "pause").await?;
    let mut second = MeetSession::new("tabB", stamp, Some(&shared));
    second.start_while_paused(live).await?;
    beat_both(live, &mut first, &mut second).await?;
    say(format!(
        "tabs: A {}, B {}",
        state_of(live, &first.key).await?,
        state_of(live, &second.key).await?
    ));
    count_calls(
        live,
        "tabs: both sessions on one call",
        &[&first.key, &second.key],
        1,
    )
    .await?;
    source(live, "resume").await?;
    first.end(live, "tab_closed").await?;
    tokio::time::sleep(SETTLE).await;
    live.check(
        "tabs: the call stays open while tab B is in it",
        state_of(live, &second.key).await? != "not live",
    );
    second.end(live, "left").await?;
    wait_end(live, &second.key, PROMPT_END_LIMIT).await?;
    say(format!(
        "tabs: transitions (UTC) {}",
        evidence::transitions_of(live, &first.key).await?
    ));
    Ok(())
}

/// A meeting that ended on purpose (`call_ended` during a pause) never rejoins: the next meeting
/// with the same code is a call of its own. Passes once `p2/r7-rejoin` is merged: before it,
/// a rejoin inside the window takes the new session back into the ended call.
async fn same_code_after_end(live: &Live, stamp: i64) -> anyhow::Result<()> {
    let shared = format!("codeended{stamp}");
    let mut first = MeetSession::new("endA", stamp, Some(&shared));
    first.open(live, "endA").await?;
    source(live, "pause").await?;
    first.end(live, "left").await?;
    wait_end(live, &first.key, PROMPT_END_LIMIT).await?;
    source(live, "resume").await?;
    let mut second = MeetSession::new("endB", stamp, Some(&shared));
    second.open(live, "endB").await?;
    tokio::time::sleep(SETTLE).await;
    let second_state = state_of(live, &second.key).await?;
    say(format!(
        "same-ended: calls A {}; calls B {}",
        evidence::calls_of(live, &first.key).await?,
        evidence::calls_of(live, &second.key).await?
    ));
    live.check(
        "same-ended: B records a call of its own",
        second_state == "recording",
    );
    count_calls(live, "same-ended: two calls", &[&first.key, &second.key], 2).await
}

/// A call the app lost (no heartbeat, so it ends `idle`) is the one a same-code session rejoins
/// inside the rejoin window. Passes once `p2/r7-rejoin` is merged, as it keeps this case.
async fn same_code_after_drop(live: &Live, stamp: i64) -> anyhow::Result<()> {
    let shared = format!("codedrop{stamp}");
    let mut first = MeetSession::new("dropA", stamp, Some(&shared));
    first.open(live, "dropA").await?;
    wait_end(live, &first.key, END_LIMIT).await?;
    let mut second = MeetSession::new("dropB", stamp, Some(&shared));
    second.open(live, "dropB").await?;
    tokio::time::sleep(SETTLE).await;
    say(format!(
        "same-dropped: calls A {}; calls B {}",
        evidence::calls_of(live, &first.key).await?,
        evidence::calls_of(live, &second.key).await?
    ));
    live.check(
        "same-dropped: B is live",
        state_of(live, &second.key).await? == "recording",
    );
    count_calls(
        live,
        "same-dropped: one call",
        &[&first.key, &second.key],
        1,
    )
    .await?;
    second.end(live, "left").await?;
    wait_end(live, &second.key, PROMPT_END_LIMIT).await
}

/// Heartbeats from both tabs through the pause, the only thing that keeps the call open.
/// The server guesses `idle` while the tab's lines wait elsewhere; the tab's `left`, arriving
/// after, settles the end to `left` at its own time (decision 55).
async fn idle_then_left(live: &Live, stamp: i64) -> anyhow::Result<()> {
    let mut call = MeetSession::new("settle", stamp, None);
    call.open(live, "settle").await?;
    wait_end(live, &call.key, END_LIMIT).await?;
    report_calls(live, "settle: idle first", &call.key, "ended idle").await?;
    call.end(live, "left").await?;
    tokio::time::sleep(SETTLE).await;
    report_calls(live, "settle", &call.key, "ended left").await
}

/// Tab A goes silent (a crash the worker never saw) while tab B stays. B's `left`, more than two
/// heartbeats after A's last line, ends the call `left`: A no longer holds it.
async fn dead_sibling(live: &Live, stamp: i64) -> anyhow::Result<()> {
    let shared = format!("codesibling{stamp}");
    let mut first = MeetSession::new("deadA", stamp, Some(&shared));
    first.open(live, "deadA").await?;
    let mut second = MeetSession::new("liveB", stamp, Some(&shared));
    second.start(live).await?;
    let silent_since = Instant::now();
    while silent_since.elapsed() < SIBLING_SILENCE {
        second.heartbeat(live).await?;
        tokio::time::sleep(HEARTBEAT_EVERY).await;
    }
    second.end(live, "left").await?;
    wait_end(live, &second.key, PROMPT_END_LIMIT).await?;
    report_calls(live, "sibling", &second.key, "ended left").await
}

async fn beat_both(
    live: &Live,
    first: &mut MeetSession,
    second: &mut MeetSession,
) -> anyhow::Result<()> {
    let paused = Instant::now();
    while paused.elapsed() < TWO_TAB_PAUSE {
        first.heartbeat(live).await?;
        second.heartbeat(live).await?;
        tokio::time::sleep(HEARTBEAT_EVERY).await;
    }
    Ok(())
}

async fn count_calls(
    live: &Live,
    label: &str,
    sessions: &[&str],
    expected: usize,
) -> anyhow::Result<()> {
    let calls = live
        .rows(
            "SELECT count(DISTINCT call_id)::text FROM call_sessions WHERE stream_key = ANY(string_to_array($1, ','))",
            &[&sessions.join(",")],
        )
        .await?;
    live.check(
        &format!("{label} ({expected} expected)"),
        calls == [expected.to_string()],
    );
    Ok(())
}

async fn report_calls(
    live: &Live,
    label: &str,
    session: &str,
    expected: &str,
) -> anyhow::Result<()> {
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
        &format!("{label}: one call, {expected}"),
        calls == [expected],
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

async fn wait_end(live: &Live, session: &str, limit: Duration) -> anyhow::Result<()> {
    wait::until(&format!("call {session} to end"), limit, || async {
        Ok((state_of(live, session).await? == "not live").then_some(()))
    })
    .await
}
