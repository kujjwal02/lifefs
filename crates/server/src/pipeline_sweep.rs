//! At start and every 5 min (`SWEEP_INTERVAL`, mc `sweep.rs`): queue the next step of every
//! meeting chain a crash broke, queue the re-extractions the transcript-hash migration recorded,
//! run the due steps of deleted meetings' purges, try failed meeting
//! titles again, then pull Google Calendar for every signed-in account that is due. Retries of
//! waiting jobs need no sweep: `lease_next` takes them when they fall due.

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{AuthProblem, PullFault, SourceConnectionEvent};
use lifefs_meetings::{MeetingPipeline, generate_title};
use lifefs_settings::{SecretSlot, SecretValue, SettingsService};
use lifefs_source_google_calendar::{GoogleCalendar, OAuthClient};
use lifefs_source_sdk::Source as _;
use lifefs_source_sdk::{
    Backlog, ConnectionKey, PullReport, SourceRepository as _, pull_once, record,
};
use lifefs_store::Store;
use tokio::sync::watch;

use crate::meeting_purge::{self, DeletedMeetingMedia};

/// Chains repaired per link per sweep; a backlog larger than this finishes on later sweeps.
const MAX_REPAIRS_PER_SWEEP: u32 = 100;
/// Title calls one sweep makes again. Each can take up to a minute, and the calendar pull waits.
const MAX_TITLE_RETRIES_PER_SWEEP: u32 = 3;
/// Pulls of one account in one sweep while the source reports more pages.
const MAX_PULLS_PER_ACCOUNT: u32 = 10;

pub struct PipelineSweep {
    pub pipeline: MeetingPipeline,
    pub store: Store,
    /// Erases the media of a deleted meeting once its content is erased.
    pub media: Arc<dyn DeletedMeetingMedia>,
    pub settings: Arc<SettingsService<Store>>,
    pub interval: Duration,
}

impl PipelineSweep {
    /// Sweeps at once, then every `interval`, until `shutdown` turns true.
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let stopping = async move {
            let _stopped = shutdown.wait_for(|is_stopping| *is_stopping).await;
        };
        tokio::select! {
            () = stopping => {}
            () = self.sweep_forever() => {}
        }
    }

    async fn sweep_forever(&self) {
        let mut tick = tokio::time::interval(self.interval);
        loop {
            tick.tick().await;
            match self.pipeline.repair_chains(MAX_REPAIRS_PER_SWEEP).await {
                Ok(0) => {}
                Ok(count) => log_repaired(count),
                Err(_error) => log_failed("store_failed"),
            }
            match self
                .store
                .queue_due_extraction_reruns(MAX_REPAIRS_PER_SWEEP)
                .await
            {
                Ok(0) => {}
                Ok(count) => log_reruns_queued(count),
                Err(_error) => log_failed("store_failed"),
            }
            meeting_purge::purge_due(&self.store, self.media.as_ref()).await;
            self.retry_titles().await;
            self.pull_calendars().await;
        }
    }

    /// Untitled meetings whose title call failed get another one, on the current input. The
    /// title step records its own outcome, so the store sets the next try.
    async fn retry_titles(&self) {
        let due = match self
            .store
            .titles_due_for_retry(MAX_TITLE_RETRIES_PER_SWEEP)
            .await
        {
            Ok(due) if due.is_empty() => return,
            Ok(due) => due,
            Err(_error) => return log_failed("store_failed"),
        };
        let Ok(settings) = self.settings.settings().await else {
            return log_failed("settings_unreadable");
        };
        for meeting in due {
            let Ok(record) = self.store.meeting(meeting).await else {
                log_failed("store_failed");
                continue;
            };
            generate_title(&self.store, meeting, record.input_revision, &settings).await;
        }
    }

    async fn pull_calendars(&self) {
        let Ok(settings) = self.settings.settings().await else {
            return log_failed("settings_unreadable");
        };
        if settings.google.accounts.is_empty() {
            return;
        }
        let Some(client) = self.google_client(settings.google.client_id).await else {
            return log_failed("google_client_missing");
        };
        let now = Timestamp::now();
        for account in settings.google.accounts {
            self.pull_account(&client, account, now).await;
        }
    }

    async fn google_client(&self, client_id: Option<String>) -> Option<OAuthClient> {
        let client_secret = self
            .settings
            .secret(&SecretSlot::GoogleClientSecret)
            .await
            .ok()
            .flatten()?;
        OAuthClient::new(client_id?, client_secret.expose().to_owned()).ok()
    }

    async fn record_connection(&self, key: &ConnectionKey, event: SourceConnectionEvent) {
        if record(&self.store, key, &event).await.is_err() {
            log_failed("store_failed");
        }
    }

    /// The stored refresh token. When there is none, the account's state records why.
    async fn refresh_token(
        &self,
        key: &ConnectionKey,
        slot: &SecretSlot,
        now: Timestamp,
    ) -> Option<SecretValue> {
        match self.settings.secret(slot).await {
            Ok(Some(refresh_token)) => Some(refresh_token),
            Ok(None) => {
                let event = SourceConnectionEvent::AuthLost {
                    problem: AuthProblem::NotSignedIn,
                    at: now,
                };
                self.record_connection(key, event).await;
                None
            }
            // A database blip or an unreadable secret says nothing about the sign-in, and
            // `NeedsAuth` is never retried. Degraded retries after a backoff.
            Err(_error) => {
                log_failed("secret_unreadable");
                let event = SourceConnectionEvent::CheckFailed {
                    fault: PullFault::Service,
                    at: now,
                };
                self.record_connection(key, event).await;
                None
            }
        }
    }

    async fn pull_account(&self, client: &OAuthClient, account: String, now: Timestamp) {
        let key = ConnectionKey {
            kind: GoogleCalendar::KIND,
            account: account.clone(),
        };
        let is_due = match self.store.connection(&key).await {
            Ok(stored) => stored.is_none_or(|stored| stored.is_due(now)),
            Err(_error) => return log_failed("store_failed"),
        };
        if !is_due {
            return;
        }
        let slot = SecretSlot::GoogleRefreshToken {
            account: account.clone(),
        };
        let Some(refresh_token) = self.refresh_token(&key, &slot, now).await else {
            return;
        };
        let source = GoogleCalendar::new(
            client.clone(),
            account.clone(),
            refresh_token.expose().to_owned(),
        );
        for _ in 0..MAX_PULLS_PER_ACCOUNT {
            match pull_once(&source, &account, &self.store, Timestamp::now()).await {
                Ok(PullReport::Pulled {
                    backlog: Backlog::More,
                    ..
                }) => {}
                Ok(
                    PullReport::Pulled {
                        backlog: Backlog::CaughtUp,
                        ..
                    }
                    | PullReport::Skipped { .. }
                    | PullReport::CursorDropped { .. },
                ) => return,
                Ok(PullReport::Failed { error, .. }) => return log_failed(error.kind()),
                Err(_error) => return log_failed("store_failed"),
            }
        }
    }
}

fn log_repaired(count: u64) {
    tracing::info!(
        job.count = count,
        "pipeline sweep queued the next step of broken chains"
    );
}

fn log_reruns_queued(count: u64) {
    tracing::info!(
        job.count = count,
        "pipeline sweep queued extractions whose notes kept no transcript hash"
    );
}

fn log_failed(kind: &str) {
    tracing::warn!(error.kind = kind, "pipeline sweep step failed");
}
