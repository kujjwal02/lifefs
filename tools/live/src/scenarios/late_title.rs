//! A Meet title withheld during a pause reaches the call after it ended (decision 54, I3): a
//! paused start stores no title, the user stops the call, and the tab's `titled` lines arrive
//! after the end and out of order. Every title sink holds the last title said, once.

use std::time::Duration;

use jiff::{SignedDuration, Timestamp};

use crate::live::Live;
use crate::narrate::say;
use crate::scenarios::meet_session::MeetSession;
use crate::server::Timers;
use crate::wait;

pub const TIMERS: Timers = Timers::SHORT;
const LAST_TITLE: &str = "Late title drill";
const OLDER_TITLE: &str = "Older title drill";
const SETTLE_LIMIT: Duration = Duration::from_secs(30);

/// # Errors
/// The server refused a line or a query failed. A sink with the wrong title is a failed check.
pub async fn run(live: &Live) -> anyhow::Result<()> {
    let mut session = MeetSession::new("late-title", Timestamp::now().as_second(), None);
    session.start_while_paused(live).await?;
    session.caption(live).await?;
    session.end(live, "left").await?;
    say(format!(
        "late-title: call ended untitled: {}",
        titles(live, &session.key).await?
    ));

    let said_at = Timestamp::now();
    session.titled(live, said_at, LAST_TITLE).await?;
    session
        .titled(live, said_at - SignedDuration::from_secs(1), OLDER_TITLE)
        .await?;
    session.titled(live, said_at, "abc-defg-hij").await?;
    // The server applies lines after it stores them, so the titles settle within a bound.
    let wanted = format!("{LAST_TITLE} | {LAST_TITLE} | {LAST_TITLE} | 1");
    let settled = wait::until("the late titles to settle", SETTLE_LIMIT, || async {
        Ok((titles(live, &session.key).await? == wanted).then_some(()))
    })
    .await;
    let after = titles(live, &session.key).await?;
    say(format!("late-title: after the late titles: {after}"));
    live.check(
        "late-title: the call, its meeting and the search title hold the last title said",
        settled.is_ok() && after == wanted,
    );
    Ok(())
}

/// `calls.title | meetings.title | search title | search title rows` for the session's call.
async fn titles(live: &Live, session: &str) -> anyhow::Result<String> {
    let rows = live
        .rows(
            "SELECT concat_ws(' | ', coalesce(c.title, '-'), coalesce(m.title, '-'), \
                    coalesce(max(d.body), '-'), count(d.id)::text) \
             FROM call_sessions s JOIN calls c ON c.id = s.call_id \
             LEFT JOIN meetings m ON m.stream_key = c.id::text \
             LEFT JOIN search_documents d ON d.meeting_id = m.id \
             WHERE s.source_kind = 'meet' AND s.stream_key = $1 \
             GROUP BY c.title, m.title",
            &[session],
        )
        .await?;
    Ok(rows
        .first()
        .cloned()
        .unwrap_or_else(|| "no call".to_owned()))
}
