//! The sign-in the app starts through the server: the loopback listener runs in the server
//! process, and the app reads the outcome by id. One sign-in at a time: a new one stops the
//! last while it waits for Google's redirect, and its id is then unknown. A sign-in that is
//! storing its account finishes first, so a token is never stored without its grant.

use std::sync::{Arc, Mutex, PoisonError};

use jiff::Timestamp;
use lifefs_core::GoogleUse;
use lifefs_google_oauth::{SIGN_IN_TIMEOUT, SignInRequest, start_sign_in};
use lifefs_store::google_accounts::TokenSource;
use tokio::sync::oneshot;
use url::Url;
use uuid::Uuid;

use crate::AccountsError;
use crate::service::GoogleAccounts;
use crate::sign_in_flow::{RefusalReason, SignInEvent, SignInState, failure_event, step};

/// A started sign-in: its id and Google's consent page.
#[derive(Debug, Clone)]
pub struct StartedSignIn {
    pub id: Uuid,
    pub consent_url: Url,
    /// When the wait for Google's redirect ends.
    pub expires_at: Timestamp,
}

impl StartedSignIn {
    /// A sign-in whose listener is bound, so its wait for Google starts now and lasts
    /// `SIGN_IN_TIMEOUT`.
    fn waiting(id: Uuid, consent_url: Url) -> Result<Self, AccountsError> {
        let expires_at = Timestamp::now()
            .checked_add(SIGN_IN_TIMEOUT)
            .map_err(|_error| AccountsError::Listen)?;
        Ok(Self {
            id,
            consent_url,
            expires_at,
        })
    }
}

struct CurrentSignIn {
    id: Uuid,
    state: SignInState,
    /// Dropping it stops the wait for Google's redirect, and only the wait.
    _stop_waiting: oneshot::Sender<()>,
}

/// The server's one live sign-in.
#[derive(Default)]
pub struct SignIns {
    current: Mutex<Option<CurrentSignIn>>,
}

impl SignIns {
    /// Starts a sign-in that asks `request`'s scope groups and switches the uses in `turn_on` on:
    /// binds the listener on 127.0.0.1, makes the consent URL, and waits for the redirect in a
    /// task that stores the account. A sign-in still waiting stops.
    ///
    /// # Errors
    /// [`AccountsError::ClientNotSet`] when no OAuth client is stored,
    /// [`AccountsError::Listen`] when no loopback port can be bound, or a read failure.
    pub async fn start(
        self: &Arc<Self>,
        accounts: Arc<GoogleAccounts>,
        request: SignInRequest,
        turn_on: Vec<GoogleUse>,
    ) -> Result<StartedSignIn, AccountsError> {
        let client = accounts.oauth_client().await?;
        let pending = start_sign_in(&client, &request)
            .await
            .map_err(|_error| AccountsError::Listen)?;
        let id = Uuid::new_v4();
        let consent_url = pending.consent_url().clone();
        let client_id = client.client_id().to_owned();
        let sign_ins = Arc::clone(self);
        let (stop_waiting, stopped) = oneshot::channel::<()>();
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        // The task takes the lock only after this function lets it go.
        tokio::spawn(async move {
            let redirect = tokio::select! {
                redirect = pending.finish() => redirect,
                // A newer sign-in or a client change dropped the sender.
                _stopped = stopped => return,
            };
            let event = match redirect {
                Ok(signed_in) => {
                    match accounts
                        .record_sign_in(signed_in, &turn_on, &client_id, TokenSource::LifefsSignIn)
                        .await
                    {
                        Ok(recorded) => SignInEvent::Stored {
                            email: recorded.email.as_str().to_owned(),
                            granted_scopes: recorded.granted_scopes,
                        },
                        Err(error) => {
                            log_not_stored(&error);
                            SignInEvent::Refused {
                                reason: match error {
                                    AccountsError::ClientChanged => RefusalReason::ClientChanged,
                                    AccountsError::NotAnEmail => RefusalReason::EmailUnreadable,
                                    AccountsError::ClientNotSet
                                    | AccountsError::Client(_)
                                    | AccountsError::Listen
                                    | AccountsError::Store(_)
                                    | AccountsError::Settings(_) => RefusalReason::NotStored,
                                },
                            }
                        }
                    }
                }
                Err(error) => failure_event(&error),
            };
            sign_ins.finish(id, event);
        });
        *current = Some(CurrentSignIn {
            id,
            state: SignInState::Waiting,
            _stop_waiting: stop_waiting,
        });
        drop(current);
        log_moved("none", SignInState::Waiting.name());
        StartedSignIn::waiting(id, consent_url)
    }

    /// Stops the open sign-in while it waits for Google's redirect, as an OAuth client change
    /// does: a token from the old client must not arrive later.
    pub fn stop(&self) {
        let stopped = self
            .current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(stopped);
    }

    /// The state of sign-in `id`. `None` for an id a newer sign-in replaced, or that this server
    /// process never started.
    #[must_use]
    pub fn state(&self, id: Uuid) -> Option<SignInState> {
        let current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        current
            .as_ref()
            .filter(|sign_in| sign_in.id == id)
            .map(|sign_in| sign_in.state.clone())
    }

    fn finish(&self, id: Uuid, event: SignInEvent) {
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(sign_in) = current.as_mut().filter(|sign_in| sign_in.id == id) else {
            return;
        };
        match step(&sign_in.state, event) {
            Ok(next) => {
                log_moved(sign_in.state.name(), next.name());
                sign_in.state = next;
            }
            Err(finished) => log_refused_event(finished.state),
        }
    }
}

fn log_moved(from: &'static str, to: &'static str) {
    tracing::info!(
        lifecycle.name = "google_sign_in",
        lifecycle.from = from,
        lifecycle.to = to,
        "the Google sign-in moved"
    );
}

fn log_not_stored(error: &AccountsError) {
    tracing::warn!(
        error.kind = error.kind(),
        "a finished Google sign-in could not be stored"
    );
}

fn log_refused_event(state: &'static str) {
    tracing::warn!(
        lifecycle.name = "google_sign_in",
        lifecycle.from = state,
        "a finished Google sign-in took no more events"
    );
}
