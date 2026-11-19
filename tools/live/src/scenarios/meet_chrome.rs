//! Phase 2 checks E4 and E5 through the real extension in headless Chromium, on a fake Meet page.
//! The chain is extension, native host (the kit), host outbox, drain loop, server.
//!
//! - E4: every session's lines reach the server as `<session_id>:1..N` with no gap, N equal to
//!   the extension's last seq, through a SIGKILL of the server mid-call and a restart.
//! - E5 (decision 55): a reload or a tab crash and a rejoin within the window give one call; a
//!   Leave press or a tab close gives a new call on the next join; no lines for the idle timeout
//!   end the call `idle`, and a rejoin inside the window takes it back. A restart keeps open calls.

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

use crate::evidence;
use crate::live::Live;
use crate::narrate::say;
use crate::server::Timers;
use crate::wait;

use super::chrome_browser::{Browser, Drained, drain_forever};
use super::meet_session::state_of;

/// The rejoin window is two idle timeouts: 60 s. The DOM caption reader starts 20 s after a join,
/// so the idle timeout must exceed that quiet start.
pub const TIMERS: Timers = Timers {
    poll_interval_ms: Timers::SHORT.poll_interval_ms,
    idle_sweep_interval_ms: 1_000,
    idle_timeout_ms: 30_000,
};
const CODE: &str = "lfs-live-run";
const CAPTURE: Duration = Duration::from_secs(25);
const OUTAGE: Duration = Duration::from_secs(8);
const SETTLE: Duration = Duration::from_secs(6);
const JOIN_LIMIT: Duration = Duration::from_secs(20);
const END_LIMIT: Duration = Duration::from_secs(20);
/// One idle timeout and sweeps, with room for a loaded machine.
const IDLE_END_LIMIT: Duration = Duration::from_secs(60);
const DRAIN_LIMIT: Duration = Duration::from_secs(40);

/// # Errors
/// The browser, the driver or the server failed. A broken rule is a failed check.
pub async fn run(live: &Live) -> anyhow::Result<()> {
    let started = Instant::now();
    let host_dir = live.run_dir().join("host");
    std::fs::create_dir_all(&host_dir)?;
    let outbox_path = host_dir.join("outbox.sqlite");
    let drained = Drained::default();
    let mut browser = Browser::start(live, &host_dir).await?;
    let outcome = tokio::select! {
        outcome = drive(live, &mut browser, &drained) => outcome,
        () = drain_forever(live, &outbox_path, &drained) => Ok(()),
    };
    browser.quit().await;
    say(format!(
        "meet-chrome: wall time {} s",
        started.elapsed().as_secs()
    ));
    outcome
}

async fn drive(live: &Live, browser: &mut Browser, drained: &Drained) -> anyhow::Result<()> {
    let first = join(browser, "a1").await?;
    tokio::time::sleep(CAPTURE).await;
    restart(live, &first, drained).await?;

    browser
        .ask(json!({"command": "reload", "tab": "a1"}))
        .await?;
    tokio::time::sleep(SETTLE).await;
    let reloaded = session_of(browser, "a1").await?;
    live.check("e5 reload: the tab keeps its session", reloaded == first);
    calls(live, "e5 reload: one call", &[&first], 1).await?;

    browser
        .ask(json!({"command": "leave", "tab": "a1"}))
        .await?;
    wait_end(live, &first, END_LIMIT).await?;
    report(live, "e5 leave", &first, "ended left").await?;
    browser
        .ask(json!({"command": "close", "tab": "a1"}))
        .await?;
    let after_leave = join(browser, "a2").await?;
    tokio::time::sleep(SETTLE).await;
    calls(
        live,
        "e5 join after leave: a new call",
        &[&first, &after_leave],
        2,
    )
    .await?;

    browser
        .ask(json!({"command": "close", "tab": "a2"}))
        .await?;
    wait_end(live, &after_leave, END_LIMIT).await?;
    report(live, "e5 tab close", &after_leave, "ended tab_closed").await?;
    let after_close = join(browser, "a3").await?;
    tokio::time::sleep(SETTLE).await;
    calls(
        live,
        "e5 join after tab close: a new call",
        &[&after_leave, &after_close],
        2,
    )
    .await?;

    // A crashed tab sends nothing more: the call ends idle, and a rejoin inside the window
    // takes it back.
    browser
        .ask(json!({"command": "crash", "tab": "a3"}))
        .await?;
    let quiet = Instant::now();
    wait_end(live, &after_close, IDLE_END_LIMIT).await?;
    say(format!(
        "e5 crash: ended {} s after the crash",
        quiet.elapsed().as_secs()
    ));
    report(live, "e5 crash then idle", &after_close, "ended idle").await?;
    let after_crash = join(browser, "a4").await?;
    tokio::time::sleep(SETTLE).await;
    calls(
        live,
        "e5 rejoin after crash: one call",
        &[&after_close, &after_crash],
        1,
    )
    .await?;
    live.check(
        "e5 rejoin after crash: the call records again",
        state_of(live, &after_crash).await? == "recording",
    );
    browser
        .ask(json!({"command": "leave", "tab": "a4"}))
        .await?;
    wait_end(live, &after_crash, END_LIMIT).await?;

    no_gaps(live, browser, drained).await
}

/// Opens the fake call in a new tab and returns the session the tab numbers its events in.
async fn join(browser: &mut Browser, tab: &str) -> anyhow::Result<String> {
    browser
        .ask(json!({"command": "open", "tab": tab, "code": CODE}))
        .await?;
    let session = session_of(browser, tab).await?;
    say(format!("tab {tab}: session {session}"));
    Ok(session)
}

async fn session_of(browser: &mut Browser, tab: &str) -> anyhow::Result<String> {
    let answer = browser
        .ask(json!({"command": "session", "tab": tab}))
        .await?;
    answer["session_id"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("tab {tab} has no session"))
}

/// SIGKILL mid-call, a restart, and the drain afterwards. The call stays open as one call.
async fn restart(live: &Live, session: &str, drained: &Drained) -> anyhow::Result<()> {
    wait::until("the first call to record", JOIN_LIMIT, || async {
        Ok((state_of(live, session).await? == "recording").then_some(()))
    })
    .await?;
    let calls_before = evidence::calls_of(live, session).await?;
    live.crash_server().await?;
    tokio::time::sleep(OUTAGE).await;
    let failed = drained.failed_passes.load(Ordering::SeqCst);
    let uploaded = drained.uploaded.load(Ordering::SeqCst);
    say(format!(
        "e4 outage: {failed} failed drain passes while the server was down"
    ));
    live.serve(TIMERS).await?;
    let back = Instant::now();
    wait::until("the outbox to drain", DRAIN_LIMIT, || async {
        Ok((drained.last_claimed.load(Ordering::SeqCst) == 0).then_some(()))
    })
    .await?;
    say(format!(
        "e4 restart: {} lines uploaded after the restart, drained in {} ms",
        drained.uploaded.load(Ordering::SeqCst) - uploaded,
        back.elapsed().as_millis()
    ));
    live.check(
        "e4 outage: uploads failed while the server was down",
        failed > 0,
    );
    let calls_after = evidence::calls_of(live, session).await?;
    say(format!(
        "e5 restart: calls before {calls_before}; after {calls_after}"
    ));
    live.check(
        "e5 restart: the open call stays open as the same call",
        calls_after == calls_before && state_of(live, session).await? == "recording",
    );
    Ok(())
}

/// E4: once the extension's queue and the outbox are empty, each session's stored lines are
/// exactly seq 1..last seq.
async fn no_gaps(live: &Live, browser: &mut Browser, drained: &Drained) -> anyhow::Result<()> {
    // The driver needs `&mut`, so this bounded wait is a loop of its own.
    let deadline = Instant::now() + DRAIN_LIMIT;
    let book = loop {
        let book = browser.ask(json!({"command": "book"})).await?;
        let queued = book["queued"].as_object().map_or(0, |queued| {
            queued.values().filter_map(Value::as_u64).sum::<u64>()
        });
        if queued == 0 && drained.last_claimed.load(Ordering::SeqCst) == 0 {
            break book;
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "the extension queue held {queued} lines after {} s",
            DRAIN_LIMIT.as_secs()
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    let sessions = book["sessions"].as_array().cloned().unwrap_or_default();
    live.check("e4: the extension holds sessions", !sessions.is_empty());
    for session in sessions {
        let id = session["session_id"].as_str().unwrap_or_default();
        let last_seq = session["last_seq"].as_u64().unwrap_or(0);
        let stored = live
            .rows(
                "SELECT split_part(external_id, ':', 2) FROM observations \
                 WHERE source_kind = 'meet' AND stream_key = $1",
                &[id],
            )
            .await?;
        let seqs: BTreeSet<u64> = stored.iter().filter_map(|seq| seq.parse().ok()).collect();
        let expected: BTreeSet<u64> = (1..=last_seq).collect();
        say(format!(
            "e4 {id}: extension last seq {last_seq}, phase {}, server rows {}, distinct seqs {}",
            session["phase"].as_str().unwrap_or("?"),
            stored.len(),
            seqs.len()
        ));
        live.check(
            &format!("e4 {id}: seq 1..{last_seq}, no gap"),
            seqs == expected,
        );
    }
    Ok(())
}

async fn calls(live: &Live, label: &str, sessions: &[&str], expected: usize) -> anyhow::Result<()> {
    let found = live
        .rows(
            "SELECT count(DISTINCT call_id)::text FROM call_sessions WHERE stream_key = ANY(string_to_array($1, ','))",
            &[&sessions.join(",")],
        )
        .await?;
    say(format!("{label}: {} calls", found.join("")));
    live.check(
        &format!("{label} ({expected} expected)"),
        found == [expected.to_string()],
    );
    Ok(())
}

async fn report(live: &Live, label: &str, session: &str, expected: &str) -> anyhow::Result<()> {
    let calls = live
        .rows(
            "SELECT c.state::text || ' ' || coalesce(c.call->>'reason', '') FROM calls c \
             WHERE c.id IN (SELECT call_id FROM call_sessions WHERE stream_key = $1)",
            &[session],
        )
        .await?;
    say(format!(
        "{label}: calls {}",
        evidence::calls_of(live, session).await?
    ));
    live.check(
        &format!("{label}: {expected}"),
        calls.iter().any(|call| call == expected),
    );
    Ok(())
}

async fn wait_end(live: &Live, session: &str, limit: Duration) -> anyhow::Result<()> {
    wait::until(&format!("call of {session} to end"), limit, || async {
        Ok((state_of(live, session).await? == "not live").then_some(()))
    })
    .await
}
