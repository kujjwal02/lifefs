//! At start and every 5 min (`SWEEP_INTERVAL`, mc `sweep.rs`): queue the next step of every
//! meeting chain a crash broke, queue the re-extractions the transcript-hash migration recorded,
//! run the due steps of deleted meetings' purges, try failed meeting
//! titles again, then pull Google Calendar for every account with Calendar on that is due. Retries of
//! waiting jobs need no sweep: `lease_next` takes them when they fall due.

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{PullFault, SourceConnectionEvent};
use lifefs_google_accounts::{GoogleAccounts, GrantLookup, OAuthClientState};
use lifefs_google_oauth::OAuthClient;
use lifefs_google_oauth::scopes::CALENDAR_EVENTS_READONLY;
use lifefs_meetings::{MeetingPipeline, generate_title};
use lifefs_settings::{SecretValue, SettingsService};
use lifefs_source_google_calendar::GoogleCalendar;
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
    /// The accounts with Calendar on, their grants and the OAuth client.
    pub google: Arc<GoogleAccounts>,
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
        let accounts = match self.google.calendar_accounts().await {
            Ok(accounts) if accounts.is_empty() => return,
            Ok(accounts) => accounts,
            Err(error) => return log_failed(error.kind()),
        };
        match self.google.oauth_client_state().await {
            Ok(OAuthClientState::Set { .. }) => {}
            // No client is the client form's prompt in Settings; nothing can pull until it is set.
            Ok(OAuthClientState::NotSet) => return,
            // The accounts' use health shows the missing secret, so the owner sees why no pull
            // runs.
            Ok(OAuthClientState::SecretMissing { .. }) => {
                return log_failed("google_accounts.client_secret_missing");
            }
            Err(error) => return log_failed(error.kind()),
        }
        let client = match self.google.oauth_client().await {
            Ok(client) => client,
            Err(error) => return log_failed(error.kind()),
        };
        let now = Timestamp::now();
        for account in accounts {
            self.pull_account(&client, account, now).await;
        }
    }

    async fn record_connection(&self, key: &ConnectionKey, event: SourceConnectionEvent) {
        if record(&self.store, key, &event).await.is_err() {
            log_failed("store_failed");
        }
    }

    /// The account's refresh token for the calendar scope. When there is none, the account's
    /// state records why.
    async fn refresh_token(&self, key: &ConnectionKey, now: Timestamp) -> Option<SecretValue> {
        match self
            .google
            .refresh_token_for(&key.account, CALENDAR_EVENTS_READONLY)
            .await
        {
            Ok(GrantLookup::Token(refresh_token)) => Some(refresh_token),
            Ok(GrantLookup::Missing(problem)) => {
                let event = SourceConnectionEvent::AuthLost { problem, at: now };
                self.record_connection(key, event).await;
                None
            }
            // A database blip or an unreadable secret says nothing about the sign-in, and
            // `NeedsAuth` is never retried. Degraded retries after a backoff.
            Err(error) => {
                log_failed(error.kind());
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
        let Some(refresh_token) = self.refresh_token(&key, now).await else {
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
        "pipeline sweep queued the extractions recorded as due"
    );
}

fn log_failed(kind: &str) {
    tracing::warn!(error.kind = kind, "pipeline sweep step failed");
}
