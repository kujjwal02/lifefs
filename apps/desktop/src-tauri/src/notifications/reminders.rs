//! Calendar reminders (mrec spec 7.3): a notification when a calendar event starts and no
//! recording of it runs. The server decides what is due; this loop claims each reminder before
//! it submits the notification, so a crash between the two never shows a stage twice. Only a
//! definite rejection is reported as one, which lets the server reopen the claim.

use std::time::Duration;

use lifefs_core::ClosedSet as _;
use lifefs_core::reminder::{POLL_INTERVAL_S, RecordingState, ReminderStage};
use serde::{Deserialize, Serialize};
use tauri::Manager as _;

use super::{NoteAlert, NotifyError, REMINDER_ALERT_ID};
use crate::server::{ServerClient, ServerError};
use crate::state::DesktopState;

/// A failing poll is logged on its first failure and then on every fourth, so a server that is
/// down for an hour writes 60 lines, not 240.
const FAILURE_LOG_EVERY: u32 = 4;

/// The server's `DueReminderView`. `heading` and `body` hold the event title: never logged.
#[derive(Debug, Clone, Deserialize)]
struct DueReminder {
    occurrence_key: String,
    stage: ReminderStage,
    recording_state: RecordingState,
    heading: String,
    body: String,
    /// UTC, passed back to the server as it came.
    stage_closes_at: String,
}

#[derive(Debug, Serialize)]
struct ClaimRequest<'a> {
    occurrence_key: &'a str,
    stage: ReminderStage,
    stage_closes_at: &'a str,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(tag = "claim", rename_all = "snake_case")]
enum Claim {
    /// The server also sends the attempt count; the loop has no use for it.
    Claimed,
    AlreadyHeld,
}

/// What the OS did with the notification, as the server's `OutcomeName`.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Accepted,
    Rejected,
    Unknown,
}

impl Outcome {
    fn of(submitted: &Result<(), NotifyError>) -> Self {
        match submitted {
            Ok(()) => Self::Accepted,
            Err(NotifyError::Unavailable) => Self::Rejected,
            // A timeout may still show the banner, and an invalid alert fails the same way
            // again: neither is retried.
            Err(NotifyError::Timeout | NotifyError::Invalid) => Self::Unknown,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Serialize)]
struct OutcomeRequest<'a> {
    occurrence_key: &'a str,
    stage: ReminderStage,
    outcome: Outcome,
}

impl ServerClient {
    async fn due_reminders(&self) -> Result<Vec<DueReminder>, ServerError> {
        let response = Self::send(self.request(reqwest::Method::GET, "/reminders/due")?).await?;
        response.json().await.map_err(ServerError::Reply)
    }

    async fn claim_reminder(&self, reminder: &DueReminder) -> Result<Claim, ServerError> {
        let request = self
            .request(reqwest::Method::POST, "/reminders/claim")?
            .json(&ClaimRequest {
                occurrence_key: &reminder.occurrence_key,
                stage: reminder.stage,
                stage_closes_at: &reminder.stage_closes_at,
            });
        let response = Self::send(request).await?;
        response.json().await.map_err(ServerError::Reply)
    }

    async fn report_reminder_outcome(
        &self,
        reminder: &DueReminder,
        outcome: Outcome,
    ) -> Result<(), ServerError> {
        let request = self
            .request(reqwest::Method::POST, "/reminders/outcome")?
            .json(&OutcomeRequest {
                occurrence_key: &reminder.occurrence_key,
                stage: reminder.stage,
                outcome,
            });
        Self::send(request).await?;
        Ok(())
    }
}

/// Starts the poll loop. It runs until the app quits and does nothing while the setting is off.
pub fn start(app: &tauri::AppHandle) {
    tauri::async_runtime::spawn(run(app.clone()));
}

async fn run(app: tauri::AppHandle) {
    let mut ticker = tokio::time::interval(Duration::from_secs(POLL_INTERVAL_S));
    // After sleep the missed ticks are dropped: the server's bands already refuse a backlog.
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut failures_in_a_row = 0_u32;
    loop {
        ticker.tick().await;
        // The state guard borrows the app handle, so it is dropped before the first await.
        let (is_on, server) = {
            let state = app.state::<DesktopState>();
            (state.settings().remind_calendar_events, state.server())
        };
        if !is_on {
            continue;
        }
        match remind(&app, &server).await {
            Ok(()) => {
                if failures_in_a_row > 0 {
                    tracing::info!("calendar reminder checks recovered");
                }
                failures_in_a_row = 0;
            }
            Err(error) => {
                failures_in_a_row = failures_in_a_row.saturating_add(1);
                if failures_in_a_row % FAILURE_LOG_EVERY == 1 {
                    crate::log::warn(error.kind(), "calendar reminder check could not finish");
                }
            }
        }
    }
}

/// One poll: every due reminder is claimed, submitted and reported, in the server's order. A
/// reminder that fails does not stop the ones after it; the poll returns the first failure.
async fn remind(app: &tauri::AppHandle, server: &ServerClient) -> Result<(), ServerError> {
    let mut first_failure = None;
    for reminder in server.due_reminders().await? {
        let delivered = match server.claim_reminder(&reminder).await {
            Ok(Claim::AlreadyHeld) => Ok(()),
            Ok(Claim::Claimed) => deliver(app, server, &reminder).await,
            Err(error) => Err(error),
        };
        if let Err(error) = delivered {
            first_failure.get_or_insert(error);
        }
    }
    first_failure.map_or(Ok(()), Err)
}

async fn deliver(
    app: &tauri::AppHandle,
    server: &ServerClient,
    reminder: &DueReminder,
) -> Result<(), ServerError> {
    let alert = NoteAlert {
        title: reminder.heading.clone(),
        body: reminder.body.clone(),
        // A click opens the menu bar menu, whose first row shows the live call or its absence.
        click_target: REMINDER_ALERT_ID.to_owned(),
    };
    let outcome = Outcome::of(&super::send(app, alert).await);
    tracing::info!(
        reminder.stage = reminder.stage.as_str(),
        reminder.recording_state = reminder.recording_state.as_str(),
        reminder.outcome = outcome.name(),
        "calendar reminder submitted"
    );
    // A reminder whose outcome never reaches the server stays claimed for good, so a failed
    // report is sent once more.
    match server.report_reminder_outcome(reminder, outcome).await {
        Ok(()) => Ok(()),
        Err(_) => server.report_reminder_outcome(reminder, outcome).await,
    }
}
