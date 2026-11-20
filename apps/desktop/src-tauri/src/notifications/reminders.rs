//! Calendar reminders (mrec spec 7.3): a notification when a calendar event starts and no
//! recording of it runs. The server decides what is due; this loop claims each reminder before
//! it submits the notification, so a crash between the two never shows a stage twice. Only a
//! definite rejection is reported as one, which lets the server reopen the claim. The loop polls
//! only while the setting is on and the Notifications permission is not refused, and checks the
//! setting and the band again between the claim and the submission.

use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::ClosedSet as _;
use lifefs_core::reminder::POLL_INTERVAL_S;
use lifefs_permissions::{Permission, PermissionState};
use tauri::Manager as _;

use super::{NoteAlert, NotifyError, REMINDER_ALERT_ID};
use crate::server::{ServerClient, ServerError};
use crate::server_replies::{
    ClaimRequest, ClaimView, DueReminderView, OutcomeName, OutcomeRequest,
};
use crate::state::DesktopState;

/// A failing poll is logged on its first failure and then on every fourth, so a server that is
/// down for an hour writes 60 lines, not 240.
const FAILURE_LOG_EVERY: u32 = 4;

/// What became of a claimed stage that was never submitted, for `reminder.outcome`.
#[derive(Debug, Clone, Copy)]
enum Withdrawn {
    /// The setting was turned off between the due read and the submission.
    SettingOff,
    /// The band ended between the claim and the submission, as when the Mac slept.
    Expired,
}

impl Withdrawn {
    const fn name(self) -> &'static str {
        match self {
            Self::SettingOff => "cancelled_before_submission",
            Self::Expired => "expired_before_submission",
        }
    }
}

fn outcome_of(submitted: &Result<(), NotifyError>) -> OutcomeName {
    match submitted {
        Ok(()) => OutcomeName::Accepted,
        Err(NotifyError::Unavailable) => OutcomeName::Rejected,
        // A timeout may still show the banner, and an invalid alert fails the same way again:
        // neither is retried.
        Err(NotifyError::Timeout | NotifyError::Invalid) => OutcomeName::Unknown,
    }
}

const fn outcome_name(outcome: OutcomeName) -> &'static str {
    match outcome {
        OutcomeName::Accepted => "accepted",
        OutcomeName::Rejected => "rejected",
        OutcomeName::Unknown => "unknown",
    }
}

impl ServerClient {
    async fn due_reminders(&self) -> Result<Vec<DueReminderView>, ServerError> {
        let response = Self::send(self.request(reqwest::Method::GET, "/reminders/due")?).await?;
        response.json().await.map_err(ServerError::Reply)
    }

    async fn claim_reminder(&self, reminder: &DueReminderView) -> Result<ClaimView, ServerError> {
        let request = self
            .request(reqwest::Method::POST, "/reminders/claim")?
            .json(&ClaimRequest {
                occurrence_key: reminder.occurrence_key.clone(),
                stage: reminder.stage,
                stage_closes_at: reminder.stage_closes_at,
            });
        let response = Self::send(request).await?;
        response.json().await.map_err(ServerError::Reply)
    }

    async fn report_reminder_outcome(
        &self,
        reminder: &DueReminderView,
        outcome: OutcomeName,
    ) -> Result<(), ServerError> {
        let request = self
            .request(reqwest::Method::POST, "/reminders/outcome")?
            .json(&OutcomeRequest {
                occurrence_key: reminder.occurrence_key.clone(),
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
    let mut permission = PermissionState::Unknown;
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
        let read = notification_permission(&app).await;
        if read != permission {
            tracing::info!(
                permission.state = state_name(read),
                "notification permission read for calendar reminders"
            );
            permission = read;
        }
        if may_notify(read) {
            failures_in_a_row = counted(remind(&app, &server).await, failures_in_a_row);
        }
    }
}

/// The failures in a row after one poll. The first failure and every fourth one are logged.
fn counted(poll: Result<(), ServerError>, failures_in_a_row: u32) -> u32 {
    match poll {
        Ok(()) => {
            if failures_in_a_row > 0 {
                tracing::info!("calendar reminder checks recovered");
            }
            0
        }
        Err(error) => {
            let failures = failures_in_a_row.saturating_add(1);
            if failures % FAILURE_LOG_EVERY == 1 {
                crate::log::warn(error.kind(), "calendar reminder check could not finish");
            }
            failures
        }
    }
}

/// One poll: every due reminder is claimed, submitted and reported, in the server's order. A
/// reminder that fails does not stop the ones after it; the poll returns the first failure.
async fn remind(app: &tauri::AppHandle, server: &ServerClient) -> Result<(), ServerError> {
    let mut first_failure = None;
    for reminder in server.due_reminders().await? {
        if let Err(error) = remind_one(app, server, &reminder).await {
            first_failure.get_or_insert(error);
        }
    }
    first_failure.map_or(Ok(()), Err)
}

async fn remind_one(
    app: &tauri::AppHandle,
    server: &ServerClient,
    reminder: &DueReminderView,
) -> Result<(), ServerError> {
    match server.claim_reminder(reminder).await? {
        ClaimView::AlreadyHeld => Ok(()),
        ClaimView::BandClosed => {
            tracing::info!(
                reminder.stage = reminder.stage.as_str(),
                reminder.outcome = "band_closed",
                "calendar reminder claim came after its band"
            );
            Ok(())
        }
        ClaimView::Claimed(_) => match withdrawn(app, reminder) {
            Some(reason) => withdraw(server, reminder, reason).await,
            None => deliver(app, server, reminder).await,
        },
    }
}

/// Why a claimed stage must not show now, as mrec checked before each submission. `None` when it
/// may show.
fn withdrawn(app: &tauri::AppHandle, reminder: &DueReminderView) -> Option<Withdrawn> {
    if !app
        .state::<DesktopState>()
        .settings()
        .remind_calendar_events
    {
        return Some(Withdrawn::SettingOff);
    }
    (Timestamp::now() >= reminder.stage_closes_at).then_some(Withdrawn::Expired)
}

/// Reports a claimed stage that was not submitted as `unknown`, which ends its claim for good.
async fn withdraw(
    server: &ServerClient,
    reminder: &DueReminderView,
    reason: Withdrawn,
) -> Result<(), ServerError> {
    tracing::info!(
        reminder.stage = reminder.stage.as_str(),
        reminder.outcome = reason.name(),
        "calendar reminder not submitted"
    );
    report(server, reminder, OutcomeName::Unknown).await
}

/// Reminders submit only with the Notifications permission granted, as in mrec. An unknown
/// answer (no capture helper to read it, or macOS did not answer) does not stop them: the
/// submission's outcome then tells.
const fn may_notify(state: PermissionState) -> bool {
    match state {
        PermissionState::Granted | PermissionState::Unknown => true,
        PermissionState::Denied | PermissionState::NotDetermined => false,
    }
}

async fn notification_permission(app: &tauri::AppHandle) -> PermissionState {
    crate::permission_rows::answer(app, Permission::Notifications).await
}

const fn state_name(state: PermissionState) -> &'static str {
    match state {
        PermissionState::Granted => "granted",
        PermissionState::Denied => "denied",
        PermissionState::NotDetermined => "not_determined",
        PermissionState::Unknown => "unknown",
    }
}

async fn deliver(
    app: &tauri::AppHandle,
    server: &ServerClient,
    reminder: &DueReminderView,
) -> Result<(), ServerError> {
    let alert = NoteAlert {
        title: reminder.heading.clone(),
        body: reminder.body.clone(),
        // A click opens the menu bar menu, whose first row shows the live call or its absence.
        click_target: REMINDER_ALERT_ID.to_owned(),
    };
    let outcome = outcome_of(&super::send(app, alert).await);
    tracing::info!(
        reminder.stage = reminder.stage.as_str(),
        reminder.recording_state = reminder.recording_state.as_str(),
        reminder.outcome = outcome_name(outcome),
        "calendar reminder submitted"
    );
    report(server, reminder, outcome).await
}

/// A reminder whose outcome never reaches the server stays claimed for good, so a failed report
/// is sent once more.
async fn report(
    server: &ServerClient,
    reminder: &DueReminderView,
    outcome: OutcomeName,
) -> Result<(), ServerError> {
    match server.report_reminder_outcome(reminder, outcome).await {
        Ok(()) => Ok(()),
        Err(_) => server.report_reminder_outcome(reminder, outcome).await,
    }
}
