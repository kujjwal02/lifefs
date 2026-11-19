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

use tokio::time::Instant;

use crate::evidence;
use crate::live::Live;
use crate::narrate::say;
use crate::server::Timers;
use crate::wait;

use super::chrome_browser::{Book, Browser, Drained, DriverCommand, TabSession, drain_forever};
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
    reload(live, browser, &first).await?;
    let after_leave = leave(live, browser, &first).await?;
    let after_close = tab_close(live, browser, &after_leave).await?;
    crash(live, browser, &after_close).await?;
    no_gaps(live, browser, drained).await
}

/// E5: a reload is a page unload the tab comes back from in the same session and call.
async fn reload(live: &Live, browser: &mut Browser, session: &str) -> anyhow::Result<()> {
    browser.act(&DriverCommand::Reload { tab: "a1" }).await?;
    tokio::time::sleep(SETTLE).await;
    let reloaded = session_of(browser, "a1").await?;
    live.check("e5 reload: the tab keeps its session", reloaded == session);
    calls(live, "e5 reload: one call", &[session], 1).await
}

/// E5: Leave ends the call `left`, and the next join is a new call. Returns that join's session.
async fn leave(live: &Live, browser: &mut Browser, session: &str) -> anyhow::Result<String> {
    browser.act(&DriverCommand::Leave { tab: "a1" }).await?;
    wait_end(live, session, END_LIMIT).await?;
    report(live, "e5 leave", session, "ended left").await?;
    browser.act(&DriverCommand::Close { tab: "a1" }).await?;
    let next = join(browser, "a2").await?;
    tokio::time::sleep(SETTLE).await;
    calls(
        live,
        "e5 join after leave: a new call",
        &[session, &next],
        2,
    )
    .await?;
    Ok(next)
}

/// E5: a tab close ends the call `tab_closed`, and the next join is a new call.
async fn tab_close(live: &Live, browser: &mut Browser, session: &str) -> anyhow::Result<String> {
    browser.act(&DriverCommand::Close { tab: "a2" }).await?;
    wait_end(live, session, END_LIMIT).await?;
    report(live, "e5 tab close", session, "ended tab_closed").await?;
    let next = join(browser, "a3").await?;
    tokio::time::sleep(SETTLE).await;
    calls(
        live,
        "e5 join after tab close: a new call",
        &[session, &next],
        2,
    )
    .await?;
    Ok(next)
}

/// E5: a crashed tab sends nothing more, so the call ends `idle`; a rejoin inside the window
/// takes it back.
async fn crash(live: &Live, browser: &mut Browser, session: &str) -> anyhow::Result<()> {
    browser.act(&DriverCommand::Crash { tab: "a3" }).await?;
    let quiet = Instant::now();
    wait_end(live, session, IDLE_END_LIMIT).await?;
    say(format!(
        "e5 crash: ended {} s after the crash",
        quiet.elapsed().as_secs()
    ));
    report(live, "e5 crash then idle", session, "ended idle").await?;
    let next = join(browser, "a4").await?;
    tokio::time::sleep(SETTLE).await;
    calls(
        live,
        "e5 rejoin after crash: one call",
        &[session, &next],
        1,
    )
    .await?;
    // A rejoined call stays `detected` until its first caption or roster line, and the fake page
    // starts captions some seconds after a join, so wait for it as the first join does.
    let records_again = wait::until("the rejoined call to record", JOIN_LIMIT, || async {
        Ok((state_of(live, &next).await? == "recording").then_some(()))
    })
    .await
    .is_ok();
    live.check(
        "e5 rejoin after crash: the call records again",
        records_again,
    );
    browser.act(&DriverCommand::Leave { tab: "a4" }).await?;
    wait_end(live, &next, END_LIMIT).await
}

/// Opens the fake call in a new tab and returns the session the tab numbers its events in.
async fn join(browser: &mut Browser, tab: &str) -> anyhow::Result<String> {
    browser
        .act(&DriverCommand::Open { tab, code: CODE })
        .await?;
    let session = session_of(browser, tab).await?;
    say(format!("tab {tab}: session {session}"));
    Ok(session)
}

async fn session_of(browser: &mut Browser, tab: &str) -> anyhow::Result<String> {
    let session: TabSession = browser.ask(&DriverCommand::Session { tab }).await?;
    Ok(session.session_id)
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
        let book: Book = browser.ask(&DriverCommand::Book).await?;
        let queued: u64 = book.queued.values().sum();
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
    live.check(
        "e4: the extension holds sessions",
        !book.sessions.is_empty(),
    );
    for session in book.sessions {
        let id = session.session_id.as_str();
        let stored = live
            .rows(
                "SELECT split_part(external_id, ':', 2) FROM observations \
                 WHERE source_kind = 'meet' AND stream_key = $1",
                &[id],
            )
            .await?;
        let seqs: BTreeSet<u64> = stored.iter().filter_map(|seq| seq.parse().ok()).collect();
        let expected: BTreeSet<u64> = (1..=session.last_seq).collect();
        say(format!(
            "e4 {id}: extension last seq {}, phase {}, server rows {}, distinct seqs {}",
            session.last_seq,
            session.phase,
            stored.len(),
            seqs.len()
        ));
        live.check(
            &format!("e4 {id}: seq 1..{}, no gap", session.last_seq),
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
