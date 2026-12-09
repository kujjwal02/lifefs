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
    /// One sweep at a time: the timer and `POST /pipeline/sweep` must not pull one calendar twice.
    running: tokio::sync::Mutex<()>,
    /// Set when the owner saves a model provider, so held notes queue before the next tick.
    transcript_only_notes_wake: tokio::sync::Notify,
}

/// What one sweep did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SweepCounts {
    pub repaired_chains: u64,
    pub extraction_reruns_queued: u64,
    pub titles_retried: u64,
    pub calendar_accounts_pulled: u64,
}

impl PipelineSweep {
    #[must_use]
    pub fn new(
        pipeline: MeetingPipeline,
        store: Store,
        media: Arc<dyn DeletedMeetingMedia>,
        settings: Arc<SettingsService<Store>>,
        google: Arc<GoogleAccounts>,
        interval: Duration,
    ) -> Self {
        Self {
            pipeline,
            store,
            media,
            settings,
            google,
            interval,
            running: tokio::sync::Mutex::new(()),
            transcript_only_notes_wake: tokio::sync::Notify::new(),
        }
    }

    /// Asks the sweep to queue the extract job of every note written while no model was set.
    /// Several asks before the sweep wakes make one pass.
    pub fn wake_for_transcript_only_notes(&self) {
        self.transcript_only_notes_wake.notify_one();
    }

    /// Sweeps at once, then every `interval`, until `shutdown` turns true.
    pub async fn run(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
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
            tokio::select! {
                _tick = tick.tick() => {
                    let _counts = self.sweep_once().await;
                }
                () = self.transcript_only_notes_wake.notified() => {
                    self.queue_transcript_only_notes().await;
                }
            }
        }
    }

    /// A note written while no model was set holds the transcript alone. A save that sets a
    /// provider where none was set queues each such note's extract job at once; a held meeting stays due for the next
    /// sweep. The setting is saved already, so a failure is logged and the next save or the
    /// owner's retry of the meeting's job tries again.
    /// Behaviour from meeting-capture `crates/pipeline/src/lib.rs:188-195` and
    /// `crates/app/src/settings_window.rs:357-362` at 9ea7e3a.
    async fn queue_transcript_only_notes(&self) {
        let _only_sweep = self.running.lock().await;
        match self.store.queue_transcript_only_notes().await {
            Ok(0) => {}
            Ok(count) => log_notes_queued(count),
            Err(_error) => log_failed("store_failed"),
        }
    }

    /// One pass of every step. A step that fails is logged and the next one still runs.
    pub async fn sweep_once(&self) -> SweepCounts {
        let _only_sweep = self.running.lock().await;
        let repaired_chains = match self.pipeline.repair_chains(MAX_REPAIRS_PER_SWEEP).await {
            Ok(0) => 0,
            Ok(count) => {
                log_repaired(count);
                count
            }
            Err(_error) => {
                log_failed("store_failed");
                0
            }
        };
        let extraction_reruns_queued = match self
            .store
            .queue_due_extraction_reruns(MAX_REPAIRS_PER_SWEEP)
            .await
        {
            Ok(0) => 0,
            Ok(count) => {
                log_reruns_queued(count);
                count
            }
            Err(_error) => {
                log_failed("store_failed");
                0
            }
        };
        meeting_purge::purge_due(&self.store, self.media.as_ref()).await;
        SweepCounts {
            repaired_chains,
            extraction_reruns_queued,
            titles_retried: self.retry_titles().await,
            calendar_accounts_pulled: self.pull_calendars().await,
        }
    }

    /// Untitled meetings whose title call failed get another one, on the current input. The
    /// title step records its own outcome, so the store sets the next try. Returns how many
    /// title calls were made.
    async fn retry_titles(&self) -> u64 {
        let due = match self
            .store
            .titles_due_for_retry(MAX_TITLE_RETRIES_PER_SWEEP)
            .await
        {
            Ok(due) if due.is_empty() => return 0,
            Ok(due) => due,
            Err(_error) => {
                log_failed("store_failed");
                return 0;
            }
        };
        let Ok(settings) = self.settings.settings().await else {
            log_failed("settings_unreadable");
            return 0;
        };
        let mut retried = 0;
        for meeting in due {
            let Ok(record) = self.store.meeting(meeting).await else {
                log_failed("store_failed");
                continue;
            };
            generate_title(&self.store, meeting, record.input_revision, &settings).await;
            retried += 1;
        }
        retried
    }

    /// Returns how many accounts pulled without failing.
    async fn pull_calendars(&self) -> u64 {
        let accounts = match self.google.calendar_accounts().await {
            Ok(accounts) if accounts.is_empty() => return 0,
            Ok(accounts) => accounts,
            Err(error) => {
                log_failed(error.kind());
                return 0;
            }
        };
        match self.google.oauth_client_state().await {
            Ok(OAuthClientState::Set { .. }) => {}
            // No client is the client form's prompt in Settings; nothing can pull until it is set.
            Ok(OAuthClientState::NotSet) => return 0,
            // The accounts' use health shows the missing secret, so the owner sees why no pull
            // runs.
            Ok(OAuthClientState::SecretMissing { .. }) => {
                log_failed("google_accounts.client_secret_missing");
                return 0;
            }
            Err(error) => {
                log_failed(error.kind());
                return 0;
            }
        }
        let client = match self.google.oauth_client().await {
            Ok(client) => client,
            Err(error) => {
                log_failed(error.kind());
                return 0;
            }
        };
        let now = Timestamp::now();
        let mut pulled = 0;
        for account in accounts {
            if self.pull_account(&client, account, now).await {
                pulled += 1;
            }
        }
        pulled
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

    /// Whether the account's pull succeeded. An account not yet due, with no token, skipped or
    /// failed is not counted.
    async fn pull_account(&self, client: &OAuthClient, account: String, now: Timestamp) -> bool {
        let key = ConnectionKey {
            kind: GoogleCalendar::KIND,
            account: account.clone(),
        };
        let is_due = match self.store.connection(&key).await {
            Ok(stored) => stored.is_none_or(|stored| stored.is_due(now)),
            Err(_error) => {
                log_failed("store_failed");
                return false;
            }
        };
        if !is_due {
            return false;
        }
        let Some(refresh_token) = self.refresh_token(&key, now).await else {
            return false;
        };
        let source = GoogleCalendar::new(
            client.clone(),
            account.clone(),
            refresh_token.expose().to_owned(),
        );
        let mut is_pulled = false;
        for _ in 0..MAX_PULLS_PER_ACCOUNT {
            match pull_once(&source, &account, &self.store, Timestamp::now()).await {
                Ok(PullReport::Pulled {
                    backlog: Backlog::More,
                    ..
                }) => is_pulled = true,
                Ok(PullReport::Pulled {
                    backlog: Backlog::CaughtUp,
                    ..
                }) => {
                    is_pulled = true;
                    break;
                }
                Ok(PullReport::Skipped { .. } | PullReport::CursorDropped { .. }) => break,
                Ok(PullReport::Failed { error, .. }) => {
                    log_failed(error.kind());
                    is_pulled = false;
                    break;
                }
                Err(_error) => {
                    log_failed("store_failed");
                    is_pulled = false;
                    break;
                }
            }
        }
        is_pulled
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

fn log_notes_queued(count: u64) {
    tracing::info!(
        meeting.count = count,
        "a model provider is set; transcript-only notes are queued for extraction"
    );
}
